use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

use prismlab_domain::ProjectId;
use prismlab_host::WorkspaceLease;

static NEXT: AtomicU64 = AtomicU64::new(1);
/// Generous for a loaded machine; the service's own connection drain is 5 s.
const PHASE_BOUND: Duration = Duration::from_secs(30);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-web-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for child in ["workspace", "private", "web"] {
            fs::create_dir(root.join(child)).unwrap();
        }
        fs::write(
            root.join("web/index.html"),
            "<!doctype html><title>fixture</title>",
        )
        .unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        // Only this fixture-created child is terminated if an assertion fails.
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn service_status(authority: &str, token: &str) -> serde_json::Value {
    use std::io::{Read, Write};
    let mut socket = std::net::TcpStream::connect(authority).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    socket.write_all(format!("GET /api/v1/service HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut response = Vec::new();
    socket.read_to_end(&mut response).unwrap();
    let response = String::from_utf8(response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    serde_json::from_str(body).unwrap()
}

#[test]
fn parent_input_closure_gracefully_stops_service_and_cleans_private_bootstrap() {
    parent_exit_case(false);
}

#[test]
fn partial_http_body_cannot_hold_workspace_after_parent_input_closes() {
    parent_exit_case(true);
}

fn parent_exit_case(partial_body: bool) {
    let fixture = Fixture::new();
    let ready = fixture.0.join("private/ready.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_prismlab-web"));
    command
        .arg("--workspace")
        .arg(fixture.0.join("workspace"))
        .arg("--private-state")
        .arg(fixture.0.join("private"))
        .args(["--project", "cli-test", "--port", "0", "--parent-stdin"])
        .arg("--web-dir")
        .arg(fixture.0.join("web"))
        .arg("--ready-file")
        .arg(&ready)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = ChildGuard(command.spawn().unwrap());
    // Start-up and exit have separate bounds, so a slow start cannot consume
    // the budget of the exit that this test is about.
    let deadline = Instant::now() + PHASE_BOUND;
    let bootstrap = loop {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "service exited before ready"
        );
        if let Ok(bytes) = fs::read(&ready)
            && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
        {
            break value;
        }
        assert!(
            Instant::now() < deadline,
            "service did not publish ready state"
        );
        thread::sleep(Duration::from_millis(20));
    };
    let url = bootstrap["url"].as_str().unwrap();
    let token = url.split("#token=").nth(1).unwrap();
    assert_eq!(token.len(), 64);
    let authority = url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    // A response proves the accept loop runs; the ready file is published
    // before it starts, while connections can still wait in the backlog.
    let binding = &service_status(authority, token)["descendant_binding"];
    // The real binary binds before it can start any Agent process.
    #[cfg(windows)]
    assert_eq!(binding, &serde_json::json!({"status":"bound","code":null}));
    #[cfg(not(windows))]
    assert_eq!(
        binding,
        &serde_json::json!({"status":"unavailable","code":"descendant_binding_unsupported"})
    );
    let _partial_socket = partial_body.then(|| {
        use std::io::{Read, Write};
        let mut socket = std::net::TcpStream::connect(authority).unwrap();
        socket.set_read_timeout(Some(PHASE_BOUND)).unwrap();
        socket.write_all(format!("POST /api/v1/tasks HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: 1024\r\nExpect: 100-continue\r\n\r\n").as_bytes()).unwrap();
        // The server sends 100 Continue only once the service reads the body:
        // the request has passed authentication and is waiting inside the
        // service, not in a socket buffer.
        let expected = b"HTTP/1.1 100 Continue\r\n\r\n";
        let mut interim = vec![0; expected.len()];
        socket.read_exact(&mut interim).unwrap();
        assert_eq!(interim, expected);
        socket.write_all(b"{").unwrap();
        // Service preview takes the admission fence exclusively, as shutdown
        // does; neither may wait for a body that never arrives.
        assert_eq!(service_status(authority, token)["phase"], "running");
        socket
    });
    assert!(
        WorkspaceLease::acquire(
            &fixture.0.join("workspace"),
            &fixture.0.join("private"),
            ProjectId::new("cli-test").unwrap()
        )
        .is_err()
    );
    drop(child.0.stdin.take());
    // The partial body is never completed; the service must bound its own exit.
    let deadline = Instant::now() + PHASE_BOUND;
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "service did not exit after parent input closed"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success());
    assert!(!ready.exists());
    use std::io::Read;
    let mut output = String::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    assert!(
        !output.contains(token),
        "ready-file mode must not log the secret"
    );
    let _lease = WorkspaceLease::acquire(
        &fixture.0.join("workspace"),
        &fixture.0.join("private"),
        ProjectId::new("cli-test").unwrap(),
    )
    .unwrap();
}

