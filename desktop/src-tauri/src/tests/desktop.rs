use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

#[path = "upgrade.rs"]
mod upgrade;

use crate::{
    ExternalLinkLimiter,
    config::Options,
    connection::{Connection, existing, same_path},
    find_assets_in, is_local_tauri_url,
    lifecycle::{RESTART_WINDOW, RestartBudget, remaining},
    local_app_url,
};

fn fixture() -> crate::lifecycle::Assets {
    let executable = std::env::current_exe().unwrap();
    let root = executable.parent().unwrap().parent().unwrap();
    crate::lifecycle::Assets {
        backend: root
            .join("examples")
            .join(format!("sidecar_fixture{}", std::env::consts::EXE_SUFFIX)),
        web: root.into(),
    }
}

#[test]
fn owned_service_renders_then_exits_via_two_phase_shutdown() {
    use crate::lifecycle::{Control, Event, supervise};
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let mut options = options();
    let _retain = options.smoke_root.take();
    let diagnostic = options.private_state.join("fixture-error.txt");
    let handle = thread::spawn(move || {
        supervise(options, Ok(fixture()), receive, |event| {
            eprintln!("fixture event: {event:?}");
            if let Ok(error) = fs::read_to_string(&diagnostic) {
                eprintln!("{error}");
            }
            if matches!(
                event,
                Event::Connected(_, crate::lifecycle::ConnectionMode::Owned)
            ) {
                send.send(Control::Loaded).unwrap();
            }
            events.send(event).unwrap();
        })
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(10)).unwrap(),
        Event::Connected(_, crate::lifecycle::ConnectionMode::Owned)
    ));
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(10)).unwrap(),
        Event::Exit(0)
    ));
    handle.join().unwrap();
}

#[test]
fn crashed_child_restarts_twice_and_then_stops_with_recovery_message() {
    use crate::lifecycle::{Control, Event, supervise};
    let mut options = options();
    options.smoke = false;
    options.project = "fixture-crash".into();
    let _retain = options.smoke_root.take();
    let diagnostic = options.private_state.join("fixture-error.txt");
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise(options, Ok(fixture()), receive, |event| {
            eprintln!("fixture event: {event:?}");
            if let Ok(error) = fs::read_to_string(&diagnostic) {
                eprintln!("{error}");
            }
            if matches!(&event, Event::Message("暂时无法打开工作台", _)) {
                send.send(Control::ShutdownAndExit).unwrap();
            }
            events.send(event).unwrap();
        })
    });
    let mut starts = 0;
    let mut recovery = 0;
    loop {
        match observed.recv_timeout(Duration::from_secs(15)).unwrap() {
            Event::Connected(_, crate::lifecycle::ConnectionMode::Owned) => starts += 1,
            Event::Message("正在恢复本地服务", _) => recovery += 1,
            Event::ServiceEnded { code, .. } => {
                assert_eq!(code, 1);
                break;
            }
            _ => {}
        }
    }
    assert_eq!((starts, recovery), (3, 2));
    handle.join().unwrap();
}

#[test]
fn explicit_web_exit_with_unconfirmed_result_is_never_restarted() {
    use crate::lifecycle::{Event, supervise};
    let mut options = options();
    options.smoke = false;
    options.project = "fixture-user-exit".into();
    let (_send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise(options, Ok(fixture()), receive, |event| {
            events.send(event).unwrap();
        })
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Connected(_, crate::lifecycle::ConnectionMode::Owned)
    ));
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::ServiceEnded { code: 1, .. }
    ));
    handle.join().unwrap();
}

