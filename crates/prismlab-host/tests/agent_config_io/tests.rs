use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use super::*;

static NEXT: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct FakeAcl {
    directories: Mutex<Vec<PathBuf>>,
    copies: Mutex<Vec<(PathBuf, PathBuf)>>,
    fail_directory: AtomicBool,
    fail_copy: AtomicBool,
}

impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, path: &Path) -> Result<(), AgentConfigError> {
        self.directories.lock().unwrap().push(path.to_owned());
        if self.fail_directory.load(Ordering::SeqCst) {
            return Err(AgentConfigError::StorageUnavailable);
        }
        Ok(())
    }

    fn copy_acl(&self, source: &Path, destination: &Path) -> Result<(), AgentConfigError> {
        // A backend error must happen while the temporary file is still empty.
        assert_eq!(fs::metadata(destination).unwrap().len(), 0);
        self.copies
            .lock()
            .unwrap()
            .push((source.to_owned(), destination.to_owned()));
        if self.fail_copy.load(Ordering::SeqCst) {
            return Err(AgentConfigError::StorageUnavailable);
        }
        Ok(())
    }
}

struct Fixture {
    root: PathBuf,
    paths: AgentConfigPaths,
    acl: FakeAcl,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-agent-config-io-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            random_id().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let paths = AgentConfigPaths {
            private_root: root.join("private"),
            claude_settings: root.join("native-claude/settings.json"),
            codex_config: root.join("native-codex/config.toml"),
            forbidden_roots: vec![workspace],
        };
        Self {
            root,
            paths,
            acl: FakeAcl::default(),
        }
    }

    fn initialized(&self) -> AgentConfigPaths {
        self.initialized_with(&self.acl)
    }

    fn initialized_with(&self, acl: &dyn AclBackend) -> AgentConfigPaths {
        initialize(&self.paths, acl).unwrap()
    }

    fn native(&self, path: &Path, bytes: &[u8]) -> Result<(), AgentConfigError> {
        self.native_with(path, bytes, &self.acl)
    }

    fn native_with(
        &self,
        path: &Path,
        bytes: &[u8],
        acl: &dyn AclBackend,
    ) -> Result<(), AgentConfigError> {
        let _lock = lock(&self.paths.private_root)?;
        let before = read(path)?;
        replace_native(
            path,
            bytes,
            &self.paths.private_root,
            acl,
            before.as_deref(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Never recursively remove a path until its final absolute target has
        // been checked against the dedicated test parent and fixture prefix.
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("prismlab-agent-config-io-")
            })
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

#[test]
fn pinned_private_publication_failure_after_sync_leaves_no_final_record() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    let target = paths.private_root.join("resource-snapshots/record.json");
    let bytes = b"complete synthetic private record";
    let mut reached = false;
    let result = replace_with_publisher(&target, bytes, None, |temporary, final_path| {
        reached = true;
        assert_eq!(final_path, target.as_path());
        assert_eq!(read(temporary).unwrap().as_deref(), Some(bytes.as_slice()));
        assert!(!final_path.exists());
        Err(AgentConfigError::StorageUnavailable)
    });
    assert!(
        reached,
        "failure must follow write_all and sync_all, not path validation"
    );
    assert_eq!(result, Err(AgentConfigError::StorageUnavailable));
    assert!(!target.exists());
    let reopened = fixture.initialized();
    assert_eq!(reopened.private_root, paths.private_root);
    write_private(&target, bytes).unwrap();
    assert_eq!(read(&target).unwrap().as_deref(), Some(bytes.as_slice()));
}

#[test]
fn initialization_creates_only_private_storage_and_normalizes_missing_native_paths() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    assert_eq!(
        paths.private_root,
        fs::canonicalize(&fixture.paths.private_root).unwrap()
    );
    assert!(paths.private_root.join("backups").is_dir());
    assert!(!paths.claude_settings.parent().unwrap().exists());
    assert!(!paths.codex_config.parent().unwrap().exists());
    assert!(read(&paths.claude_settings).unwrap().is_none());
    assert_eq!(
        initialize(&paths, &fixture.acl).unwrap().private_root,
        paths.private_root
    );
}

