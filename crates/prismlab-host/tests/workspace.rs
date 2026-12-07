use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_domain::{ProjectId, SessionId};
use prismlab_host::{
    ConversationLease, WorkspaceError, WorkspaceLease, WorkspaceRebindPlan, workspace_lock_dir,
    workspace_lock_dir_in,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Directories {
    root: PathBuf,
    workspace: PathBuf,
    private: PathBuf,
    other: PathBuf,
    extra_workspaces: Vec<PathBuf>,
}

fn cleanup_lock_bucket(workspace: &Path) {
    if let Ok(bucket) = workspace_lock_dir(workspace) {
        let _ = fs::remove_dir_all(bucket);
    }
}

impl Directories {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-workspace-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let workspace = root.join("workspace");
        let private = root.join("private");
        let other = root.join("other");
        for path in [&workspace, &private, &other] {
            fs::create_dir(path).unwrap();
        }
        Self {
            root,
            workspace,
            private,
            other,
            extra_workspaces: Vec::new(),
        }
    }

    fn track_workspace(&mut self, path: PathBuf) -> PathBuf {
        self.extra_workspaces.push(path.clone());
        path
    }

    fn acquire(&self) -> Result<WorkspaceLease, WorkspaceError> {
        WorkspaceLease::acquire(
            &self.workspace,
            &self.private,
            ProjectId::new("project").unwrap(),
        )
    }
}