#[test]
fn startup_failure_displays_a_recoverable_error_and_smoke_fails() {
    use crate::lifecycle::{Event, supervise};
    let (_send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    supervise(
        options(),
        Err("本地服务资源缺失".into()),
        receive,
        |event| {
            events.send(event).unwrap();
        },
    );
    assert!(matches!(observed.recv().unwrap(), Event::Message(_, _)));
    assert!(matches!(observed.recv().unwrap(), Event::Exit(1)));
}

#[test]
fn attached_service_exit_requires_its_own_completed_lifecycle_record() {
    let options = options();
    let record = options.private_state.join("web-lifecycle.jsonl");
    assert!(!crate::connection::normal_exit_recorded(
        &options,
        "service-test"
    ));
    for (event, service, expected) in [
        ("listener_closing", "service-test", false),
        ("listener_closed", "other", false),
        ("listener_closed", "service-test", true),
    ] {
        fs::write(
            &record,
            format!("{}\n", json!({"service_id":service,"event":event})),
        )
        .unwrap();
        assert_eq!(
            crate::connection::normal_exit_recorded(&options, "service-test"),
            expected
        );
    }
    fs::write(
        &record,
        format!(
            "{}\n{}\n",
            json!({"service_id":"service-test","event":"finish_accepted"}),
            json!({"service_id":"service-test","event":"listener_closed"})
        ),
    )
    .unwrap();
    assert!(crate::connection::explicit_exit_recorded(
        &options,
        "service-test"
    ));
    assert!(!crate::connection::explicit_exit_recorded(
        &options,
        "other-service"
    ));
}

#[test]
fn external_service_needs_a_decision_when_its_installation_cannot_be_verified() {
    use crate::lifecycle::{Control, Event, supervise};
    let mut options = options();
    options.smoke = false;
    let (port, requests, service) = server(snapshot(&options, "service-test", "running"));
    let path = ready(&options, launch_url(port));
    fs::write(
        options.private_state.join("web-service.json"),
        json!({
            "schema_version": 1, "service_id": "service-test", "project_id": options.project,
            "workspace": options.workspace, "ready_file": path,
        })
        .to_string(),
    )
    .unwrap();
    let mut assets = fixture();
    assets.web = options.private_state.join("packaged-web");
    fs::create_dir(&assets.web).unwrap();
    fs::write(
        assets.web.join("index.html"),
        "<html><main id=\"root\">current</main></html>",
    )
    .unwrap();
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise(options, Ok(assets), receive, |event| {
            events.send(event).unwrap();
            let _ = send.send(Control::ShutdownAndExit);
        })
    });
    let first = observed.recv_timeout(Duration::from_secs(8)).unwrap();
    handle.join().unwrap();
    service.join().unwrap();
    assert!(
        !matches!(first, Event::Connected(_, _)),
        "An external/legacy service must not be silently rendered: {first:?}"
    );
    assert!(matches!(observed.recv().unwrap(), Event::Exit(0)));
    assert!(
        requests
            .try_iter()
            .all(|request| request.starts_with("GET "))
    );
}

#[test]
fn closing_attached_desktop_never_posts_shutdown_to_external_service() {
    attached_close_remains_read_only();
}

fn attached_close_remains_read_only() {
    use crate::lifecycle::{Control, Event, supervise};
    let mut options = options();
    options.smoke = false;
    let index = "<html><main id=\"root\">current</main></html>";
    let mut assets = fixture();
    assets.web = options.private_state.join("packaged-web");
    fs::create_dir(&assets.web).unwrap();
    fs::write(assets.web.join("index.html"), index).unwrap();
    let status = snapshot(&options, "service-test", "running");
    let (port, requests, service) = server_sequence(vec![
        status.clone(),
        build_response("service-test", env!("CARGO_PKG_VERSION")),
        http_response(index, "text/html"),
        status,
    ]);
    let path = ready(&options, launch_url(port));
    fs::write(
        options.private_state.join("web-service.json"),
        json!({"schema_version":1,"service_id":"service-test",
        "project_id":options.project,"workspace":options.workspace,"ready_file":path})
        .to_string(),
    )
    .unwrap();
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise(options, Ok(assets), receive, |event| {
            if matches!(
                event,
                Event::Connected(_, crate::lifecycle::ConnectionMode::Existing)
            ) {
                send.send(Control::ShutdownAndExit).unwrap();
            }
            events.send(event).unwrap();
        })
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Connected(_, crate::lifecycle::ConnectionMode::Existing)
    ));
    let next = observed.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(next, Event::Exit(0)));
    handle.join().unwrap();
    service.join().unwrap();
    let requests: Vec<_> = requests.try_iter().collect();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|request| request.starts_with("GET ")));
    assert!(requests[0].starts_with("GET /api/v1/service "));
}

#[test]
fn clean_quit_stops_owned_service_without_close_prompt_or_status_navigation() {
    use crate::lifecycle::{Control, Event, supervise};
    for project in ["fixture-clean-quit", "fixture-attention"] {
        let mut options = options();
        options.smoke = false;
        options.project = project.into();
        let _retain = options.smoke_root.take();
        let report = options.private_state.join("desktop-last-exit.json");
        let (send, receive) = mpsc::channel();
        let (events, observed) = mpsc::channel();
        let handle = thread::spawn(move || {
            supervise(options, Ok(fixture()), receive, |event| {
                if matches!(event, Event::Connected(_, _)) {
                    send.send(Control::ShutdownAndExit).unwrap();
                    send.send(Control::ShutdownAndExit).unwrap();
                }
                events.send(event).unwrap();
            });
        });
        assert!(matches!(
            observed.recv_timeout(Duration::from_secs(5)).unwrap(),
            Event::Connected(_, _)
        ));
        assert!(matches!(
            observed.recv_timeout(Duration::from_secs(18)).unwrap(),
            Event::Exit(0)
        ));
        handle.join().unwrap();
        assert!(
            observed.try_recv().is_err(),
            "quit must not navigate to a shutdown/status page"
        );
        assert_eq!(report.exists(), project == "fixture-attention");
    }
}