#[test]
fn initialization_rejects_relative_parent_and_overlapping_paths_before_creating_storage() {
    let fixture = Fixture::new();
    let mut paths = fixture.paths.clone();
    paths.private_root = PathBuf::from("relative");
    assert_eq!(
        initialize(&paths, &fixture.acl).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    paths = fixture.paths.clone();
    paths.claude_settings = fixture.root.join("../outside/settings.json");
    assert_eq!(
        initialize(&paths, &fixture.acl).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    paths = fixture.paths.clone();
    paths.private_root = paths.claude_settings.parent().unwrap().to_owned();
    assert_eq!(
        initialize(&paths, &fixture.acl).unwrap_err(),
        AgentConfigError::PathOverlap
    );
    paths = fixture.paths.clone();
    paths.codex_config = paths.claude_settings.clone();
    assert_eq!(
        initialize(&paths, &fixture.acl).unwrap_err(),
        AgentConfigError::PathOverlap
    );
    for field in ["private", "claude", "codex"] {
        paths = fixture.paths.clone();
        let forbidden = paths.forbidden_roots[0].join("child");
        match field {
            "private" => paths.private_root = forbidden,
            "claude" => paths.claude_settings = forbidden.join("settings.json"),
            _ => paths.codex_config = forbidden.join("config.toml"),
        }
        assert_eq!(
            initialize(&paths, &fixture.acl).unwrap_err(),
            AgentConfigError::PathOverlap
        );
    }
    assert!(!fixture.paths.private_root.exists());
}

#[test]
fn initialization_rejects_files_used_as_directories_and_directory_targets() {
    let fixture = Fixture::new();
    fs::write(&fixture.paths.private_root, b"not a directory").unwrap();
    assert_eq!(
        initialize(&fixture.paths, &fixture.acl).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    fs::remove_file(&fixture.paths.private_root).unwrap();
    fs::create_dir(&fixture.paths.claude_settings).unwrap_err();
    fs::create_dir_all(&fixture.paths.claude_settings).unwrap();
    assert_eq!(
        initialize(&fixture.paths, &fixture.acl).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    let not_parent = fixture.root.join("file-parent");
    fs::write(&not_parent, b"cannot contain a child").unwrap();
    assert!(resolve(&not_parent.join("child")).is_err());
}

#[test]
fn private_file_create_replace_read_and_remove_preserve_explicit_creation_semantics() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    let path = paths.private_root.join("channels.json");
    create_private(&path, b"first synthetic secret").unwrap();
    assert_eq!(read(&path).unwrap().unwrap(), b"first synthetic secret");
    assert!(create_private(&path, b"must not overwrite").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"first synthetic secret");
    write_private(&path, b"replacement synthetic secret").unwrap();
    assert_eq!(
        read(&path).unwrap().unwrap(),
        b"replacement synthetic secret"
    );
    remove(&path).unwrap();
    remove(&path).unwrap();
    assert_eq!(read(&path).unwrap(), None);
}

#[test]
fn native_replace_creates_missing_parents_then_preserves_existing_bytes_on_rejection() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    fixture
        .native(&paths.claude_settings, b"first native config")
        .unwrap();
    fixture
        .native(&paths.claude_settings, b"second native config")
        .unwrap();
    assert_eq!(
        read(&paths.claude_settings).unwrap().unwrap(),
        b"second native config"
    );
    let invalid = paths.claude_settings.join("child.json");
    assert!(fixture.native(&invalid, b"rejected").is_err());
    assert_eq!(
        fs::read(&paths.claude_settings).unwrap(),
        b"second native config"
    );
    assert_eq!(
        fs::read_dir(paths.claude_settings.parent().unwrap())
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn one_directory_setup_covers_repeated_private_io_without_further_acl_calls() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.paths.private_root.join("backups")).unwrap();
    for name in ["channels.json", "applied.json", "backups/legacy.bin"] {
        fs::write(fixture.paths.private_root.join(name), b"synthetic legacy").unwrap();
    }
    let paths = fixture.initialized();
    assert_eq!(
        fixture.acl.directories.lock().unwrap().as_slice(),
        std::slice::from_ref(&paths.private_root)
    );
    for _ in 0..64 {
        let _lock = lock(&paths.private_root).unwrap();
        read(&paths.private_root.join("channels.json")).unwrap();
        write_private(
            &paths.private_root.join("channels.json"),
            b"synthetic private",
        )
        .unwrap();
        let backup = paths.private_root.join("backups/new.bin");
        create_private(&backup, b"synthetic backup").unwrap();
        remove(&backup).unwrap();
    }
    assert_eq!(fixture.acl.directories.lock().unwrap().len(), 1);
    assert!(fixture.acl.copies.lock().unwrap().is_empty());

    fixture
        .native(&paths.claude_settings, b"first native")
        .unwrap();
    fixture
        .native(&paths.claude_settings, b"second native")
        .unwrap();
    let copies = fixture.acl.copies.lock().unwrap();
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[0].0, paths.private_root.join(LOCK_FILE));
    assert_eq!(copies[1].0, paths.claude_settings);
    assert_eq!(copies[0].1.parent(), paths.claude_settings.parent());
    assert_eq!(copies[1].1.parent(), paths.claude_settings.parent());
    assert_eq!(fixture.acl.directories.lock().unwrap().len(), 1);
}

#[test]
fn directory_backend_failure_stops_initialization_before_creating_storage_files() {
    let fixture = Fixture::new();
    fixture.acl.fail_directory.store(true, Ordering::SeqCst);
    assert_eq!(
        initialize(&fixture.paths, &fixture.acl).unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    assert_eq!(fixture.acl.directories.lock().unwrap().len(), 1);
    assert!(!fixture.paths.private_root.join("backups").exists());
    assert!(!fixture.paths.private_root.join(LOCK_FILE).exists());
    assert!(!fixture.paths.claude_settings.parent().unwrap().exists());
}

#[test]
fn native_creation_requires_existing_private_lock_before_copying_any_acl() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    assert_eq!(
        replace_native(
            &paths.claude_settings,
            b"not written",
            &paths.private_root,
            &fixture.acl,
            None,
        )
        .unwrap_err(),
        AgentConfigError::UnsafePath
    );
    assert!(fixture.acl.copies.lock().unwrap().is_empty());
    assert!(!paths.claude_settings.parent().unwrap().exists());
}

#[test]
fn copy_failure_precedes_payload_and_preserves_missing_or_existing_native_target() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    fixture.acl.fail_copy.store(true, Ordering::SeqCst);
    assert_eq!(
        fixture
            .native(&paths.claude_settings, b"synthetic secret")
            .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    let parent = paths.claude_settings.parent().unwrap();
    assert!(!paths.claude_settings.exists());
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
    fs::write(&paths.claude_settings, b"original native").unwrap();
    assert_eq!(
        fixture
            .native(&paths.claude_settings, b"synthetic secret")
            .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    assert_eq!(
        fs::read(&paths.claude_settings).unwrap(),
        b"original native"
    );
    assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
    assert_eq!(fixture.acl.copies.lock().unwrap().len(), 2);
}

#[test]
fn system_backend_rejects_invalid_paths_and_item_types_before_running_a_helper() {
    let fixture = Fixture::new();
    let backend = SystemAclBackend;
    for path in [Path::new("relative"), fixture.paths.private_root.as_path()] {
        assert_eq!(
            backend.secure_private_directory(path).unwrap_err(),
            AgentConfigError::UnsafePath
        );
    }
    let file = fixture.root.join("ordinary-file");
    fs::write(&file, b"synthetic data").unwrap();
    assert_eq!(
        backend.secure_private_directory(&file).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    assert_eq!(
        backend
            .copy_acl(&fixture.root.join("missing"), &file)
            .unwrap_err(),
        AgentConfigError::UnsafePath
    );
    assert_eq!(
        backend.copy_acl(&file, &fixture.root).unwrap_err(),
        AgentConfigError::UnsafePath
    );
}

#[test]
fn oversized_input_and_files_are_bounded_without_partial_output() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    let bytes = vec![b'x'; MAX_BYTES as usize + 1];
    let output = paths.private_root.join("large.json");
    assert_eq!(
        write_private(&output, &bytes).unwrap_err(),
        AgentConfigError::InvalidNativeConfiguration
    );
    assert_eq!(
        create_private(&output, &bytes).unwrap_err(),
        AgentConfigError::InvalidNativeConfiguration
    );
    assert!(!output.exists());
    let file = File::create(&output).unwrap();
    file.set_len(MAX_BYTES + 1).unwrap();
    drop(file);
    assert_eq!(
        read(&output).unwrap_err(),
        AgentConfigError::InvalidNativeConfiguration
    );
}

#[test]
fn lock_is_exclusive_and_released_on_drop() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    let first = lock(&paths.private_root).unwrap();
    assert_eq!(
        lock(&paths.private_root).unwrap_err(),
        AgentConfigError::Busy
    );
    drop(first);
    drop(lock(&paths.private_root).unwrap());
    assert_eq!(
        lock(&fixture.root.join("missing")).unwrap_err(),
        AgentConfigError::UnsafePath
    );
}

#[test]
fn hard_linked_native_private_backup_and_lock_leaves_are_rejected() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    let original = fixture.root.join("original");
    fs::write(&original, b"unchanged").unwrap();
    for target in [
        paths.claude_settings.clone(),
        paths.private_root.join("channels.json"),
        paths.private_root.join("backups/linked.bin"),
        paths.private_root.join(LOCK_FILE),
    ] {
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        if target == paths.private_root.join(LOCK_FILE) {
            // Earlier native checks create the synthetic lock. Replace that
            // ordinary fixture file with a hard link for this final case.
            fs::remove_file(&target).unwrap();
        }
        fs::hard_link(&original, &target).unwrap();
        assert_eq!(read(&target).unwrap_err(), AgentConfigError::UnsafePath);
        assert_eq!(
            write_private(&target, b"no").unwrap_err(),
            AgentConfigError::UnsafePath
        );
        assert_eq!(
            fixture.native(&target, b"no").unwrap_err(),
            AgentConfigError::UnsafePath
        );
        assert_eq!(remove(&target).unwrap_err(), AgentConfigError::UnsafePath);
        let directories = fixture.acl.directories.lock().unwrap().len();
        assert_eq!(
            initialize(&paths, &fixture.acl).unwrap_err(),
            AgentConfigError::UnsafePath
        );
        assert_eq!(fixture.acl.directories.lock().unwrap().len(), directories);
        fs::remove_file(&target).unwrap();
    }
    assert_eq!(fs::read(original).unwrap(), b"unchanged");
}