impl Drop for Directories {
    fn drop(&mut self) {
        for path in [&self.workspace, &self.private, &self.other]
            .into_iter()
            .chain(self.extra_workspaces.iter())
        {
            cleanup_lock_bucket(path);
        }
        // Only the unique directory created above, and never a resolved path
        // outside the test's temp parent. remove_dir_all does not follow links.
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-workspace-")
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

#[test]
fn conversation_leases_share_one_project_but_bind_distinct_private_state() {
    let dirs = Directories::new();
    let lease = std::sync::Arc::new(dirs.acquire().unwrap());
    let a = ConversationLease::acquire(lease.clone(), "conversation-a").unwrap();
    let b = ConversationLease::acquire(lease.clone(), "conversation-b").unwrap();
    assert_ne!(a.private_directory(), b.private_directory());
    assert!(a.private_directory().starts_with(lease.private_directory()));
    assert!(matches!(dirs.acquire(), Err(WorkspaceError::AlreadyOwned)));
    assert!(matches!(
        ConversationLease::acquire(lease.clone(), "conversation-a"),
        Err(WorkspaceError::AlreadyOwned)
    ));
    let root = a.private_directory().to_path_buf();
    drop(a);
    let a = ConversationLease::acquire(lease.clone(), "conversation-a").unwrap();
    assert_eq!(root, a.private_directory());
    for id in ["default", "../other", "", "a/b", "a\\b"] {
        assert!(matches!(
            ConversationLease::acquire(lease.clone(), id),
            Err(WorkspaceError::InvalidBinding)
        ));
    }
    drop(lease);
    assert!(matches!(dirs.acquire(), Err(WorkspaceError::AlreadyOwned)));
    drop(a);
    drop(b);
    assert!(dirs.acquire().is_ok());
}

#[test]
fn conversation_binding_cannot_be_reused_from_another_conversation() {
    let dirs = Directories::new();
    let lease = std::sync::Arc::new(dirs.acquire().unwrap());
    let a = ConversationLease::acquire(lease.clone(), "a").unwrap();
    let b = ConversationLease::acquire(lease.clone(), "b").unwrap();
    let a_binding = a.private_directory().join(".prismlab-conversation.json");
    let b_binding = b.private_directory().join(".prismlab-conversation.json");
    let original = fs::read(&b_binding).unwrap();
    drop(a);
    drop(b);
    fs::write(a_binding, original).unwrap();
    assert!(matches!(
        ConversationLease::acquire(lease, "a"),
        Err(WorkspaceError::BindingMismatch)
    ));
}

#[test]
fn conversation_database_and_sidecars_cannot_alias_another_team() {
    let dirs = Directories::new();
    let lease = std::sync::Arc::new(dirs.acquire().unwrap());
    let a = ConversationLease::acquire(lease.clone(), "a").unwrap();
    let source = a.private_directory().join("original-file");
    fs::write(&source, "Original content").unwrap();
    let b = ConversationLease::acquire(lease.clone(), "b").unwrap();
    let root = b.private_directory().to_path_buf();
    drop(b);
    for name in [
        "lab.sqlite",
        "lab.sqlite-wal",
        "lab.sqlite-shm",
        "lab.sqlite-journal",
    ] {
        let alias = root.join(name);
        fs::hard_link(&source, &alias).unwrap();
        assert!(matches!(
            ConversationLease::acquire(lease.clone(), "b"),
            Err(WorkspaceError::LinkedMetadata)
        ));
        fs::remove_file(alias).unwrap();
    }
    assert_eq!(fs::read_to_string(source).unwrap(), "Original content");
}

#[test]
fn conversation_private_state_keeps_its_directory_role_after_owner_exit() {
    let mut dirs = Directories::new();
    let lease = std::sync::Arc::new(dirs.acquire().unwrap());
    let a = ConversationLease::acquire(lease.clone(), "a").unwrap();
    let root = dirs.track_workspace(a.private_directory().to_path_buf());
    drop(a);
    assert!(matches!(
        WorkspaceLease::acquire(&root, &dirs.other, ProjectId::new("other").unwrap()),
        Err(WorkspaceError::DirectoryRoleConflict)
    ));
    assert!(matches!(
        WorkspaceLease::acquire(&dirs.other, &root, ProjectId::new("other").unwrap()),
        Err(WorkspaceError::DirectoryRoleConflict)
    ));
    let unclaimed = dirs.track_workspace(lease.private_directory().join("conversations/unclaimed"));
    fs::create_dir(&unclaimed).unwrap();
    let other =
        WorkspaceLease::acquire(&unclaimed, &dirs.other, ProjectId::new("other").unwrap()).unwrap();
    drop(other);
    assert!(matches!(
        ConversationLease::acquire(lease, "unclaimed"),
        Err(WorkspaceError::DirectoryRoleConflict)
    ));
}

#[test]
fn exclusive_owner_releases_on_drop_without_deleting_or_rebinding_metadata() {
    let dirs = Directories::new();
    let lease = dirs.acquire().unwrap();
    let lock_dir = workspace_lock_dir(&dirs.workspace).unwrap();
    let metadata = lock_dir.join("owner.json");
    assert!(!dirs.workspace.join(".prismlab-owner.json").exists());
    assert!(!dirs.workspace.join(".prismlab-owner.lock").exists());
    assert_eq!(lease.project().as_str(), "project");
    assert_eq!(
        lease.workspace(),
        fs::canonicalize(&dirs.workspace).unwrap()
    );
    assert_eq!(
        lease.private_directory(),
        fs::canonicalize(&dirs.private).unwrap()
    );
    assert_eq!(
        lease.database_path(),
        fs::canonicalize(&dirs.private).unwrap().join("lab.sqlite")
    );
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::AlreadyOwned);
    #[cfg(windows)]
    assert!(
        fs::remove_file(lock_dir.join("owner.lock")).is_err(),
        "a held Windows owner file must not be replaceable"
    );
    drop(lease);
    let before = fs::read(&metadata).unwrap();
    let reopened = dirs.acquire().unwrap();
    drop(reopened);
    assert_eq!(fs::read(metadata).unwrap(), before);
    assert_eq!(
        WorkspaceLease::acquire(
            &dirs.workspace,
            &dirs.other,
            ProjectId::new("project").unwrap()
        )
        .unwrap_err(),
        WorkspaceError::BindingMismatch
    );
    assert_eq!(
        WorkspaceLease::acquire(
            &dirs.workspace,
            &dirs.private,
            ProjectId::new("other-project").unwrap()
        )
        .unwrap_err(),
        WorkspaceError::BindingMismatch
    );
}

#[test]
fn invalid_or_overlapping_paths_do_not_create_owner_metadata() {
    let dirs = Directories::new();
    let project = ProjectId::new("project").unwrap();
    assert_eq!(
        WorkspaceLease::acquire("relative".as_ref(), &dirs.private, project.clone()).unwrap_err(),
        WorkspaceError::AbsoluteDirectoryRequired
    );
    assert_eq!(
        WorkspaceLease::acquire(&dirs.workspace, "relative".as_ref(), project.clone()).unwrap_err(),
        WorkspaceError::AbsoluteDirectoryRequired
    );
    assert_eq!(
        WorkspaceLease::acquire(&dirs.workspace, &dirs.workspace, project.clone()).unwrap_err(),
        WorkspaceError::PrivateDirectoryOverlapsWorkspace
    );
    assert_eq!(
        WorkspaceLease::acquire(&dirs.workspace, &dirs.root, project.clone()).unwrap_err(),
        WorkspaceError::PrivateDirectoryOverlapsWorkspace
    );
    let nested = dirs.workspace.join("nested");
    fs::create_dir(&nested).unwrap();
    assert_eq!(
        WorkspaceLease::acquire(&dirs.workspace, &nested, project.clone()).unwrap_err(),
        WorkspaceError::PrivateDirectoryOverlapsWorkspace
    );
    let file = dirs.other.join("file");
    fs::write(&file, b"preserve").unwrap();
    assert_eq!(
        WorkspaceLease::acquire(&file, &dirs.private, project.clone()).unwrap_err(),
        WorkspaceError::NotDirectory
    );
    assert!(matches!(
        WorkspaceLease::acquire(&dirs.other.join("missing"), &dirs.private, project),
        Err(WorkspaceError::Io(_))
    ));
    assert!(!dirs.workspace.join(".prismlab-owner.lock").exists());
    assert!(
        !workspace_lock_dir(&dirs.workspace)
            .unwrap()
            .join("owner.lock")
            .exists()
    );
}

#[test]
fn existing_empty_corrupt_and_future_metadata_are_never_overwritten() {
    let dirs = Directories::new();
    let legacy_path = dirs.workspace.join(".prismlab-owner.json");
    for bytes in [Vec::new(), b"not-json".to_vec(), vec![b'x'; 65537]] {
        fs::write(&legacy_path, &bytes).unwrap();
        assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::InvalidBinding);
        assert_eq!(fs::read(&legacy_path).unwrap(), bytes);
    }
    // Remove only this test's synthetic invalid file to create a fresh fixture.
    fs::remove_file(&legacy_path).unwrap();
    drop(dirs.acquire().unwrap());
    let bucket_path = workspace_lock_dir(&dirs.workspace)
        .unwrap()
        .join("owner.json");
    let valid_bytes = fs::read(&bucket_path).unwrap();
    for bytes in [Vec::new(), b"not-json".to_vec(), vec![b'x'; 65537]] {
        fs::write(&bucket_path, &bytes).unwrap();
        assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::InvalidBinding);
        assert_eq!(fs::read(&bucket_path).unwrap(), bytes);
    }
    let mut binding: serde_json::Value = serde_json::from_slice(&valid_bytes).unwrap();
    binding["format"] = 99.into();
    let bytes = serde_json::to_vec(&binding).unwrap();
    fs::write(&bucket_path, &bytes).unwrap();
    assert_eq!(
        dirs.acquire().unwrap_err(),
        WorkspaceError::UnsupportedBinding
    );
    assert_eq!(fs::read(&bucket_path).unwrap(), bytes);
}