#[test]
fn invalid_cli_arguments_exit_without_starting_server() {
    let output = Command::new(env!("CARGO_BIN_EXE_prismlab-web"))
        .arg("--launch-model")
        .arg("secret-sentinel")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("--workspace"));
    assert!(!error.contains("secret-sentinel"));
}

#[test]
fn duplicate_project_id_startup_stderr_preserves_the_workspace_conflict() {
    use prismlab_collaboration::{ProjectRegistration, ProjectRegistry};
    let fixture = Fixture::new();
    let copy = fixture.0.join("copy-workspace");
    let private = fixture.0.join("copy-private");
    let registry_root = fixture.0.join("project-registry");
    for path in [&copy, &private, &registry_root] {
        fs::create_dir(path).unwrap();
    }
    let registration = ProjectRegistration {
        project_id: "cli-test".into(),
        name: "Original".into(),
        workspace: fs::canonicalize(fixture.0.join("workspace")).unwrap(),
        private_state: fs::canonicalize(fixture.0.join("private")).unwrap(),
    };
    let mut registry = ProjectRegistry::open(&registry_root).unwrap();
    registry.register_existing(&registration).unwrap();
    drop(registry);
    let ready = private.join("ready.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_prismlab-web"));
    command
        .arg("--workspace")
        .arg(&copy)
        .arg("--private-state")
        .arg(&private)
        .args(["--project", "cli-test", "--port", "0", "--parent-stdin"])
        .arg("--web-dir")
        .arg(fixture.0.join("web"))
        .arg("--ready-file")
        .arg(&ready)
        .env("HOME", &fixture.0)
        .env("USERPROFILE", &fixture.0)
        .env("LOCALAPPDATA", &fixture.0)
        .env("APPDATA", &fixture.0)
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = ChildGuard(command.spawn().unwrap());
    let deadline = Instant::now() + PHASE_BOUND;
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "conflicting startup did not exit"
        );
        thread::sleep(Duration::from_millis(20));
    };
    use std::io::Read;
    let mut stderr = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(!status.success());
    assert_eq!(
        ProjectRegistry::open(&registry_root)
            .unwrap()
            .project("cli-test")
            .unwrap(),
        registration
    );
    assert!(!ready.exists());
    assert!(
        stderr.contains("此 Project 已登记在另一个工作区"),
        "{stderr}"
    );
    assert!(!stderr.contains("database operation failed"));
    let receipt_path = ready.with_file_name("ready.json.startup-error.json");
    let receipt_bytes = fs::read(receipt_path).unwrap();
    assert!(receipt_bytes.len() <= 16 * 1024);
    let receipt: serde_json::Value = serde_json::from_slice(&receipt_bytes).unwrap();
    assert_eq!(receipt["schema_version"], 1);
    assert_eq!(receipt["ready_file"], ready.to_str().unwrap());
    assert_eq!(receipt["workspace"], copy.to_str().unwrap());
    assert_eq!(receipt["project_id"], "cli-test");
    assert_eq!(receipt["error"]["code"], "project_workspace_conflict");
    assert!(
        receipt["error"]["message"]
            .as_str()
            .unwrap()
            .contains("请返回原工作区")
    );
    assert!(receipt.get("url").is_none());
}