#[test]
fn failed_navigation_keeps_error_visible_until_explicit_clean_quit() {
    use crate::lifecycle::{Control, Event, supervise};
    let mut options = options();
    options.smoke = false;
    options.project = "fixture-navigation-quit".into();
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise(options, Ok(fixture()), receive, |event| {
            if matches!(event, Event::Connected(_, _)) {
                send.send(Control::NavigationFailed).unwrap();
            }
            if matches!(event, Event::Message(_, _)) {
                send.send(Control::ShutdownAndExit).unwrap();
            }
            events.send(event).unwrap();
        });
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Connected(_, _)
    ));
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Message("暂时无法打开工作台", _)
    ));
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(18)).unwrap(),
        Event::Exit(0)
    ));
    handle.join().unwrap();
    assert!(observed.try_recv().is_err());
}

#[test]
fn native_x_intent_prevents_restart_without_sending_a_shutdown_control() {
    use crate::lifecycle::{Event, supervise_with_intent};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mut options = options();
    options.smoke = false;
    options.project = "fixture-crash".into();
    let (_send, receive) = mpsc::channel();
    let intent = Arc::new(AtomicBool::new(false));
    let signal = intent.clone();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise_with_intent(options, Ok(fixture()), receive, intent, |event| {
            if matches!(event, Event::Connected(_, _)) {
                signal.store(true, Ordering::SeqCst);
            }
            events.send(event).unwrap();
        })
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Connected(_, _)
    ));
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::ServiceEnded { code: 1, .. }
    ));
    handle.join().unwrap();
    assert!(observed.try_recv().is_err());
}

#[test]
fn x_during_recovery_notice_preserves_actual_end_without_bootstrap_exit_or_restart() {
    use crate::lifecycle::{Event, supervise_with_intent};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mut options = options();
    options.smoke = false;
    options.project = "fixture-crash".into();
    let (_send, receive) = mpsc::channel();
    let intent = Arc::new(AtomicBool::new(false));
    let signal = intent.clone();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise_with_intent(options, Ok(fixture()), receive, intent, |event| {
            if matches!(event, Event::Message("正在恢复本地服务", _)) {
                signal.store(true, Ordering::SeqCst);
            }
            events.send(event).unwrap();
        })
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Connected(_, _)
    ));
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Message("正在恢复本地服务", _)
    ));
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::ServiceEnded { code: 1, .. }
    ));
    handle.join().unwrap();
    assert!(observed.try_recv().is_err());
}

#[test]
fn external_exiting_phase_does_not_claim_service_end_or_window_permission() {
    use crate::lifecycle::{Control, Event, supervise};
    let mut options = options();
    options.smoke = false;
    let index = "<html>fixture</html>";
    let mut assets = fixture();
    assets.web = options.private_state.join("web");
    fs::create_dir(&assets.web).unwrap();
    fs::write(assets.web.join("index.html"), index).unwrap();
    let status = snapshot(&options, "service-test", "running");
    let (port, requests, service) = server_sequence(vec![
        status.clone(),
        build_response("service-test", env!("CARGO_PKG_VERSION")),
        http_response(index, "text/html"),
        status,
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        snapshot(&options, "service-test", "exiting"),
    ]);
    let path = ready(&options, launch_url(port));
    fs::write(options.private_state.join("web-service.json"), json!({"schema_version":1,"service_id":"service-test","project_id":options.project,"workspace":options.workspace,"ready_file":path}).to_string()).unwrap();
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise(options, Ok(assets), receive, |event| {
            events.send(event).unwrap();
        })
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Connected(_, _)
    ));
    let mut seen = Vec::new();
    for _ in 0..6 {
        seen.push(requests.recv_timeout(Duration::from_secs(5)).unwrap());
    }
    assert!(seen[4].starts_with("GET /api/v1/service/build "));
    assert!(seen[5].starts_with("GET /api/v1/service "));
    service.join().unwrap();
    assert!(observed.recv_timeout(Duration::from_millis(100)).is_err());
    send.send(Control::ShutdownAndExit).unwrap();
    handle.join().unwrap();
    assert!(matches!(observed.try_recv(), Ok(Event::Exit(0))));
    assert!(observed.try_recv().is_err());
}