#[test]
fn session_paths_encode_ids_and_keep_each_sessions_files() {
    let dirs = Directories::new();
    let lease = dirs.acquire().unwrap();
    let id = SessionId::new("../../native:session").unwrap();
    let first = lease.session_directory(&id).unwrap();
    assert_eq!(
        first.parent().unwrap(),
        lease.private_directory().join("sessions")
    );
    fs::write(first.join("owned-state"), b"retained").unwrap();
    assert_eq!(lease.session_directory(&id).unwrap(), first);
    assert_eq!(fs::read(first.join("owned-state")).unwrap(), b"retained");
    assert_ne!(
        lease
            .session_directory(&SessionId::new("different").unwrap())
            .unwrap(),
        first
    );
    assert!(!format!("{lease:?}").contains(&dirs.root.to_string_lossy().to_string()));
}

#[test]
fn private_state_has_one_permanent_workspace_binding_in_both_directions() {
    let mut dirs = Directories::new();
    let second = dirs.track_workspace(dirs.root.join("second-workspace"));
    fs::create_dir(&second).unwrap();
    let lease = dirs.acquire().unwrap();
    assert_eq!(
        WorkspaceLease::acquire(&second, &dirs.private, ProjectId::new("project").unwrap())
            .unwrap_err(),
        WorkspaceError::AlreadyOwned
    );
    drop(lease);
    assert_eq!(
        WorkspaceLease::acquire(&second, &dirs.private, ProjectId::new("project").unwrap())
            .unwrap_err(),
        WorkspaceError::BindingMismatch
    );
    assert!(
        !second.join(".prismlab-owner.json").exists(),
        "rejected private state must not bind the other workspace"
    );
    assert!(
        !workspace_lock_dir(&second)
            .unwrap()
            .join("owner.json")
            .exists(),
        "rejected private state must not bind the other workspace in lock store"
    );
    drop(
        WorkspaceLease::acquire(
            &second,
            &dirs.other,
            ProjectId::new("second-project").unwrap(),
        )
        .unwrap(),
    );
    drop(dirs.acquire().unwrap());
}

