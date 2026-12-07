//! Push streams inside the real service: the scheduler publishes store changes,
//! and both ways of leaving Lab end open streams instead of waiting on them.

use super::*;
use prismlab_collaboration::{ChatMessage, MessageAuthor, MessageDelivery, MessageKind};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const STREAM: &str = "/api/v1/projects/test-project/feed/stream";

fn lab_note(id: &str) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        sequence: 0,
        author: MessageAuthor::Lab,
        instance_id: None,
        task_id: None,
        run_id: None,
        kind: MessageKind::Status,
        text: "PUSH_SERVER_TEXT 不进入推送".into(),
        delivery: MessageDelivery::Queued,
        turn_id: None,
        recipient: None,
        source_outbox: None,
        target_run: None,
    }
}

/// Reads the raw socket until `needle` appears; panics after the bound.
async fn read_until(socket: &mut tokio::net::TcpStream, seen: &mut Vec<u8>, needle: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !String::from_utf8_lossy(seen).contains(needle) {
            let mut chunk = [0u8; 4096];
            let read = socket.read(&mut chunk).await.unwrap();
            assert!(
                read > 0,
                "closed before {needle}: {}",
                String::from_utf8_lossy(seen)
            );
            seen.extend_from_slice(&chunk[..read]);
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {needle} in {}", String::from_utf8_lossy(seen)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scheduler_publishes_changes_and_lab_exit_ends_the_stream_cleanly() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let address = server.address();
    let token = server.token.clone();
    let state = server.state.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let running = tokio::spawn(server.run_until(async {
        let _ = stopped.await;
    }));
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket
        .write_all(
            format!(
                "GET {STREAM} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut seen = vec![];
    read_until(&mut socket, &mut seen, "event: invalidate").await;
    let head = String::from_utf8_lossy(&seen).to_lowercase();
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert!(head.contains("cache-control: no-store"), "{head}");

    // A store change reaches the open stream through the scheduler alone.
    let changed = Instant::now();
    let rev = {
        let mut owner = state.owned.lock().unwrap();
        owner.conversation.append(lab_note("pushed-note")).unwrap();
        owner.conversation.feed_rev().unwrap()
    };
    read_until(&mut socket, &mut seen, &format!("\"rev\":\"{rev}\"")).await;
    let latency = changed.elapsed();
    assert!(latency < Duration::from_secs(1), "{latency:?}");
    assert!(!String::from_utf8_lossy(&seen).contains("PUSH_SERVER_TEXT"));

    // Leaving Lab ends the response with its terminator; the bounded drain
    // never has to wait for the stream or abort it.
    let exit = Instant::now();
    stop.send(()).unwrap();
    read_until(&mut socket, &mut seen, "\"reason\":\"service_stopping\"").await;
    read_until(&mut socket, &mut seen, "\r\n0\r\n\r\n").await;
    let mut rest = vec![];
    tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut rest))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let elapsed = exit.elapsed();
    assert!(elapsed < Duration::from_secs(4), "{elapsed:?}");
    drop(state);
    // The workspace was released: another owner can bind it again.
    LocalServer::bind(fixture.config()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_goes_away_frees_its_stream_slot_promptly() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let address = server.address();
    let token = server.token.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let running = tokio::spawn(server.run_until(async {
        let _ = stopped.await;
    }));
    let request = format!(
        "GET {STREAM} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\r\n"
    );
    let connect = || async {
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut seen = vec![];
        read_until(&mut socket, &mut seen, "\r\n\r\n").await;
        (socket, String::from_utf8_lossy(&seen).into_owned())
    };
    let mut pages = vec![];
    for _ in 0..crate::feed_stream::PROJECT_STREAMS {
        let (socket, head) = connect().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        pages.push(socket);
    }
    let (_, head) = connect().await;
    assert!(head.starts_with("HTTP/1.1 429"), "{head}");
    // The pages close their connections without reading further.
    drop(pages);
    let closed = Instant::now();
    let reopened = loop {
        let (socket, head) = connect().await;
        if head.starts_with("HTTP/1.1 200") {
            break socket;
        }
        assert!(head.starts_with("HTTP/1.1 429"), "{head}");
        assert!(closed.elapsed() < Duration::from_secs(5), "slot still held");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let freed = closed.elapsed();
    assert!(freed < Duration::from_secs(2), "{freed:?}");
    drop(reopened);
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

async fn open(server: &LocalServer) -> axum::response::Response {
    server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(STREAM)
                .header("host", server.address.to_string())
                .header("authorization", format!("Bearer {}", server.token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn frame(body: &mut Body) -> Option<String> {
    let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
        .await
        .expect("a frame within the bound")?;
    Some(String::from_utf8(frame.unwrap().into_data().unwrap().to_vec()).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requested_shutdown_ends_streams_at_once_and_refuses_new_ones() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let response = open(&server).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    assert!(
        frame(&mut body)
            .await
            .unwrap()
            .contains("event: invalidate")
    );
    let (_, preview) = request(&server, "GET", "/api/v1/service", Value::Null).await;
    let projects = preview["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|project| project["project_id"].clone())
        .collect::<Vec<_>>();
    let (status, accepted) = request(
        &server,
        "POST",
        "/api/v1/service/shutdown",
        json!({"command_id":"stop-streams","service_id":preview["service_id"],"expected_version":preview["version"],"project_ids":projects}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
    // Stopping begins: the stream ends now, not when the listener closes.
    assert_eq!(
        frame(&mut body).await.unwrap(),
        "event: closing\ndata: {\"reason\":\"service_stopping\"}\n\n"
    );
    assert!(frame(&mut body).await.is_none());
    let refused = open(&server).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let bytes = refused.into_body().collect().await.unwrap().to_bytes();
    let refused: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refused["error"]["code"], "service_stopping");
    // Let the background closure finish before the fixture is removed.
    tokio::time::timeout(Duration::from_secs(5), async {
        while request(&server, "GET", "/api/v1/service", Value::Null)
            .await
            .1["phase"]
            == "stopping"
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
