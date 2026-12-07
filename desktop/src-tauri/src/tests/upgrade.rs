use super::*;
use crate::{
    connection::InstallationMatch,
    lifecycle::{Assets, ConnectionMode, Control, Event},
    upgrade::{self, Resolution},
};

const INDEX: &str = "<!doctype html><html><main id=\"root\">current</main></html>";

fn packaged(options: &Options) -> Assets {
    let mut assets = fixture();
    assets.web = options.private_state.join("upgrade-web");
    fs::create_dir(&assets.web).unwrap();
    fs::write(assets.web.join("index.html"), INDEX).unwrap();
    assets
}

fn anchor(options: &Options, port: u16, service: &str) {
    let path = options.private_state.join("ready.json");
    fs::write(&path, json!({"url":launch_url(port),"service_id":service,"project_id":options.project,"workspace":options.workspace}).to_string()).unwrap();
    fs::write(options.private_state.join("web-service.json"), json!({
        "schema_version":1,"service_id":service,"project_id":options.project,"workspace":options.workspace,"ready_file":path,
    }).to_string()).unwrap();
}

fn inspect(responses: Vec<String>) -> (crate::Result<InstallationMatch>, Vec<String>) {
    let options = options();
    let assets = packaged(&options);
    let (port, requests, server) = server_sequence(responses);
    let path = ready(&options, launch_url(port));
    let connection = Connection::read(&path, &options, Some("service-test"))
        .unwrap()
        .unwrap();
    let result =
        connection.installation_match(&assets.web.join("index.html"), Duration::from_secs(2));
    server.join().unwrap();
    (result, requests.try_iter().collect())
}

#[test]
fn only_matching_backend_version_and_entry_bytes_are_current() {
    let (result, requests) = inspect(vec![
        build_response("service-test", env!("CARGO_PKG_VERSION")),
        http_response(INDEX, "text/html; charset=utf-8"),
    ]);
    assert_eq!(result.unwrap(), InstallationMatch::Current);
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with("GET /api/v1/service/build "));
    assert!(requests[1].starts_with("GET / "));
    assert!(requests.iter().all(|request| {
        request
            .to_lowercase()
            .contains(&format!("authorization: bearer {}", "a".repeat(64)))
    }));
    assert!(
        requests
            .iter()
            .all(|request| !request.lines().next().unwrap().contains("token"))
    );
    let (result, _) = inspect(vec![
        build_response("service-test", env!("CARGO_PKG_VERSION")),
        http_response("<html>different entry</html>", "text/html"),
    ]);
    assert_eq!(result.unwrap(), InstallationMatch::Different);
    // A same-looking UI is insufficient when the running backend's immutable version differs.
    let (result, requests) = inspect(vec![build_response("service-test", "0.0.0")]);
    assert_eq!(result.unwrap(), InstallationMatch::Different);
    assert_eq!(requests.len(), 1);
}

#[test]
fn legacy_malformed_oversized_and_unknown_schema_builds_are_unverified_not_current() {
    for response in [
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        http_response("{broken", "application/json"),
        http_response("{}", "application/json"),
        http_response(&json!({"service_id":"service-test","schema_version":2,"backend_version":env!("CARGO_PKG_VERSION")}).to_string(), "application/json"),
        http_response(&"x".repeat(65_537), "application/json"),
    ] {
        let (result, requests) = inspect(vec![response]);
        assert_eq!(result.unwrap(), InstallationMatch::Unverified);
        assert_eq!(requests.len(), 1);
    }
    assert!(
        inspect(vec![build_response(
            "another-service",
            env!("CARGO_PKG_VERSION")
        )])
        .0
        .is_err()
    );
}

#[test]
fn missing_wrong_type_and_oversized_page_results_are_not_verified() {
    for response in [
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        http_response(INDEX, "application/json"),
        http_response("", "text/html"),
        http_response(&"x".repeat(65_537), "text/html"),
    ] {
        assert_eq!(
            inspect(vec![
                build_response("service-test", env!("CARGO_PKG_VERSION")),
                response
            ])
            .0
            .unwrap(),
            InstallationMatch::Unverified
        );
    }
}

