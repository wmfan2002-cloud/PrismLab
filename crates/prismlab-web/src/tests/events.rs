use super::*;
use axum::http::Request;
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

async fn connect(bus: Arc<EventBus>, known: Option<&str>) -> Response {
    let mut request = Request::builder()
        .uri("/api/v1/events")
        .header(header::AUTHORIZATION, "Bearer synthetic-token");
    if let Some(known) = known {
        request = request.header("last-event-id", known);
    }
    routes(bus)
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn frame(response: &mut Response) -> String {
    let frame = tokio::time::timeout(Duration::from_secs(2), response.body_mut().frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap()
}

#[tokio::test]
async fn events_ready_resume_and_scope_coalescing_preserve_exact_wire_contract() {
    let bus = EventBus::new();
    bus.publish(
        "feed",
        "p/c".into(),
        json!({"project_id":"p","conversation_id":"c","rev":"1"}),
    );
    bus.publish(
        "feed",
        "p/c".into(),
        json!({"project_id":"p","conversation_id":"c","rev":"2"}),
    );
    bus.publish("conversation", "p/c".into(), json!({"project_id":"p","conversation_id":"c","state_version":3,"app_gen":4,"feed_rev":"2"}));
    bus.publish(
        "feed",
        "p/other".into(),
        json!({"project_id":"p","conversation_id":"other","rev":"1"}),
    );
    let began = Instant::now();
    let mut response = connect(bus.clone(), Some("0")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(frame(&mut response).await, ": ready\n\n");
    let batch = frame(&mut response).await;
    assert!(began.elapsed() >= COALESCE);
    assert!(!batch.contains("id: 1\n"));
    assert_eq!(batch.matches("event: feed\n").count(), 2);
    assert!(batch.contains("id: 2\nevent: feed\ndata: "));
    assert!(batch.contains("id: 3\nevent: conversation\ndata: "));
    assert!(batch.contains("\"state_version\":3"));
    assert!(batch.contains("\"rev\":\"2\""));
    assert!(batch.find("id: 2").unwrap() < batch.find("id: 4").unwrap());
    let mut resumed = connect(bus.clone(), Some("3")).await;
    assert_eq!(frame(&mut resumed).await, ": ready\n\n");
    let next = frame(&mut resumed).await;
    assert!(next.starts_with("id: 4\nevent: feed\n"));
    assert_eq!(next.matches("id: ").count(), 1);
    bus.close();
    assert_eq!(
        frame(&mut resumed).await,
        String::from_utf8(CLOSING.to_vec()).unwrap()
    );
    assert!(resumed.body_mut().frame().await.is_none());
}

#[tokio::test]
async fn events_reject_queries_invalid_resume_and_missing_header_authorization() {
    for (uri, auth, known, expected) in [
        ("/api/v1/events?", true, None, StatusCode::BAD_REQUEST),
        (
            "/api/v1/events?token=secret",
            true,
            None,
            StatusCode::BAD_REQUEST,
        ),
        ("/api/v1/events", false, None, StatusCode::UNAUTHORIZED),
        ("/api/v1/events", true, Some("-1"), StatusCode::BAD_REQUEST),
        ("/api/v1/events", true, Some("1.0"), StatusCode::BAD_REQUEST),
    ] {
        let mut request = Request::builder().uri(uri);
        if auth {
            request = request.header(header::AUTHORIZATION, "Bearer synthetic-token");
        }
        if let Some(known) = known {
            request = request.header("last-event-id", known);
        }
        let response = routes(EventBus::new())
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{uri}");
    }
}

#[tokio::test]
async fn events_require_the_current_service_bearer_and_do_not_accept_cookie_credentials() {
    let token = Arc::new("current-service-token".to_owned());
    let router = routes(EventBus::new()).layer(axum::middleware::from_fn_with_state(
        crate::security::Security {
            host: "127.0.0.1:12345".into(),
            origin: "http://127.0.0.1:12345".into(),
            token,
        },
        crate::security::protect,
    ));
    for (bearer, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("Bearer stale-service-token"), StatusCode::UNAUTHORIZED),
        (Some("Bearer current-service-token"), StatusCode::OK),
    ] {
        let mut request = Request::builder()
            .uri("/api/v1/events")
            .header(header::HOST, "127.0.0.1:12345")
            .header(header::COOKIE, "token=current-service-token");
        if let Some(bearer) = bearer {
            request = request.header(header::AUTHORIZATION, bearer);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
}

#[tokio::test]
async fn events_slow_consumers_and_old_resume_ids_get_resync_without_unbounded_backlog() {
    let bus = EventBus::new();
    let mut slow = connect(bus.clone(), None).await;
    assert_eq!(frame(&mut slow).await, ": ready\n\n");
    for n in 0..=CAPACITY {
        bus.publish("projects", n.to_string(), json!({"reason":"changed"}));
    }
    assert_eq!(bus.ring.lock().unwrap().len(), CAPACITY);
    assert_eq!(
        frame(&mut slow).await,
        String::from_utf8(RESYNC.to_vec()).unwrap()
    );
    let mut old = connect(bus.clone(), Some("0")).await;
    assert_eq!(frame(&mut old).await, ": ready\n\n");
    assert_eq!(
        frame(&mut old).await,
        String::from_utf8(RESYNC.to_vec()).unwrap()
    );
    bus.publish("agents", String::new(), json!({"generation":1}));
    assert!(frame(&mut slow).await.contains("event: agents\n"));
}

#[tokio::test]
async fn events_stream_permits_are_released_with_the_response_body() {
    let bus = EventBus::new();
    let mut streams = Vec::new();
    for _ in 0..STREAM_LIMIT {
        let response = connect(bus.clone(), None).await;
        assert_eq!(response.status(), StatusCode::OK);
        streams.push(response);
    }
    assert_eq!(
        connect(bus.clone(), None).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    streams.pop();
    assert_eq!(connect(bus.clone(), None).await.status(), StatusCode::OK);
}

#[test]
fn events_concurrent_publishers_keep_ring_sequence_ordered_and_generations_monotonic() {
    let bus = EventBus::new();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let bus = bus.clone();
            scope.spawn(move || {
                for _ in 0..40 {
                    bus.agents_changed();
                }
            });
        }
    });
    let ring = bus.ring.lock().unwrap();
    assert_eq!(ring.len(), 160);
    for (index, event) in ring.iter().enumerate() {
        assert_eq!(event.seq, index as u64 + 1);
        assert_eq!(event.data["generation"], index as u64 + 1);
    }
}

#[test]
fn events_close_serializes_with_in_flight_publications() {
    let bus = EventBus::new();
    let gate = Arc::new(std::sync::Barrier::new(5));
    std::thread::scope(|scope| {
        for publisher in 0..4 {
            let bus = bus.clone();
            let gate = gate.clone();
            scope.spawn(move || {
                gate.wait();
                for n in 0..40 {
                    bus.publish(
                        "projects",
                        format!("{publisher}/{n}"),
                        json!({"reason":"updated"}),
                    );
                }
            });
        }
        gate.wait();
        bus.close();
    });
    let at_close = bus.seq.load(Ordering::Acquire);
    assert_eq!(
        bus.publish("projects", "late".into(), json!({"reason":"late"})),
        at_close
    );
    let ring = bus.ring.lock().unwrap();
    assert_eq!(ring.len() as u64, at_close);
    assert!(ring.back().is_none_or(|last| last.seq == at_close));
    assert!(!ring.iter().any(|event| event.scope_key == "late"));
}

#[tokio::test]
async fn events_closed_bus_sends_ready_then_closing_and_rejects_later_publications() {
    let bus = EventBus::new();
    bus.close();
    assert_eq!(
        bus.publish("projects", String::new(), json!({"reason":"late"})),
        0
    );
    let mut response = connect(bus, None).await;
    assert_eq!(frame(&mut response).await, ": ready\n\n");
    assert_eq!(
        frame(&mut response).await,
        String::from_utf8(CLOSING.to_vec()).unwrap()
    );
}

#[tokio::test]
async fn events_quiet_stream_emits_keepalive_and_close_interrupts_waiting() {
    let bus = EventBus::new();
    let stream = Stream {
        changed: bus.changed.subscribe(),
        bus: bus.clone(),
        cursor: 0,
        sent: Instant::now() - HEARTBEAT,
        _permit: bus.streams.clone().try_acquire_owned().unwrap(),
    };
    let (heartbeat, stream) = stream.next().await;
    assert_eq!(heartbeat.as_ref(), KEEPALIVE);
    let pending = tokio::spawn(stream.unwrap().next());
    bus.close();
    let (closing, stream) = tokio::time::timeout(Duration::from_secs(1), pending)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closing.as_ref(), CLOSING);
    assert!(stream.is_none());
}