#[test]
fn attached_mode_heartbeat_polls_lock_free_build_endpoint() {
    use crate::lifecycle::{Control, Event, supervise};
    let mut options = options();
    options.smoke = false;
    let index = "<html>fixture</html>";
    let mut assets = fixture();
    assets.web = options.private_state.join("web");
    fs::create_dir(&assets.web).unwrap();
    fs::write(assets.web.join("index.html"), index).unwrap();
    let status = snapshot(&options, "service-test", "running");
    let (port, requests, service) = server_sequence(vec![
        status.clone(),
        build_response("service-test", env!("CARGO_PKG_VERSION")),
        http_response(index, "text/html"),
        status,
        build_response("service-test", env!("CARGO_PKG_VERSION")),
    ]);
    let path = ready(&options, launch_url(port));
    fs::write(
        options.private_state.join("web-service.json"),
        json!({
            "schema_version": 1,
            "service_id": "service-test",
            "project_id": options.project,
            "workspace": options.workspace,
            "ready_file": path,
        })
        .to_string(),
    )
    .unwrap();
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let handle = thread::spawn(move || {
        supervise(options, Ok(assets), receive, |event| {
            events.send(event).unwrap();
        })
    });
    assert!(matches!(
        observed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::Connected(_, crate::lifecycle::ConnectionMode::Existing)
    ));
    let mut seen = Vec::new();
    for _ in 0..5 {
        seen.push(requests.recv_timeout(Duration::from_secs(5)).unwrap());
    }
    assert!(seen[4].starts_with("GET /api/v1/service/build "));
    service.join().unwrap();
    assert!(observed.recv_timeout(Duration::from_millis(100)).is_err());
    send.send(Control::ShutdownAndExit).unwrap();
    handle.join().unwrap();
    assert!(matches!(observed.try_recv(), Ok(Event::Exit(0))));
    assert!(observed.try_recv().is_err());
}

fn options() -> Options {
    Options::parse([OsString::from("--smoke")], PathBuf::from("unused")).unwrap()
}

fn ready(options: &Options, url: String) -> PathBuf {
    let path = options.private_state.join("ready.json");
    fs::write(&path, serde_json::to_vec(&json!({
        "url": url, "service_id": "service-test", "project_id": options.project, "workspace": options.workspace,
    })).unwrap()).unwrap();
    path
}

fn launch_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/#token={}", "a".repeat(64))
}

#[test]
fn smoke_owns_temporary_paths_and_rejects_real_paths() {
    let options = options();
    let root = options
        .smoke_root
        .as_ref()
        .unwrap()
        .path()
        .canonicalize()
        .unwrap();
    assert!(options.workspace.starts_with(&root));
    assert!(options.private_state.starts_with(&root));
    assert!(
        options
            .agent_config
            .starts_with(options.smoke_root.as_ref().unwrap().path())
    );
    assert!(existing(&options).unwrap().is_none());
    for args in [
        vec!["--smoke", "--workspace", "x"],
        vec!["--smoke", "--agent-config-root", "C:/qa/channels"],
        vec!["--smoke", "--smoke"],
        vec!["--bad"],
        vec!["--workspace"],
        vec!["--project", "../outside"],
    ] {
        assert!(Options::parse(args.into_iter().map(OsString::from), PathBuf::new()).is_err());
    }
}

#[test]
fn defaults_preserve_the_existing_web_launcher_project() {
    let root = tempfile::tempdir().unwrap();
    let parsed = Options::parse([], root.path().to_owned()).unwrap();
    assert_eq!(parsed.project, "first-lab");
    assert!(parsed.workspace.ends_with("PrismLab/workspaces/first-lab"));
    assert!(parsed.private_state.ends_with("PrismLab/state/first-lab"));
}

#[test]
fn an_explicit_channel_root_keeps_non_smoke_upgrade_tests_out_of_user_settings() {
    let root = tempfile::tempdir().unwrap();
    let channels = root.path().join("isolated-channels");
    let parsed = Options::parse(
        [
            "--project".into(),
            "upgrade-qa".into(),
            "--agent-config-root".into(),
            channels.clone().into_os_string(),
        ],
        root.path().to_owned(),
    )
    .unwrap();
    assert_eq!(parsed.agent_config, channels);
    assert!(!parsed.smoke);
    assert!(!root.path().join("PrismLab/agent-config").exists());
    assert!(
        !channels.exists(),
        "Argument parsing must not open or initialize the channel store"
    );
    assert!(
        Options::parse(
            ["--agent-config-root".into(), "relative".into()],
            root.path().to_owned()
        )
        .is_err()
    );
    assert!(
        Options::parse(
            [
                "--agent-config-root".into(),
                channels.into_os_string(),
                "--agent-config-root".into(),
                root.path().as_os_str().to_os_string()
            ],
            root.path().to_owned()
        )
        .is_err()
    );
}