#[test]
fn installation_check_never_follows_redirects_to_another_endpoint() {
    for redirect_page in [false, true] {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let redirect = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{}/sink\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            target.local_addr().unwrap().port()
        );
        let mut responses = Vec::new();
        if redirect_page {
            responses.push(build_response("service-test", env!("CARGO_PKG_VERSION")));
        }
        responses.push(redirect);
        assert_eq!(inspect(responses).0.unwrap(), InstallationMatch::Unverified);
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn unreadable_or_oversized_packaged_entry_cannot_be_verified() {
    let options = options();
    let assets = packaged(&options);
    let unused = TcpListener::bind("127.0.0.1:0").unwrap();
    unused.set_nonblocking(true).unwrap();
    let path = ready(&options, launch_url(unused.local_addr().unwrap().port()));
    let connection = Connection::read(&path, &options, Some("service-test"))
        .unwrap()
        .unwrap();
    let index = assets.web.join("index.html");
    for content in ["".to_owned(), "x".repeat(65_537)] {
        fs::write(&index, content).unwrap();
        assert_eq!(
            connection
                .installation_match(&index, Duration::from_millis(50))
                .unwrap(),
            InstallationMatch::Unverified
        );
    }
    assert_eq!(
        connection
            .installation_match(&assets.web.join("missing.html"), Duration::from_millis(50))
            .unwrap(),
        InstallationMatch::Unverified
    );
    assert_eq!(
        unused.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn explicit_continue_is_scoped_to_the_same_service_and_keeps_a_warning() {
    let mut options = options();
    options.smoke = false;
    let assets = packaged(&options);
    let status = snapshot(&options, "service-test", "needs_attention");
    let (port, requests, server) = server_sequence(vec![
        status.clone(),
        build_response("service-test", "0.0.0"),
        status,
    ]);
    anchor(&options, port, "service-test");
    let (send, receive) = mpsc::channel();
    let (events, observed) = mpsc::channel();
    let result = upgrade::resolve(&options, &assets, &receive, &|event| {
        if let Event::InstallationCheck {
            ref prompt_id,
            matched,
        } = event
        {
            assert_eq!(matched, InstallationMatch::Different);
            send.send(Control::InstallationChoice {
                prompt_id: prompt_id.clone(),
                use_existing: true,
            })
            .unwrap();
        }
        events.send(event).unwrap();
    })
    .unwrap();
    assert!(matches!(
        result,
        Resolution::Attach(_, ConnectionMode::ExistingUnverified)
    ));
    assert!(matches!(
        observed.recv().unwrap(),
        Event::InstallationCheck { .. }
    ));
    server.join().unwrap();
    let requests: Vec<_> = requests.try_iter().collect();
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|request| request.starts_with("GET ")));
    assert!(
        ConnectionMode::ExistingUnverified
            .window_title()
            .contains("版本未匹配")
    );
    assert!(
        ConnectionMode::Existing
            .window_title()
            .contains(env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn consent_is_not_transferred_to_a_replacement_service_at_the_same_port() {
    let mut options = options();
    options.smoke = false;
    let assets = packaged(&options);
    let old = snapshot(&options, "service-test", "running");
    let new = snapshot(&options, "service-new", "running");
    let (port, requests, server) = server_sequence(vec![
        old,
        build_response("service-test", "0.0.0"),
        new.clone(),
        new,
        build_response("service-new", "0.0.0"),
    ]);
    anchor(&options, port, "service-test");
    let (send, receive) = mpsc::channel();
    let prompts = std::sync::Mutex::new(Vec::<String>::new());
    let result = upgrade::resolve(&options, &assets, &receive, &|event| {
        let Event::InstallationCheck { prompt_id, .. } = event else {
            panic!("Unexpected navigation: {event:?}");
        };
        let mut seen = prompts.lock().unwrap();
        if seen.is_empty() {
            anchor(&options, port, "service-new");
            send.send(Control::InstallationChoice {
                prompt_id: prompt_id.clone(),
                use_existing: true,
            })
            .unwrap();
        } else {
            assert_ne!(prompt_id, seen[0]);
            send.send(Control::InstallationChoice {
                prompt_id: seen[0].clone(),
                use_existing: true,
            })
            .unwrap();
            send.send(Control::ShutdownAndExit).unwrap();
        }
        seen.push(prompt_id);
    })
    .unwrap();
    assert!(matches!(result, Resolution::Closed));
    assert_eq!(prompts.lock().unwrap().len(), 2);
    server.join().unwrap();
    assert_eq!(requests.try_iter().count(), 5);
}

#[test]
fn recheck_after_external_listener_exits_returns_to_the_normal_bundled_start_path() {
    let mut options = options();
    options.smoke = false;
    let assets = packaged(&options);
    let (port, requests, server) = server(snapshot(&options, "service-test", "running"));
    anchor(&options, port, "service-test");
    let (send, receive) = mpsc::channel();
    let result = upgrade::resolve(&options, &assets, &receive, &|event| {
        let Event::InstallationCheck { prompt_id, .. } = event else {
            panic!("Unexpected navigation: {event:?}");
        };
        send.send(Control::InstallationChoice {
            prompt_id,
            use_existing: false,
        })
        .unwrap();
    })
    .unwrap();
    assert!(matches!(result, Resolution::StartBundled));
    server.join().unwrap();
    assert_eq!(requests.try_iter().count(), 1);
}

#[test]
fn a_queued_close_wins_over_bundled_start_or_any_existing_service_probe() {
    let mut options = options();
    options.smoke = false;
    let assets = packaged(&options);
    let unused = TcpListener::bind("127.0.0.1:0").unwrap();
    unused.set_nonblocking(true).unwrap();
    anchor(
        &options,
        unused.local_addr().unwrap().port(),
        "service-test",
    );
    let (send, receive) = mpsc::channel();
    send.send(Control::ShutdownAndExit).unwrap();
    assert!(matches!(
        upgrade::resolve(&options, &assets, &receive, &|event| panic!(
            "Close must not navigate: {event:?}"
        ))
        .unwrap(),
        Resolution::Closed
    ));
    assert_eq!(
        unused.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn native_choice_requires_the_local_tauri_origin_and_one_current_nonce() {
    let nonce = "a".repeat(32);
    let url = crate::local_app_url();
    assert!(crate::ipc::choice_allowed(&url, &nonce, Some(&nonce)));
    assert!(!crate::ipc::choice_allowed(&url, &nonce, None));
    assert!(!crate::ipc::choice_allowed(
        &url,
        &"b".repeat(32),
        Some(&nonce)
    ));
    for changed in [
        url::Url::parse(&format!("http://127.0.0.1:8080/index.html?choice={nonce}")).unwrap(),
        url::Url::parse(&format!(
            "https://tauri.localhost.attacker.example/index.html?choice={nonce}"
        ))
        .unwrap(),
        url::Url::parse("http://tauri.localhost:9999/index.html").unwrap(),
    ] {
        assert!(!crate::ipc::choice_allowed(&changed, &nonce, Some(&nonce)));
    }
}

#[test]
fn desktop_cors_capability_probe_distinguishes_modern_and_legacy_backends() {
    let options = options();
    let modern = http_response(
        &json!({
            "service_id": "service-test",
            "schema_version": 1,
            "backend_version": "0.2.9",
            "capabilities": { "desktop_cors": true }
        })
        .to_string(),
        "application/json",
    );
    let legacy = build_response("service-test", "0.2.8");
    let mismatched = http_response(
        &json!({
            "service_id": "other-service",
            "schema_version": 1,
            "backend_version": "0.2.9",
            "capabilities": { "desktop_cors": true }
        })
        .to_string(),
        "application/json",
    );
    let missing =
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned();

    for (response, expected) in [
        (modern, true),
        (legacy, false),
        (mismatched, false),
        (missing, false),
    ] {
        let (port, _requests, server) = server(response);
        let path = ready(&options, launch_url(port));
        let connection = Connection::read(&path, &options, Some("service-test"))
            .unwrap()
            .unwrap();
        assert_eq!(
            connection.supports_desktop_cors(Duration::from_secs(2)),
            expected
        );
        server.join().unwrap();
    }
}