#[test]
fn simultaneous_first_owners_cannot_leave_an_invalid_initial_binding() {
    use std::sync::Barrier;
    let dirs = Directories::new();
    let start = Barrier::new(2);
    let finish = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let attempt = || {
            start.wait();
            let lease = dirs.acquire();
            // Keep the successful lease until the other contender has returned.
            finish.wait();
            lease.map(|_| ())
        };
        let first = scope.spawn(attempt);
        let second = scope.spawn(attempt);
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .filter_map(|result| result.as_ref().err())
            .all(|error| *error == WorkspaceError::AlreadyOwned)
    );
    drop(dirs.acquire().unwrap());
}

#[test]
fn a_registered_root_cannot_switch_between_shared_and_private_roles() {
    let dirs = Directories::new();
    let lease = dirs.acquire().unwrap();
    let second = ProjectId::new("second-project").unwrap();
    assert_eq!(
        WorkspaceLease::acquire(&dirs.private, &dirs.other, second.clone()).unwrap_err(),
        WorkspaceError::AlreadyOwned
    );
    assert_eq!(
        WorkspaceLease::acquire(&dirs.other, &dirs.workspace, second.clone()).unwrap_err(),
        WorkspaceError::AlreadyOwned
    );
    drop(lease);
    assert_eq!(
        WorkspaceLease::acquire(&dirs.private, &dirs.other, second.clone()).unwrap_err(),
        WorkspaceError::DirectoryRoleConflict
    );
    assert_eq!(
        WorkspaceLease::acquire(&dirs.other, &dirs.workspace, second).unwrap_err(),
        WorkspaceError::DirectoryRoleConflict
    );
    drop(dirs.acquire().unwrap());
}

#[test]
fn hardlinked_control_binding_or_database_files_are_rejected_without_modification() {
    let dirs = Directories::new();
    let outside = dirs.workspace.join("shared-file");
    fs::write(&outside, b"preserve").unwrap();
    for path in [
        dirs.private.join("lab.sqlite"),
        dirs.private.join("lab.sqlite-wal"),
        dirs.private.join("lab.sqlite-shm"),
        dirs.private.join("lab.sqlite-journal"),
        dirs.workspace.join(".prismlab-owner.json"),
        dirs.private.join(".prismlab-private.json"),
    ] {
        fs::hard_link(&outside, &path).unwrap();
        assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::LinkedMetadata);
        assert_eq!(fs::read(&outside).unwrap(), b"preserve");
        fs::remove_file(path).unwrap();
    }
    // Legacy lock file is never created inside the workspace; hardlinking one is still rejected.
    let legacy_lock = dirs.workspace.join(".prismlab-owner.lock");
    assert!(!legacy_lock.exists());
    fs::hard_link(&outside, &legacy_lock).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::LinkedMetadata);
    assert_eq!(fs::read(&outside).unwrap(), b"preserve");
    fs::remove_file(&legacy_lock).unwrap();

    // Hardlinked owner files inside the private lock bucket are also rejected.
    let lock_dir = workspace_lock_dir(&dirs.workspace).unwrap();
    let bucket_outside = lock_dir.join("outside-file");
    fs::write(&bucket_outside, b"preserve-bucket").unwrap();
    let bucket_lock = lock_dir.join("owner.lock");
    if bucket_lock.exists() {
        fs::remove_file(&bucket_lock).unwrap();
    }
    fs::hard_link(&bucket_outside, &bucket_lock).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::LinkedMetadata);
    assert_eq!(fs::read(&bucket_outside).unwrap(), b"preserve-bucket");
    fs::remove_file(&bucket_lock).unwrap();

    let bucket_binding = lock_dir.join("owner.json");
    fs::hard_link(&bucket_outside, &bucket_binding).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::LinkedMetadata);
    assert_eq!(fs::read(&bucket_outside).unwrap(), b"preserve-bucket");
    fs::remove_file(&bucket_binding).unwrap();
    fs::remove_file(&bucket_outside).unwrap();
}