#[test]
fn ready_record_requires_exact_identity_and_private_location() {
    let options = options();
    let path = ready(&options, launch_url(23456));
    let connection = Connection::read(&path, &options, Some("service-test"))
        .unwrap()
        .unwrap();
    assert_eq!(connection.origin(), "http://127.0.0.1:23456");
    assert_eq!(connection.launch_url().fragment().unwrap().len(), 70);
    assert!(!format!("{connection:?}").contains(&"a".repeat(64)));
    assert!(Connection::read(&path, &options, Some("other-service")).is_err());
    let nested = options.private_state.join("launch");
    fs::create_dir(&nested).unwrap();
    fs::copy(&path, nested.join("ready.json")).unwrap();
    assert!(
        Connection::read(&nested.join("ready.json"), &options, None)
            .unwrap()
            .is_some()
    );
    assert!(Connection::read(&options.workspace.join("ready.json"), &options, None).is_err());
    let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["project_id"] = json!("other-project");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(Connection::read(&path, &options, None).is_err());
}

#[test]
fn rejects_remote_redirect_credentials_query_and_malformed_token() {
    let options = options();
    for url in [
        launch_url(1).replace("127.0.0.1", "localhost"),
        launch_url(1).replace("127.0.0.1", "example.org"),
        launch_url(1).replace("http://", "https://"),
        launch_url(1).replace("127.0.0.1", "user@127.0.0.1"),
        launch_url(1).replace("/#", "/?x=1#"),
        launch_url(1).replace("/#", "/api#"),
        launch_url(0),
        launch_url(1).replace("token=", "bad="),
    ] {
        let path = ready(&options, url);
        assert!(Connection::read(&path, &options, None).is_err());
    }
}

#[test]
fn missing_partial_and_oversize_records_are_not_success() {
    let options = options();
    let path = options.private_state.join("ready.json");
    assert!(Connection::read(&path, &options, None).unwrap().is_none());
    for bytes in [b"{".to_vec(), vec![b' '; 65_537]] {
        fs::write(&path, bytes).unwrap();
        assert!(Connection::read(&path, &options, None).is_err());
    }
}

fn server(response: String) -> (u16, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    server_sequence(vec![response])
}

fn server_sequence(
    responses: Vec<String>,
) -> (u16, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (send, receive) = mpsc::channel();
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        for response in responses {
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("Fixture did not receive its expected request: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 2048];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|v| v == b"\r\n\r\n") || count == 0 {
                    break;
                }
            }
            send.send(String::from_utf8(request).unwrap()).unwrap();
            // A bounded client may deliberately close an oversized response early.
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, receive, handle)
}