#[test]
fn relative_and_invalid_leaf_operations_return_non_sensitive_errors() {
    assert_eq!(
        read(Path::new("relative")).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    assert_eq!(
        remove(Path::new("relative")).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    let fixture = Fixture::new();
    let invalid = fixture.root.join("bad\0synthetic-secret");
    let error = write_private(&invalid, b"synthetic-secret").unwrap_err();
    assert_eq!(error, AgentConfigError::StorageUnavailable);
    assert!(!format!("{error:?} {error}").contains("synthetic-secret"));
    let first = random_id().unwrap();
    assert_eq!(first.len(), 32);
    assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(first, random_id().unwrap());
}

#[cfg(any(windows, unix))]
#[test]
fn symbolic_link_leaves_and_ancestors_are_not_followed() {
    let fixture = Fixture::new();
    let paths = fixture.initialized();
    let destination = fixture.root.join("outside");
    fs::create_dir(&destination).unwrap();
    let link = fixture.root.join("linked");
    #[cfg(windows)]
    let created = directory_link(&destination, &link);
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink(&destination, &link);
    if let Err(error) = created {
        panic!("cannot create fixture link: {error}");
    }
    let mut linked_paths = paths.clone();
    linked_paths.private_root = link.join("private");
    assert_eq!(
        initialize(&linked_paths, &fixture.acl).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    for path in [&link, &link.join("settings.json")] {
        assert_eq!(read(path).unwrap_err(), AgentConfigError::UnsafePath);
        assert_eq!(
            fixture.native(path, b"no").unwrap_err(),
            AgentConfigError::UnsafePath
        );
    }
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[cfg(windows)]
fn directory_link(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    match std::os::windows::fs::symlink_dir(source, destination) {
        Ok(()) => return Ok(()),
        Err(error)
            if error.raw_os_error() == Some(1314)
                || error.kind() == std::io::ErrorKind::PermissionDenied => {}
        Err(error) => return Err(error),
    }
    // A directory junction is an actual reparse point but needs no symlink
    // privilege or elevation. Both endpoints remain inside this fixture.
    let status = Command::new(powershell().unwrap())
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", r#"
$ErrorActionPreference = 'Stop'
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Management\Microsoft.PowerShell.Management.psd1')) -ErrorAction Stop
New-Item -ItemType Junction -Path $env:PRISMLAB_TEST_LINK -Target $env:PRISMLAB_TEST_LINK_SOURCE -ErrorAction Stop | Out-Null
"#])
        .env("PRISMLAB_TEST_LINK", destination)
        .env("PRISMLAB_TEST_LINK_SOURCE", source)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(
            "cannot create synthetic reparse point",
        ))
    }
}

#[cfg(unix)]
#[test]
fn unix_private_modes_and_native_owner_modes_are_preserved() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.paths.private_root.join("backups")).unwrap();
    let legacy = fixture.paths.private_root.join("backups/legacy.bin");
    fs::write(&legacy, b"synthetic legacy").unwrap();
    fs::set_permissions(&legacy, fs::Permissions::from_mode(0o666)).unwrap();
    let paths = fixture.initialized_with(&SystemAclBackend);
    assert_eq!(
        fs::metadata(&paths.private_root).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(fs::metadata(legacy).unwrap().mode() & 0o777, 0o600);
    let private = paths.private_root.join("channels.json");
    create_private(&private, b"private").unwrap();
    assert_eq!(fs::metadata(private).unwrap().mode() & 0o777, 0o600);
    fixture
        .native_with(&paths.claude_settings, b"original", &SystemAclBackend)
        .unwrap();
    fs::set_permissions(&paths.claude_settings, fs::Permissions::from_mode(0o640)).unwrap();
    let before = fs::metadata(&paths.claude_settings).unwrap();
    fixture
        .native_with(&paths.claude_settings, b"updated", &SystemAclBackend)
        .unwrap();
    let after = fs::metadata(&paths.claude_settings).unwrap();
    assert_eq!(
        (after.uid(), after.gid(), after.mode()),
        (before.uid(), before.gid(), before.mode())
    );
}

#[cfg(windows)]
struct DiagnosticSystemAcl;

#[cfg(windows)]
impl AclBackend for DiagnosticSystemAcl {
    fn secure_private_directory(&self, path: &Path) -> Result<(), AgentConfigError> {
        SystemAclBackend.secure_private_directory(path)
    }

    fn copy_acl(&self, source: &Path, destination: &Path) -> Result<(), AgentConfigError> {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        let result = SystemAclBackend.copy_acl(source, destination);
        if result.is_err() {
            // Only synthetic fixture descriptors are reported. The production
            // helper remains silent, and this destination is still empty.
            assert_eq!(fs::metadata(destination).unwrap().len(), 0);
            let script = ACL_SCRIPT.replace(
                "if ($actual.GetSecurityDescriptorSddlForm($sections) -ne $expected) { exit 1 }",
                "if ($actual.GetSecurityDescriptorSddlForm($sections) -ne $expected) { Write-Output ('expected=' + $expected); Write-Output ('actual=' + $actual.GetSecurityDescriptorSddlForm($sections)); exit 1 }",
            ).replace(
                "} catch { exit 1 }",
                "} catch { $inner = ''; if ($_.Exception.InnerException) { $inner = $_.Exception.InnerException.GetType().FullName }; Write-Output ('exception=' + $_.Exception.GetType().FullName + ';inner=' + $inner + ';line=' + $_.InvocationInfo.ScriptLineNumber); exit 1 }",
            );
            let same_parent = source
                .parent()
                .zip(destination.parent())
                .is_some_and(|(left, right)| same_path(left, right));
            let output = Command::new(powershell().unwrap())
                .args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &script,
                ])
                .env("PRISMLAB_CONFIG_ACL_MODE", "copy")
                .env("PRISMLAB_CONFIG_ACL_SOURCE", shell_path(source).unwrap())
                .env("PRISMLAB_CONFIG_ACL_PATH", shell_path(destination).unwrap())
                .env(
                    "PRISMLAB_CONFIG_ACL_FREEZE",
                    if same_parent { "0" } else { "1" },
                )
                .stdin(Stdio::null())
                .creation_flags(0x0800_0000)
                .output()
                .unwrap();
            eprintln!(
                "synthetic ACL diagnostic: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
        result
    }
}

#[cfg(windows)]
fn fixture_powershell(script: &str, paths: &[PathBuf]) -> std::process::Output {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let paths = paths
        .iter()
        .map(|path| shell_path(path).unwrap())
        .collect::<Vec<_>>();
    Command::new(powershell().unwrap())
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .env(
            "PRISMLAB_TEST_ACL_PATHS",
            serde_json::to_string(&paths).unwrap(),
        )
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000)
        .output()
        .unwrap()
}