#[test]
fn non_directory_session_roots_and_non_file_control_paths_are_rejected() {
    let dirs = Directories::new();
    fs::create_dir(dirs.workspace.join(".prismlab-owner.lock")).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::InvalidBinding);
    fs::remove_dir(dirs.workspace.join(".prismlab-owner.lock")).unwrap();
    let lock_dir = workspace_lock_dir(&dirs.workspace).unwrap();
    let bucket_lock = lock_dir.join("owner.lock");
    if bucket_lock.exists() {
        fs::remove_file(&bucket_lock).unwrap();
    }
    fs::create_dir(&bucket_lock).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::InvalidBinding);
    fs::remove_dir(&bucket_lock).unwrap();
    fs::create_dir(dirs.private.join("lab.sqlite")).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::InvalidBinding);
    fs::remove_dir(dirs.private.join("lab.sqlite")).unwrap();
    let lease = dirs.acquire().unwrap();
    fs::write(dirs.private.join("sessions"), b"preserve").unwrap();
    assert_eq!(
        lease
            .session_directory(&SessionId::new("session").unwrap())
            .unwrap_err(),
        WorkspaceError::NotDirectory
    );
    assert_eq!(
        fs::read(dirs.private.join("sessions")).unwrap(),
        b"preserve"
    );
}

#[test]
fn another_process_cannot_open_a_held_workspace() {
    let dirs = Directories::new();
    let executable = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("host_fixture{}", std::env::consts::EXE_SUFFIX));
    let run = || {
        let mut command = Command::new(&executable);
        command
            .arg("workspace-lock")
            .arg(&dirs.workspace)
            .arg(&dirs.private)
            .arg("project")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command.status().unwrap().code().unwrap()
    };
    let lease = dirs.acquire().unwrap();
    assert_eq!(run(), 23);
    drop(lease);
    assert_eq!(run(), 0);
}

#[cfg(unix)]
#[test]
fn linked_control_files_and_session_roots_cannot_escape_private_state() {
    use std::os::unix::fs::symlink;
    let dirs = Directories::new();
    let target = dirs.other.join("outside");
    fs::write(&target, b"keep").unwrap();
    symlink(&target, dirs.workspace.join(".prismlab-owner.lock")).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::LinkedMetadata);
    fs::remove_file(dirs.workspace.join(".prismlab-owner.lock")).unwrap();
    symlink(&target, dirs.private.join("lab.sqlite")).unwrap();
    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::LinkedMetadata);
    fs::remove_file(dirs.private.join("lab.sqlite")).unwrap();
    let lease = dirs.acquire().unwrap();
    symlink(&dirs.other, dirs.private.join("sessions")).unwrap();
    assert_eq!(
        lease
            .session_directory(&SessionId::new("session").unwrap())
            .unwrap_err(),
        WorkspaceError::LinkedMetadata
    );
    assert_eq!(fs::read(target).unwrap(), b"keep");
}

#[test]
fn workspace_errors_are_stable_and_do_not_include_path_or_payload() {
    use std::error::Error;
    for error in [
        WorkspaceError::AbsoluteDirectoryRequired,
        WorkspaceError::NotDirectory,
        WorkspaceError::PrivateDirectoryOverlapsWorkspace,
        WorkspaceError::AlreadyOwned,
        WorkspaceError::LinkedMetadata,
        WorkspaceError::InvalidBinding,
        WorkspaceError::UnsupportedBinding,
        WorkspaceError::BindingMismatch,
        WorkspaceError::DirectoryRoleConflict,
        WorkspaceError::Io(std::io::ErrorKind::PermissionDenied),
    ] {
        assert!(!error.to_string().is_empty());
        assert!(error.source().is_none());
    }
}

#[test]
fn acquiring_workspace_lease_leaves_zero_owner_files_in_workspace() {
    let dirs = Directories::new();
    fs::write(dirs.workspace.join("user-note.txt"), b"hello").unwrap();
    let lease = dirs.acquire().unwrap();
    let entries: Vec<String> = fs::read_dir(&dirs.workspace)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["user-note.txt"]);
    let lock_dir = workspace_lock_dir(&dirs.workspace).unwrap();
    assert!(lock_dir.join("owner.lock").is_file());
    assert!(lock_dir.join("owner.json").is_file());
    drop(lease);
    let entries_after: Vec<String> = fs::read_dir(&dirs.workspace)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries_after, vec!["user-note.txt"]);
}