fn http_response(body: &str, content_type: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn build_response(service: &str, version: &str) -> String {
    http_response(
        &json!({"service_id": service, "schema_version": 1, "backend_version": version})
            .to_string(),
        "application/json",
    )
}

fn snapshot(options: &Options, service: &str, phase: &str) -> String {
    let body =
        json!({"service_id":service,"project_id":options.project,"workspace":options.workspace,
        "version":"1","phase":phase,"projects":[],"shutdown":null})
        .to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn health_uses_bearer_auth_and_verifies_service_identity() {
    let options = options();
    for (service, phase, valid) in [
        ("service-test", "running", true),
        ("different", "running", false),
        ("service-test", "unknown", false),
    ] {
        let (port, requests, handle) = server(snapshot(&options, service, phase));
        let path = ready(&options, launch_url(port));
        let connection = Connection::read(&path, &options, None).unwrap().unwrap();
        assert_eq!(
            connection.status(&options, Duration::from_secs(2)).is_ok(),
            valid
        );
        let request = requests.recv().unwrap();
        assert!(request.starts_with("GET /api/v1/service "));
        assert!(
            request
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {}", "a".repeat(64)))
        );
        assert!(!request.lines().next().unwrap().contains("token"));
        handle.join().unwrap();
    }
}

#[test]
fn is_alive_uses_build_endpoint_and_falls_back_only_when_unsupported() {
    let options = options();

    // Matching /api/v1/service/build succeeds in one lock-free request.
    let (port, requests, handle) =
        server(build_response("service-test", env!("CARGO_PKG_VERSION")));
    let path = ready(&options, launch_url(port));
    let connection = Connection::read(&path, &options, None).unwrap().unwrap();
    assert!(
        connection
            .is_alive(&options, Duration::from_secs(2))
            .unwrap()
    );
    let req = requests.recv().unwrap();
    assert!(req.starts_with("GET /api/v1/service/build "));
    assert!(
        req.to_ascii_lowercase()
            .contains(&format!("authorization: bearer {}", "a".repeat(64)))
    );
    assert!(!req.lines().next().unwrap().contains("token"));
    handle.join().unwrap();

    // Mismatched service_id is rejected immediately without falling back.
    let (port, requests, handle) =
        server(build_response("other-service", env!("CARGO_PKG_VERSION")));
    let path = ready(&options, launch_url(port));
    let connection = Connection::read(&path, &options, None).unwrap().unwrap();
    assert!(
        connection
            .is_alive(&options, Duration::from_secs(2))
            .is_err()
    );
    assert!(
        requests
            .recv()
            .unwrap()
            .starts_with("GET /api/v1/service/build ")
    );
    handle.join().unwrap();

    // 500 or redirect returns Ok(false) without falling back to /api/v1/service.
    for response in [
        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_owned(),
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_owned(),
    ] {
        let (port, requests, handle) = server(response);
        let path = ready(&options, launch_url(port));
        let connection = Connection::read(&path, &options, None).unwrap().unwrap();
        assert!(
            !connection.is_alive(&options, Duration::from_secs(2)).unwrap()
        );
        assert!(requests.recv().unwrap().starts_with("GET /api/v1/service/build "));
        handle.join().unwrap();
    }

    // Legacy 404/405/501 falls back to GET /api/v1/service.
    for code in [
        "404 Not Found",
        "405 Method Not Allowed",
        "501 Not Implemented",
    ] {
        let (port, requests, handle) = server_sequence(vec![
            format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            snapshot(&options, "service-test", "running"),
        ]);
        let path = ready(&options, launch_url(port));
        let connection = Connection::read(&path, &options, None).unwrap().unwrap();
        assert!(
            connection
                .is_alive(&options, Duration::from_secs(2))
                .unwrap()
        );
        assert!(
            requests
                .recv()
                .unwrap()
                .starts_with("GET /api/v1/service/build ")
        );
        assert!(requests.recv().unwrap().starts_with("GET /api/v1/service "));
        handle.join().unwrap();
    }
}

#[test]
fn redirects_are_not_followed_with_authentication() {
    let options = options();
    let (port, requests, handle) = server("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into());
    let path = ready(&options, launch_url(port));
    let connection = Connection::read(&path, &options, None).unwrap().unwrap();
    assert!(!matches!(
        connection.status(&options, Duration::from_secs(2)),
        Ok(Some(_))
    ));
    requests.recv().unwrap();
    handle.join().unwrap();
}

#[test]
fn reuse_requires_the_anchor_named_ready_and_matching_live_endpoint() {
    let mut options = options();
    options.smoke = false;
    let (port, requests, handle) = server(snapshot(&options, "service-test", "running"));
    let path = ready(&options, launch_url(port));
    fs::write(
        options.private_state.join("web-ready-newest.json"),
        "malformed decoy",
    )
    .unwrap();
    let mut anchor = json!({"schema_version":1,"service_id":"service-test","project_id":options.project,"workspace":options.workspace,"ready_file":path});
    let anchor_path = options.private_state.join("web-service.json");
    fs::write(&anchor_path, anchor.to_string()).unwrap();
    assert!(existing(&options).unwrap().is_some());
    requests.recv().unwrap();
    handle.join().unwrap();
    anchor["project_id"] = json!("different");
    fs::write(&anchor_path, anchor.to_string()).unwrap();
    assert!(existing(&options).is_err());
}

#[test]
fn restart_budget_and_shutdown_deadline_are_bounded() {
    let mut budget = RestartBudget::default();
    assert!(budget.allow());
    assert!(budget.allow());
    assert!(!budget.allow());
    assert!(!budget.allow());
    assert!(
        remaining(
            Instant::now() - Duration::from_millis(1),
            Duration::from_secs(1)
        )
        .is_none()
    );
    assert_eq!(
        remaining(
            Instant::now() + Duration::from_secs(5),
            Duration::from_secs(1)
        ),
        Some(Duration::from_secs(1))
    );
}

#[test]
fn restart_budget_replenishes_after_sliding_window_for_isolated_crashes() {
    let mut budget = RestartBudget::default();
    let t0 = Instant::now();

    assert_eq!(RESTART_WINDOW, Duration::from_secs(300));
    assert!(budget.allow_at(t0));
    assert!(budget.allow_at(t0 + Duration::from_secs(60)));
    // 3rd rapid crash inside the 5-minute window is denied and does not extend the window.
    assert!(!budget.allow_at(t0 + Duration::from_secs(120)));
    assert!(!budget.allow_at(t0 + RESTART_WINDOW - Duration::from_millis(1)));

    // Once t0 expires at exactly t0 + 300s, one slot replenishes.
    assert!(budget.allow_at(t0 + RESTART_WINDOW));
    // Window now holds [60s, 300s], so an immediate next crash is still denied.
    assert!(!budget.allow_at(t0 + RESTART_WINDOW + Duration::from_secs(1)));
    // At t0 + 360s, the 60s crash expires and another restart is allowed.
    assert!(budget.allow_at(t0 + RESTART_WINDOW + Duration::from_secs(60)));

    // Long-lived sessions suffering isolated crashes hours apart continue auto-recovering.
    let mut long_session = RestartBudget::default();
    for hours in [0u64, 4, 8, 14, 24] {
        assert!(long_session.allow_at(t0 + Duration::from_secs(hours * 3600)));
    }
}

#[test]
fn paths_and_local_origin_guards_reject_tokens_active_api_and_escapes() {
    assert!(!same_path(
        &PathBuf::from("relative"),
        &PathBuf::from("relative")
    ));
    let url = local_app_url();
    assert!(is_local_tauri_url(&url));
    assert!(!is_local_tauri_url(
        &url::Url::parse("https://tauri.localhost.attacker.example/").unwrap()
    ));
    assert!(!is_local_tauri_url(
        &url::Url::parse("http://tauri.localhost:8080/index.html").unwrap()
    ));
    assert!(!is_local_tauri_url(
        &url::Url::parse("http://127.0.0.1:43210/").unwrap()
    ));

    let active_origin = Some("http://127.0.0.1:43210");
    for allowed in [
        "https://docs.example.org/",
        "https://example.org/#section-token",
        "https://example.org/#foo=bar&my_token=123",
    ] {
        assert!(
            crate::external_link(&url::Url::parse(allowed).unwrap(), active_origin),
            "should allow {allowed}"
        );
    }
    for blocked in [
        "file:///C:/private.txt",
        "javascript:alert(1)",
        "https://user:pass@example.org/",
        "http://tauri.localhost/index.html",
        "tauri://localhost/index.html",
        "http://127.0.0.1:43210/",
        "http://127.0.0.1:43210/api/v1/service",
        "http://127.0.0.1/#token=secret",
        "https://example.org/#foo=bar&token=secret",
        "https://example.org/#foo=bar&TOKEN=secret",
        "https://example.org/#/route?token=secret",
    ] {
        assert!(
            !crate::external_link(&url::Url::parse(blocked).unwrap(), active_origin),
            "should block {blocked}"
        );
    }
}

#[test]
fn external_link_rate_limiter_caps_bursts_and_replenishes_after_window() {
    let mut limiter = ExternalLinkLimiter::new(3, Duration::from_secs(5));
    let t0 = Instant::now();
    assert!(limiter.allow_at(t0));
    assert!(limiter.allow_at(t0 + Duration::from_secs(1)));
    assert!(limiter.allow_at(t0 + Duration::from_secs(2)));
    assert!(!limiter.allow_at(t0 + Duration::from_secs(3)));
    assert!(!limiter.allow_at(t0 + Duration::from_millis(4_999)));
    assert!(limiter.allow_at(t0 + Duration::from_secs(5)));
    assert!(!limiter.allow_at(t0 + Duration::from_millis(5_500)));
    assert!(limiter.allow_at(t0 + Duration::from_secs(6)));
}

#[test]
fn find_assets_requires_regular_files_and_rejects_missing_assets() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let resources = root.path().join("resources");
    let web = resources.join("web");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&web).unwrap();

    assert!(find_assets_in(&bin, &resources).is_err());

    let suffix = std::env::consts::EXE_SUFFIX;
    fs::write(bin.join(format!("prismlab-web{suffix}")), b"web").unwrap();
    fs::write(bin.join(format!("prismlab-bridge{suffix}")), b"bridge").unwrap();
    fs::write(web.join("index.html"), b"<html></html>").unwrap();

    let assets = find_assets_in(&bin, &resources).unwrap();
    assert_eq!(assets.backend, bin.join(format!("prismlab-web{suffix}")));
    assert_eq!(assets.web, web);
}

#[test]
fn close_behavior_persists_three_states_and_rejects_stale_web_updates() {
    use crate::close_behavior::{CloseBehavior, CloseBehaviorStore, FILE_NAME};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(FILE_NAME);
    let store = CloseBehaviorStore::new(path.clone());
    assert_eq!(store.snapshot().behavior, CloseBehavior::Ask);
    let stale = store.snapshot().revision;
    for behavior in [CloseBehavior::Tray, CloseBehavior::Quit, CloseBehavior::Ask] {
        store.set(behavior).unwrap();
        assert_eq!(
            CloseBehaviorStore::new(path.clone()).snapshot().behavior,
            behavior
        );
        let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value, json!({"behavior": behavior}));
        assert!(!root.path().join(format!("{FILE_NAME}.tmp")).exists());
    }
    assert!(!store.sync_from_web(stale, CloseBehavior::Tray).unwrap());
    assert_eq!(store.snapshot().behavior, CloseBehavior::Ask);
}

