use super::*;
use crate::directory_picker::{PickerBackend, PickerFailure};
use std::sync::mpsc;

struct PendingPicker {
    calls: AtomicU64,
    release: Mutex<mpsc::Receiver<()>>,
}

impl PickerBackend for PendingPicker {
    fn supported(&self) -> bool {
        true
    }

    fn pick(&self) -> Result<Option<PathBuf>, PickerFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.release.lock().unwrap().recv().unwrap();
        Ok(None)
    }
}

fn picker() -> (Arc<PendingPicker>, mpsc::Sender<()>) {
    let (send, receive) = mpsc::channel();
    (
        Arc::new(PendingPicker {
            calls: AtomicU64::new(0),
            release: Mutex::new(receive),
        }),
        send,
    )
}

#[tokio::test]
async fn directory_picker_http_is_authenticated_host_and_origin_protected() {
    let fixture = Fixture::new();
    let (picker, _release) = picker();
    let server = LocalServer::bind_with_directory_picker(fixture.config(), picker.clone())
        .await
        .unwrap();
    for (host, origin, token, expected) in [
        (
            server.address.to_string(),
            None,
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "localhost:1".into(),
            None,
            Some(server.token.as_str()),
            StatusCode::FORBIDDEN,
        ),
        (
            server.address.to_string(),
            Some("https://example.org"),
            Some(server.token.as_str()),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/api/v1/directory-picker")
            .header("host", host)
            .header("content-type", "application/json");
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        let response = server
            .router
            .clone()
            .oneshot(
                builder
                    .body(Body::from("{\"request_id\":\"blocked\"}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
    assert_eq!(picker.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        request(&server, "GET", "/api/v1/directory-picker", Value::Null)
            .await
            .1,
        json!({"supported":true})
    );
}

#[tokio::test]
async fn directory_picker_http_returns_pending_and_shutdown_gate_is_not_held_by_the_dialog() {
    let fixture = Fixture::new();
    let (picker, release) = picker();
    let server = LocalServer::bind_with_directory_picker(fixture.config(), picker.clone())
        .await
        .unwrap();
    let (status, pending) = tokio::time::timeout(
        Duration::from_secs(2),
        request(
            &server,
            "POST",
            "/api/v1/directory-picker",
            json!({"request_id":"waiting"}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        pending,
        json!({"request_id":"waiting","state":"pending","directory":null,"message":null})
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while picker.calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/directory-picker",
            json!({"request_id":"waiting"})
        )
        .await
        .1,
        pending
    );
    let (status, busy) = request(
        &server,
        "POST",
        "/api/v1/directory-picker",
        json!({"request_id":"other"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(busy["error"]["code"], "directory_picker_busy");
    let service = tokio::time::timeout(
        Duration::from_secs(2),
        request(&server, "GET", "/api/v1/service", Value::Null),
    )
    .await
    .unwrap()
    .1;
    let shutdown = json!({"command_id":"exit-picker","service_id":service["service_id"],"expected_version":service["version"],"project_ids":service["projects"].as_array().unwrap().iter().map(|p|p["project_id"].clone()).collect::<Vec<_>>()});
    assert_eq!(
        tokio::time::timeout(
            Duration::from_secs(2),
            request(&server, "POST", "/api/v1/service/shutdown", shutdown)
        )
        .await
        .unwrap()
        .0,
        StatusCode::ACCEPTED
    );
    let (_, cancelled) = request(
        &server,
        "GET",
        "/api/v1/directory-picker/waiting",
        Value::Null,
    )
    .await;
    assert_eq!(cancelled["state"], "cancelled");
    let (status, stopped) = request(
        &server,
        "POST",
        "/api/v1/directory-picker",
        json!({"request_id":"after-shutdown"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(stopped["error"]["code"], "service_stopping");
    release.send(()).unwrap();
    assert_eq!(picker.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        request(
            &server,
            "GET",
            "/api/v1/directory-picker/waiting",
            Value::Null
        )
        .await
        .1,
        cancelled
    );
}

#[tokio::test]
async fn directory_picker_http_checks_input_and_unknown_id_without_opening_a_dialog() {
    let fixture = Fixture::new();
    let (picker, _release) = picker();
    let server = LocalServer::bind_with_directory_picker(fixture.config(), picker.clone())
        .await
        .unwrap();
    for body in [
        Value::Null,
        json!({}),
        json!({"request_id":""}),
        json!({"request_id":"bad id"}),
        json!({"request_id":"valid","unknown":true}),
        json!({"request_id":"x".repeat(2048)}),
    ] {
        assert_eq!(
            request(&server, "POST", "/api/v1/directory-picker", body)
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        request(
            &server,
            "GET",
            "/api/v1/directory-picker/unknown",
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(picker.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn directory_picker_pending_worker_does_not_delay_local_server_shutdown() {
    let fixture = Fixture::new();
    let (picker, release) = picker();
    let server = LocalServer::bind_with_directory_picker(fixture.config(), picker)
        .await
        .unwrap();
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/directory-picker",
            json!({"request_id":"still-open"})
        )
        .await
        .1["state"],
        "pending"
    );
    let observed = server.router.clone();
    let host = server.address.to_string();
    let token = server.token.clone();
    tokio::time::timeout(Duration::from_secs(3), server.run_until(async {}))
        .await
        .unwrap()
        .unwrap();
    // The OS dialog still waits on its separate thread here; service lifetime
    // has already ended, and a late selection cannot overwrite cancellation.
    let response = observed
        .oneshot(
            Request::builder()
                .uri("/api/v1/directory-picker/still-open")
                .header("host", host)
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["state"],
        "cancelled"
    );
    release.send(()).unwrap();
}