#[test]
fn two_leases_on_same_workspace_with_different_private_and_project_collide() {
    let dirs = Directories::new();
    let lease = WorkspaceLease::acquire(
        &dirs.workspace,
        &dirs.private,
        ProjectId::new("project-alpha").unwrap(),
    )
    .unwrap();
    assert_eq!(
        WorkspaceLease::acquire(
            &dirs.workspace,
            &dirs.other,
            ProjectId::new("project-beta").unwrap(),
        )
        .unwrap_err(),
        WorkspaceError::AlreadyOwned
    );
    assert!(!dirs.workspace.join(".prismlab-owner.lock").exists());
    assert!(!dirs.workspace.join(".prismlab-owner.json").exists());
    assert!(!dirs.other.join(".prismlab-private.json").exists());
    drop(lease);
}

#[test]
fn legacy_workspace_owner_files_matching_project_migrate_and_self_clean() {
    let dirs = Directories::new();
    let canonical_ws = fs::canonicalize(&dirs.workspace).unwrap();
    let canonical_priv = fs::canonicalize(&dirs.private).unwrap();
    let legacy_binding_json = serde_json::json!({
        "format": 1,
        "project": "project",
        "workspace": canonical_ws,
        "private_directory": canonical_priv,
    });
    let encoded = serde_json::to_vec(&legacy_binding_json).unwrap();
    let legacy_json = dirs.workspace.join(".prismlab-owner.json");
    let legacy_lock = dirs.workspace.join(".prismlab-owner.lock");
    fs::write(&legacy_json, &encoded).unwrap();
    fs::write(&legacy_lock, b"").unwrap();
    fs::write(dirs.private.join(".prismlab-private.json"), &encoded).unwrap();

    // Before migration, read_workspace_binding falls back to the legacy file.
    let before_identity = WorkspaceLease::read_workspace_binding(&dirs.workspace)
        .unwrap()
        .expect("legacy binding should be readable before migration");
    assert_eq!(before_identity.project().as_str(), "project");
    assert_eq!(before_identity.workspace(), canonical_ws.as_path());
    assert_eq!(
        before_identity.private_directory(),
        canonical_priv.as_path()
    );

    // Acquire validates, migrates to the private lock store, and deletes legacy files.
    let lease = dirs.acquire().unwrap();
    assert!(
        !legacy_json.exists(),
        "legacy .prismlab-owner.json should be cleaned"
    );
    assert!(
        !legacy_lock.exists(),
        "legacy .prismlab-owner.lock should be cleaned"
    );
    let lock_dir = workspace_lock_dir(&dirs.workspace).unwrap();
    assert!(lock_dir.join("owner.json").is_file());
    assert!(lock_dir.join("owner.lock").is_file());

    // read_workspace_binding now reads from the private lock store.
    let after_identity = WorkspaceLease::read_workspace_binding(&dirs.workspace)
        .unwrap()
        .expect("migrated binding should be readable from private lock store");
    assert_eq!(after_identity, before_identity);

    drop(lease);
    let reopened = dirs.acquire().unwrap();
    drop(reopened);
    assert!(!legacy_json.exists());
    assert!(!legacy_lock.exists());
}

#[test]
fn legacy_workspace_binding_for_different_project_fails_without_deleting_legacy_files() {
    let dirs = Directories::new();
    let canonical_ws = fs::canonicalize(&dirs.workspace).unwrap();
    let canonical_other = fs::canonicalize(&dirs.other).unwrap();
    let other_binding = serde_json::to_vec(&serde_json::json!({
        "format": 1,
        "project": "other-project",
        "workspace": canonical_ws,
        "private_directory": canonical_other,
    }))
    .unwrap();
    let legacy_json = dirs.workspace.join(".prismlab-owner.json");
    let legacy_lock = dirs.workspace.join(".prismlab-owner.lock");
    fs::write(&legacy_json, &other_binding).unwrap();
    fs::write(&legacy_lock, b"").unwrap();

    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::BindingMismatch);
    assert_eq!(
        fs::read(&legacy_json).unwrap(),
        other_binding,
        "mismatched legacy binding must not be modified or deleted"
    );
    assert!(
        legacy_lock.exists(),
        "mismatched legacy lock must not be deleted"
    );
    assert!(
        !workspace_lock_dir(&dirs.workspace)
            .unwrap()
            .join("owner.json")
            .exists(),
        "mismatched legacy binding must not publish a new bucket binding"
    );
}

