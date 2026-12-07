use super::*;
use prismlab_domain::ProjectId;
use serde_json::Value;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "prismlab-startup-receipt-{}",
                prismlab_collaboration::fresh_id("test").unwrap()
            ));
        fs::create_dir(&root).unwrap();
        for name in ["workspace", "private", "web"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        Self(root)
    }
    fn config(&self) -> Config {
        Config {
            workspace: self.0.join("workspace"),
            private_state: self.0.join("private"),
            project: ProjectId::new("receipt-test").unwrap(),
            web_dir: self.0.join("web"),
            port: 0,
            ready_file: Some(self.0.join("private/web-ready-attempt.json")),
            parent_stdin: false,
            agent_config_root: None,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let parent = fs::canonicalize(std::env::temp_dir()).unwrap();
        if self.0.parent() == Some(parent.as_path())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-startup-receipt-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn receipt_records_only_fixed_error_and_the_exact_launch_identity() {
    let fixture = Fixture::new();
    let config = fixture.config();
    let error = StartupError::ProjectRegistration {
        code: "project_workspace_conflict",
        message: "此 Project 已登记在另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。",
    };
    let path = write(&config, error).unwrap().unwrap();
    assert_eq!(
        path.file_name().unwrap(),
        "web-ready-attempt.json.startup-error.json"
    );
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.len() < MAX_RECEIPT_BYTES);
    let receipt: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(receipt["schema_version"], 1);
    assert_eq!(receipt["project_id"], "receipt-test");
    assert_eq!(receipt["workspace"], config.workspace.to_str().unwrap());
    assert_eq!(
        receipt["ready_file"],
        config.ready_file.as_ref().unwrap().to_str().unwrap()
    );
    assert_eq!(receipt["error"]["code"], "project_workspace_conflict");
    assert!(
        receipt["error"]["message"]
            .as_str()
            .unwrap()
            .contains("请返回原工作区")
    );
    assert!(receipt.get("url").is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn every_startup_error_uses_a_stable_nonempty_category_and_safe_display() {
    use StartupError as E;
    for error in [
        E::InvalidArguments,
        E::InvalidWebDirectory,
        E::WebDirectoryOverlapsPrivateState,
        E::InvalidReadyFile,
        E::ReadyFileExists,
        E::ReadyFileWrite,
        E::RandomUnavailable,
        E::Listen,
        E::Serve,
        E::ShutdownSignal,
        E::NativeShutdown,
        E::Workspace(prismlab_host::WorkspaceError::BindingMismatch),
        E::Storage(prismlab_application::ApplicationError::Storage),
    ] {
        let failure = failure(error);
        assert!(!failure.code.is_empty() && !failure.message.is_empty());
        assert_eq!(failure.message, error.to_string());
    }
}

#[test]
fn no_implicit_receipt_or_directory_creation_and_no_existing_file_overwrite() {
    let fixture = Fixture::new();
    let mut config = fixture.config();
    config.ready_file = None;
    assert!(write(&config, StartupError::Listen).unwrap().is_none());
    assert_eq!(fs::read_dir(&config.private_state).unwrap().count(), 0);
    config = fixture.config();
    let path = write(&config, StartupError::Listen).unwrap().unwrap();
    let original = fs::read(&path).unwrap();
    assert_eq!(
        write(&config, StartupError::ReadyFileExists)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(path).unwrap(), original);
    config.ready_file = Some(config.private_state.join("missing/ready.json"));
    assert!(write(&config, StartupError::Listen).is_err());
    assert!(!config.private_state.join("missing").exists());
}

#[test]
fn invalid_or_outside_receipt_paths_cannot_write() {
    let fixture = Fixture::new();
    for ready in [
        PathBuf::from("relative.json"),
        fixture.0.join("workspace/ready.json"),
        fixture.0.join("private/../ready.json"),
        fixture.0.join("private"),
        fixture.0.join("private/ready:stream.json"),
    ] {
        let mut config = fixture.config();
        config.ready_file = Some(ready);
        assert!(write(&config, StartupError::Listen).is_err());
    }
    let mut config = fixture.config();
    config.private_state = fixture.0.join("missing-private");
    assert!(write(&config, StartupError::Listen).is_err());
    assert!(!config.private_state.exists());
    config = fixture.config();
    config.workspace = PathBuf::from("relative-workspace");
    assert!(write(&config, StartupError::Listen).is_err());
}

#[test]
fn oversized_diagnostics_do_not_create_a_partial_receipt() {
    let fixture = Fixture::new();
    let config = fixture.config();
    let message = Box::leak("x".repeat(MAX_RECEIPT_BYTES).into_boxed_str());
    assert_eq!(
        write(
            &config,
            StartupError::ProjectRegistration {
                code: "fixture",
                message
            }
        )
        .unwrap_err()
        .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read_dir(config.private_state).unwrap().count(), 0);
}

#[test]
fn an_existing_receipt_hardlink_is_not_followed_or_overwritten() {
    let fixture = Fixture::new();
    let config = fixture.config();
    let original = fixture.0.join("original.json");
    fs::write(&original, b"keep").unwrap();
    let destination = destination(&config, config.ready_file.as_ref().unwrap()).unwrap();
    fs::hard_link(&original, destination).unwrap();
    assert_eq!(
        write(&config, StartupError::Listen).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(original).unwrap(), b"keep");
}

#[cfg(unix)]
#[test]
fn linked_parent_and_ready_paths_are_rejected() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let mut config = fixture.config();
    let link = config.private_state.join("link");
    symlink(fixture.0.join("workspace"), &link).unwrap();
    config.ready_file = Some(link.join("ready.json"));
    assert!(write(&config, StartupError::Listen).is_err());
    config = fixture.config();
    symlink(
        fixture.0.join("workspace"),
        config.ready_file.as_ref().unwrap(),
    )
    .unwrap();
    assert!(write(&config, StartupError::Listen).is_err());
}