#[cfg(windows)]
fn inspect_acls(paths: &[PathBuf]) -> Vec<serde_json::Value> {
    let output = fixture_powershell(
        r#"
$ErrorActionPreference = 'Stop'
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')) -ErrorAction Stop
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1')) -ErrorAction Stop
$results = @()
$sections = [System.Security.AccessControl.AccessControlSections]::Access -bor [System.Security.AccessControl.AccessControlSections]::Owner -bor [System.Security.AccessControl.AccessControlSections]::Group
foreach ($path in (ConvertFrom-Json -InputObject $env:PRISMLAB_TEST_ACL_PATHS)) {
  $acl = Get-Acl -LiteralPath $path
  $rules = @()
  foreach ($rule in $acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])) {
    $rules += [pscustomobject]@{ Sid=$rule.IdentityReference.Value; Inherited=$rule.IsInherited; Rights=$rule.FileSystemRights.ToString(); Type=$rule.AccessControlType.ToString() }
  }
  $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
  $results += [pscustomobject]@{ Protected=$acl.AreAccessRulesProtected; Owner=$acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value; Group=$acl.GetGroup([System.Security.Principal.SecurityIdentifier]).Value; Current=$identity.User.Value; DefaultOwner=$identity.Owner.Value; Rules=$rules; Sddl=$acl.GetSecurityDescriptorSddlForm($sections) }
}
ConvertTo-Json -InputObject @($results) -Depth 5 -Compress
"#,
        paths,
    );
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[cfg(windows)]
fn assert_private_acl(acl: &serde_json::Value, protected: bool) {
    assert_eq!(acl["Protected"], protected);
    // Non-elevated tokens default new file ownership to `Current` (TokenUser);
    // elevated Administrator tokens default it to `DefaultOwner` (BUILTIN\Administrators)
    // while strictly inheriting the protected DACL restricted to Current + SYSTEM.
    assert!(
        acl["Owner"] == acl["Current"] || acl["Owner"] == acl["DefaultOwner"],
        "unexpected owner {:?}; current={:?}, default_owner={:?}",
        acl["Owner"],
        acl["Current"],
        acl["DefaultOwner"]
    );
    let rules = acl["Rules"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    for rule in rules {
        assert!(rule["Sid"] == acl["Current"] || rule["Sid"] == "S-1-5-18");
        assert_eq!(rule["Inherited"], !protected);
        assert_eq!(rule["Rights"], "FullControl");
        assert_eq!(rule["Type"], "Allow");
    }
}

#[cfg(windows)]
fn add_wide_acl(paths: &[PathBuf], protected: bool) {
    let script = if protected {
        r#"
$ErrorActionPreference = 'Stop'
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')) -ErrorAction Stop
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1')) -ErrorAction Stop
foreach ($path in (ConvertFrom-Json -InputObject $env:PRISMLAB_TEST_ACL_PATHS)) {
  $acl = Get-Acl -LiteralPath $path
  $acl.SetAccessRuleProtection($true, $true)
  $inherit = [System.Security.AccessControl.InheritanceFlags]::None
  if ([System.IO.Directory]::Exists($path)) { $inherit = [System.Security.AccessControl.InheritanceFlags]::ContainerInherit -bor [System.Security.AccessControl.InheritanceFlags]::ObjectInherit }
  $users = [System.Security.Principal.SecurityIdentifier]::new('S-1-5-32-545')
  $acl.AddAccessRule([System.Security.AccessControl.FileSystemAccessRule]::new($users, [System.Security.AccessControl.FileSystemRights]::Read, $inherit, [System.Security.AccessControl.PropagationFlags]::None, [System.Security.AccessControl.AccessControlType]::Allow))
  if ([System.IO.Directory]::Exists($path)) { [System.IO.Directory]::SetAccessControl($path, $acl) }
  else { [System.IO.File]::SetAccessControl($path, $acl) }
}
"#
    } else {
        r#"
$ErrorActionPreference = 'Stop'
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')) -ErrorAction Stop
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1')) -ErrorAction Stop
foreach ($path in (ConvertFrom-Json -InputObject $env:PRISMLAB_TEST_ACL_PATHS)) {
  $acl = Get-Acl -LiteralPath $path
  $acl.SetAccessRuleProtection($true, $false)
  foreach ($rule in @($acl.GetAccessRules($true, $false, [System.Security.Principal.SecurityIdentifier]))) { $acl.RemoveAccessRuleSpecific($rule) }
  $acl.SetAccessRuleProtection($false, $false)
  [System.IO.File]::SetAccessControl($path, $acl)
}
"#
    };
    assert!(fixture_powershell(script, paths).status.success());
}

#[cfg(windows)]
#[test]
fn windows_one_root_setup_normalizes_legacy_entries_and_new_private_files_inherit() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.paths.private_root.join("backups")).unwrap();
    for name in [
        "channels.json",
        "applied.json",
        LOCK_FILE,
        "backups/previous.bin",
    ] {
        fs::write(fixture.paths.private_root.join(name), b"synthetic data").unwrap();
    }
    let existing = [
        "",
        "channels.json",
        "applied.json",
        LOCK_FILE,
        "backups",
        "backups/previous.bin",
    ]
    .map(|name| fixture.paths.private_root.join(name));
    add_wide_acl(&existing, true);
    let before = inspect_acls(&existing);
    assert!(before.iter().all(|acl| acl["Protected"] == true));
    assert!(before.iter().all(|acl| {
        acl["Rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rule| rule["Sid"] == "S-1-5-32-545")
    }));
    let paths = fixture.initialized_with(&SystemAclBackend);
    for (index, acl) in inspect_acls(&existing).iter().enumerate() {
        assert_private_acl(acl, index == 0);
        assert_eq!(acl["Owner"], acl["Current"]);
    }
    let _lock = lock(&paths.private_root).unwrap();
    let backup = paths.private_root.join("backups/new.bin");
    create_private(&backup, b"synthetic backup").unwrap();
    let channels = paths.private_root.join("channels.json");
    write_private(&channels, b"synthetic replacement").unwrap();
    for acl in inspect_acls(&[backup, channels, paths.private_root.join(LOCK_FILE)]) {
        assert_private_acl(&acl, false);
    }
}