#[test]
fn held_legacy_workspace_lock_returns_already_owned_without_deleting_it() {
    let dirs = Directories::new();
    let legacy_lock = dirs.workspace.join(".prismlab-owner.lock");
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&legacy_lock)
        .unwrap();
    held.try_lock().unwrap();

    assert_eq!(dirs.acquire().unwrap_err(), WorkspaceError::AlreadyOwned);
    assert!(legacy_lock.exists());
    assert!(
        !workspace_lock_dir(&dirs.workspace)
            .unwrap()
            .join("owner.json")
            .exists()
    );

    held.unlock().unwrap();
    drop(held);
    let lease = dirs.acquire().unwrap();
    assert!(
        !legacy_lock.exists(),
        "unlocked legacy lock should be cleaned"
    );
    drop(lease);
}

#[test]
fn workspace_lock_dir_in_is_deterministic_across_missing_paths_and_windows_case() {
    let dirs = Directories::new();
    let lock_root = dirs.root.join("custom-locks");
    assert_eq!(
        workspace_lock_dir_in(Path::new("relative"), &dirs.workspace).unwrap_err(),
        WorkspaceError::AbsoluteDirectoryRequired
    );
    assert_eq!(
        workspace_lock_dir_in(&lock_root, Path::new("relative")).unwrap_err(),
        WorkspaceError::AbsoluteDirectoryRequired
    );

    let target = dirs.root.join("MovableWorkspace");
    fs::create_dir(&target).unwrap();
    let before_remove = workspace_lock_dir_in(&lock_root, &target).unwrap();
    assert_eq!(before_remove.parent(), Some(lock_root.as_path()));
    let hash = before_remove.file_name().unwrap().to_str().unwrap();
    assert_eq!(hash.len(), 64);
    assert!(
        hash.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );

    // Removing the workspace directory preserves the exact same lock bucket hash.
    fs::remove_dir(&target).unwrap();
    let after_remove = workspace_lock_dir_in(&lock_root, &target).unwrap();
    assert_eq!(before_remove, after_remove);

    #[cfg(windows)]
    {
        let upper = PathBuf::from(r"C:\PrismLabCaseCheck\MyFolder");
        let lower = PathBuf::from(r"c:\prismlabcasecheck\myfolder");
        let verbatim = PathBuf::from(r"\\?\C:\PrismLabCaseCheck\MyFolder");
        assert_eq!(
            workspace_lock_dir_in(&lock_root, &upper).unwrap(),
            workspace_lock_dir_in(&lock_root, &lower).unwrap()
        );
        assert_eq!(
            workspace_lock_dir_in(&lock_root, &upper).unwrap(),
            workspace_lock_dir_in(&lock_root, &verbatim).unwrap()
        );
    }
}