#[test]
fn close_behavior_migrates_legacy_true_and_preserves_explicit_choices() {
    use crate::close_behavior::{CloseBehavior, CloseBehaviorStore, FILE_NAME};
    for (raw, expected) in [
        (r#"{"closeToTray":true}"#, CloseBehavior::Tray),
        (r#"{"closeToTray":false}"#, CloseBehavior::Ask),
        (
            r#"{"behavior":"quit","closeToTray":true}"#,
            CloseBehavior::Quit,
        ),
        (
            r#"{"behavior":"ask","closeToTray":true}"#,
            CloseBehavior::Ask,
        ),
        (r#"{"behavior":"unknown"}"#, CloseBehavior::Ask),
        ("broken", CloseBehavior::Ask),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(FILE_NAME);
        fs::write(&path, raw).unwrap();
        let store = CloseBehaviorStore::new(path.clone());
        assert_eq!(store.snapshot().behavior, expected);
        if raw == r#"{"closeToTray":true}"# {
            assert_eq!(
                serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
                json!({"behavior": "tray"})
            );
        }
    }
}

#[test]
fn failed_preference_write_keeps_the_previous_in_memory_choice() {
    use crate::close_behavior::{CloseBehavior, CloseBehaviorStore};
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("not-a-directory");
    fs::write(&parent, "file").unwrap();
    let store = CloseBehaviorStore::new(parent.join("close.json"));
    assert!(store.set(CloseBehavior::Quit).is_err());
    assert_eq!(store.snapshot().behavior, CloseBehavior::Ask);
    assert!(!store.snapshot().persisted);
}

#[test]
fn desktop_shell_modules_do_not_inject_eval_or_polling_scripts() {
    for (name, source) in [
        ("main.rs", include_str!("../main.rs")),
        ("ipc.rs", include_str!("../ipc.rs")),
        ("appearance.rs", include_str!("../appearance.rs")),
        ("initial_window.rs", include_str!("../initial_window.rs")),
        ("window_close.rs", include_str!("../window_close.rs")),
        ("close_behavior.rs", include_str!("../close_behavior.rs")),
        ("drag_drop.rs", include_str!("../drag_drop.rs")),
        ("notifications.rs", include_str!("../notifications.rs")),
        ("titlebar.rs", include_str!("../titlebar.rs")),
        ("tray.rs", include_str!("../tray.rs")),
        ("snap_layouts.rs", include_str!("../snap_layouts.rs")),
    ] {
        assert!(
            !source.contains(".eval("),
            "{name} must not call window.eval()"
        );
        assert!(
            !source.contains("eval_with_callback("),
            "{name} must not call eval_with_callback()"
        );
    }
}

#[test]
fn saved_appearance_selects_the_initial_canvas_and_zoom() {
    use crate::appearance::SavedAppearance;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(crate::appearance::FILE_NAME);
    for (preference, resolved, expected_theme, canvas, zoom) in [
        (
            "dark",
            "dark",
            Some(tauri::Theme::Dark),
            crate::CANVAS_DARK,
            1.25,
        ),
        (
            "light",
            "light",
            Some(tauri::Theme::Light),
            crate::CANVAS_LIGHT,
            0.9,
        ),
        ("system", "dark", None, crate::CANVAS_DARK, 1.0),
    ] {
        fs::write(
            &path,
            json!({"appearance": {"preference": preference, "resolved": resolved}, "zoom": zoom})
                .to_string(),
        )
        .unwrap();
        let saved = SavedAppearance::load(&path);
        assert_eq!(saved.theme(), expected_theme);
        assert_eq!(saved.canvas(), canvas);
        assert_eq!(saved.zoom(), zoom);
    }
    assert_eq!(crate::initial_window::READY_TIMEOUT.as_millis(), 1800);
}