#[cfg(windows)]
#[test]
fn windows_new_native_freezes_private_acl_and_existing_native_preserves_exact_descriptor() {
    let fixture = Fixture::new();
    let paths = fixture.initialized_with(&SystemAclBackend);
    let parent = paths.claude_settings.parent().unwrap();
    fs::create_dir(parent).unwrap();
    add_wide_acl(&[parent.to_owned()], true);
    fixture
        .native_with(&paths.claude_settings, b"new native", &DiagnosticSystemAcl)
        .unwrap();
    let new_acl = inspect_acls(std::slice::from_ref(&paths.claude_settings)).remove(0);
    assert_private_acl(&new_acl, true);
    let lock_acl = inspect_acls(&[paths.private_root.join(LOCK_FILE)]).remove(0);
    assert_eq!(new_acl["Owner"], lock_acl["Owner"]);
    assert_eq!(new_acl["Group"], lock_acl["Group"]);
    add_wide_acl(std::slice::from_ref(&paths.claude_settings), false);
    let before = inspect_acls(std::slice::from_ref(&paths.claude_settings)).remove(0);
    assert_eq!(before["Protected"], false);
    assert!(
        before["Rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rule| rule["Sid"] == "S-1-5-32-545")
    );
    fixture
        .native_with(
            &paths.claude_settings,
            b"updated native",
            &DiagnosticSystemAcl,
        )
        .unwrap();
    let after = inspect_acls(std::slice::from_ref(&paths.claude_settings)).remove(0);
    assert_eq!(after["Sddl"], before["Sddl"]);
    assert_eq!(fs::read(&paths.claude_settings).unwrap(), b"updated native");
}

#[cfg(windows)]
#[test]
fn windows_literal_unicode_and_quoted_paths_never_become_script_text() {
    let fixture = Fixture::new();
    fixture.initialized_with(&SystemAclBackend);
    let target = fixture
        .root
        .join("原生 ['quoted']; # 目录")
        .join("settings.json");
    fixture
        .native_with(&target, b"synthetic first", &DiagnosticSystemAcl)
        .unwrap();
    fixture
        .native_with(&target, b"synthetic second", &DiagnosticSystemAcl)
        .unwrap();
    assert_eq!(read(&target).unwrap().unwrap(), b"synthetic second");
    assert_eq!(
        shell_path(Path::new(r"\\?\UNC\server\share\file")).unwrap(),
        r"\\server\share\file"
    );
}

#[cfg(windows)]
#[test]
fn windows_acl_helpers_are_process_locally_bounded_under_concurrent_callers() {
    use std::sync::{
        Arc, Barrier, TryLockError,
        atomic::{AtomicUsize, Ordering},
    };

    let permit = acl_permit().unwrap();
    std::thread::scope(|scope| {
        let blocked =
            scope.spawn(|| matches!(ACL_HELPER.try_lock(), Err(TryLockError::WouldBlock)));
        assert!(blocked.join().unwrap());
    });
    drop(permit);

    const CALLERS: usize = 12;
    let start = Arc::new(Barrier::new(CALLERS));
    let active = Arc::new(AtomicUsize::new(0));
    let maximum = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..CALLERS {
            let (start, active, maximum) = (
                Arc::clone(&start),
                Arc::clone(&active),
                Arc::clone(&maximum),
            );
            scope.spawn(move || {
                start.wait();
                let _permit = acl_permit().unwrap();
                let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                maximum.fetch_max(count, Ordering::SeqCst);
                std::thread::yield_now();
                active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert_eq!(maximum.load(Ordering::SeqCst), 1);
}

#[cfg(windows)]
#[test]
fn windows_acl_script_failure_and_readonly_replace_fail_closed() {
    let fixture = Fixture::new();
    let paths = fixture.initialized_with(&SystemAclBackend);
    assert_eq!(ACL_HELPER_TIMEOUT, std::time::Duration::from_secs(30));
    assert_eq!(
        run_acl(
            &fixture.root.join("missing.exe"),
            "private",
            &paths.private_root,
            None
        )
        .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    assert_eq!(
        run_acl(
            &powershell().unwrap(),
            "invalid-mode",
            &paths.private_root,
            None
        )
        .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    fixture
        .native_with(&paths.claude_settings, b"unchanged", &DiagnosticSystemAcl)
        .unwrap();
    let mut permissions = fs::metadata(&paths.claude_settings).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&paths.claude_settings, permissions.clone()).unwrap();
    assert_eq!(
        fixture
            .native_with(
                &paths.claude_settings,
                b"not published",
                &DiagnosticSystemAcl
            )
            .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    assert_eq!(fs::read(&paths.claude_settings).unwrap(), b"unchanged");
    // Windows-only fixture cleanup: clear the DOS attribute, not Unix modes.
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&paths.claude_settings, permissions).unwrap();
    assert_eq!(
        fs::read_dir(paths.claude_settings.parent().unwrap())
            .unwrap()
            .count(),
        1
    );
}