#[test]
fn rebind_moves_private_lock_binding_cleanly_and_supports_undo() {
    let mut dirs = Directories::new();
    let project = ProjectId::new("rebind-project").unwrap();
    let old_ws = dirs.track_workspace(dirs.root.join("old-ws"));
    let new_ws = dirs.track_workspace(dirs.root.join("new-ws"));
    fs::create_dir(&old_ws).unwrap();
    fs::write(old_ws.join("paper.tex"), b"draft").unwrap();

    let lease = WorkspaceLease::acquire(&old_ws, &dirs.private, project.clone()).unwrap();
    let canonical_old = lease.workspace().to_path_buf();
    let canonical_priv = lease.private_directory().to_path_buf();
    drop(lease);

    // Move workspace folder; nothing Lab-owned lives inside it.
    fs::rename(&old_ws, &new_ws).unwrap();
    let canonical_new = fs::canonicalize(&new_ws).unwrap();
    let old_bucket = workspace_lock_dir(&canonical_old).unwrap();
    let new_bucket = workspace_lock_dir(&canonical_new).unwrap();
    assert!(old_bucket.join("owner.json").is_file());
    assert!(!new_ws.join(".prismlab-owner.json").exists());

    WorkspaceRebindPlan::check_eligible(&project, &canonical_old, &canonical_priv, &[]).unwrap();
    let plan = WorkspaceRebindPlan::preview(
        project.clone(),
        &canonical_old,
        &canonical_new,
        &canonical_priv,
        &[],
    )
    .unwrap();
    // Preview must not create any files in new_ws or new_bucket.
    assert!(!new_bucket.exists());

    let guard = plan.commit("op-rebind-1").unwrap();
    assert!(new_bucket.join("owner.json").is_file());
    assert!(!old_bucket.join("owner.json").exists());
    let new_ws_entries: Vec<String> = fs::read_dir(&new_ws)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(new_ws_entries, vec!["paper.tex"]);
    drop(guard);

    let reopened = WorkspaceLease::acquire(&new_ws, &dirs.private, project.clone()).unwrap();
    assert_eq!(reopened.workspace(), canonical_new.as_path());
    drop(reopened);

    // Undo restores the original bucket binding and removes the new bucket binding.
    let undo_guard = plan.undo("op-rebind-1").unwrap();
    assert!(old_bucket.join("owner.json").is_file());
    assert!(!new_bucket.join("owner.json").exists());
    drop(undo_guard);

    fs::rename(&new_ws, &old_ws).unwrap();
    let restored = WorkspaceLease::acquire(&old_ws, &dirs.private, project).unwrap();
    assert_eq!(restored.workspace(), canonical_old.as_path());
    drop(restored);
}

#[test]
fn rebind_migrates_and_cleans_legacy_workspace_owner_files() {
    let mut dirs = Directories::new();
    let project = ProjectId::new("legacy-rebind").unwrap();
    let old_ws = dirs.track_workspace(dirs.root.join("legacy-old"));
    let new_ws = dirs.track_workspace(dirs.root.join("legacy-new"));
    fs::create_dir(&old_ws).unwrap();
    let canonical_old = fs::canonicalize(&old_ws).unwrap();
    let canonical_priv = fs::canonicalize(&dirs.private).unwrap();
    let encoded = serde_json::to_vec(&serde_json::json!({
        "format": 1,
        "project": project.as_str(),
        "workspace": canonical_old,
        "private_directory": canonical_priv,
    }))
    .unwrap();
    fs::write(old_ws.join(".prismlab-owner.json"), &encoded).unwrap();
    fs::write(old_ws.join(".prismlab-owner.lock"), b"").unwrap();
    fs::write(dirs.private.join(".prismlab-private.json"), &encoded).unwrap();

    fs::rename(&old_ws, &new_ws).unwrap();
    let canonical_new = fs::canonicalize(&new_ws).unwrap();
    let plan = WorkspaceRebindPlan::preview(
        project.clone(),
        &canonical_old,
        &canonical_new,
        &canonical_priv,
        &[],
    )
    .unwrap();
    let guard = plan.commit("op-legacy-rebind").unwrap();
    drop(guard);

    assert!(!new_ws.join(".prismlab-owner.json").exists());
    assert!(!new_ws.join(".prismlab-owner.lock").exists());
    assert!(
        workspace_lock_dir(&canonical_new)
            .unwrap()
            .join("owner.json")
            .is_file()
    );
    let lease = WorkspaceLease::acquire(&new_ws, &dirs.private, project).unwrap();
    assert_eq!(lease.workspace(), canonical_new.as_path());
    drop(lease);
}

#[test]
fn env_override_redirects_workspace_lock_root_in_child_process() {
    let dirs = Directories::new();
    let custom_root = dirs.root.join("env-locks");
    let executable = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("host_fixture{}", std::env::consts::EXE_SUFFIX));
    let mut command = Command::new(&executable);
    command
        .arg("workspace-lock")
        .arg(&dirs.workspace)
        .arg(&dirs.private)
        .arg("project")
        .env("PRISMLAB_WORKSPACE_LOCKS_DIR", &custom_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    assert_eq!(command.status().unwrap().code().unwrap(), 0);
    let expected_bucket = workspace_lock_dir_in(&custom_root, &dirs.workspace).unwrap();
    assert!(expected_bucket.join("owner.lock").is_file());
    assert!(expected_bucket.join("owner.json").is_file());
    assert!(!dirs.workspace.join(".prismlab-owner.lock").exists());
    assert!(!dirs.workspace.join(".prismlab-owner.json").exists());
}
