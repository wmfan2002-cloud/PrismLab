//! Frame production of the push stream without HTTP: merging, heartbeats and
//! the two ways a stream ends.

use super::*;
use http_body_util::BodyExt;

const QUICK: Timing = Timing {
    heartbeat: Duration::from_secs(30),
    coalesce: Duration::from_millis(60),
};

fn events(rev: &watch::Sender<u64>, closed: &watch::Sender<bool>, timing: Timing) -> Events {
    Events {
        rev: rev.subscribe(),
        closed: closed.subscribe(),
        timing,
        sent: Instant::now(),
        _permits: vec![],
    }
}

async fn text(body: &mut EventBody) -> Option<String> {
    let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
        .await
        .expect("a frame within the bound")?;
    let data = frame.unwrap().into_data().unwrap();
    Some(String::from_utf8(data.to_vec()).unwrap())
}

#[test]
fn the_counter_only_moves_forward() {
    let signal = FeedSignal::new(5);
    let mut observer = signal.rev.subscribe();
    assert!(!signal.publish(5));
    assert!(!signal.publish(3));
    assert!(!observer.has_changed().unwrap());
    assert!(signal.publish(9));
    assert_eq!(*observer.borrow_and_update(), 9);
    // Without any observer the newest value is still kept for the next one.
    drop(observer);
    assert!(signal.publish(12));
    assert_eq!(*signal.rev.subscribe().borrow(), 12);
}

#[tokio::test]
async fn changes_during_the_minimum_gap_merge_into_the_newest_counter() {
    let (rev, closed) = (watch::Sender::new(1), watch::Sender::new(false));
    let started = Instant::now();
    let mut body = EventBody::Start(invalidate(1), events(&rev, &closed, QUICK));
    assert_eq!(
        text(&mut body).await.unwrap(),
        "id: 1\nevent: invalidate\ndata: {\"rev\":\"1\"}\n\n"
    );
    // A reader that does not keep up: a thousand changes, nothing queued.
    for value in 2..=1000 {
        rev.send_replace(value);
    }
    assert_eq!(
        text(&mut body).await.unwrap(),
        "id: 1000\nevent: invalidate\ndata: {\"rev\":\"1000\"}\n\n"
    );
    assert!(started.elapsed() >= QUICK.coalesce);
    // Another change after the gap is a separate frame, still only the counter.
    rev.send_replace(1001);
    let next = text(&mut body).await.unwrap();
    assert_eq!(
        next,
        "id: 1001\nevent: invalidate\ndata: {\"rev\":\"1001\"}\n\n"
    );
    assert!(!body.is_end_stream());
}

#[tokio::test]
async fn a_quiet_stream_sends_comment_heartbeats_within_the_interval() {
    let (rev, closed) = (watch::Sender::new(7), watch::Sender::new(false));
    let timing = Timing {
        heartbeat: Duration::from_millis(80),
        ..QUICK
    };
    let mut body = EventBody::Start(Bytes::from_static(READY), events(&rev, &closed, timing));
    assert_eq!(text(&mut body).await.unwrap(), ": ready\n\n");
    for _ in 0..2 {
        let started = Instant::now();
        assert_eq!(text(&mut body).await.unwrap(), ": keepalive\n\n");
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(60), "{waited:?}");
        assert!(waited < Duration::from_secs(2), "{waited:?}");
    }
}

#[tokio::test]
async fn closing_the_service_ends_the_stream_even_with_a_change_pending() {
    let (rev, closed) = (watch::Sender::new(1), watch::Sender::new(false));
    let mut body = EventBody::Start(invalidate(1), events(&rev, &closed, QUICK));
    text(&mut body).await.unwrap();
    rev.send_replace(2);
    closed.send_replace(true);
    assert_eq!(
        text(&mut body).await.unwrap(),
        "event: closing\ndata: {\"reason\":\"service_stopping\"}\n\n"
    );
    assert!(body.is_end_stream());
    assert!(text(&mut body).await.is_none());
}

#[tokio::test]
async fn closing_during_the_merge_gap_wins_over_the_pending_change() {
    let (rev, closed) = (watch::Sender::new(1), watch::Sender::new(false));
    let timing = Timing {
        coalesce: Duration::from_secs(30),
        ..QUICK
    };
    let mut body = EventBody::Start(invalidate(1), events(&rev, &closed, timing));
    text(&mut body).await.unwrap();
    rev.send_replace(2);
    let closer = closed.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        closer.send_replace(true);
    });
    assert_eq!(
        text(&mut body).await.unwrap(),
        "event: closing\ndata: {\"reason\":\"service_stopping\"}\n\n"
    );
    assert!(text(&mut body).await.is_none());
}

#[tokio::test]
async fn a_released_project_or_a_gone_service_ends_the_stream() {
    let (rev, closed) = (watch::Sender::new(1), watch::Sender::new(false));
    let mut body = EventBody::Start(invalidate(1), events(&rev, &closed, QUICK));
    text(&mut body).await.unwrap();
    drop(rev);
    assert_eq!(
        text(&mut body).await.unwrap(),
        "event: closing\ndata: {\"reason\":\"project_closed\"}\n\n"
    );
    assert!(text(&mut body).await.is_none());

    let (rev, closed) = (watch::Sender::new(1), watch::Sender::new(false));
    let mut body = EventBody::Start(invalidate(1), events(&rev, &closed, QUICK));
    text(&mut body).await.unwrap();
    drop(closed);
    assert_eq!(
        text(&mut body).await.unwrap(),
        "event: closing\ndata: {\"reason\":\"service_stopping\"}\n\n"
    );
    assert!(body.is_end_stream());
}

#[test]
fn the_last_event_id_is_one_decimal_counter() {
    let mut headers = HeaderMap::new();
    assert_eq!(last_event_id(&headers).unwrap(), None);
    headers.insert("last-event-id", HeaderValue::from_static("1842"));
    assert_eq!(last_event_id(&headers).unwrap(), Some(1842));
    for bad in ["", "01", "-1", "1e3", "18446744073709551616", "rev"] {
        headers.insert("last-event-id", HeaderValue::from_str(bad).unwrap());
        assert_eq!(last_event_id(&headers).unwrap_err().code, "invalid_request");
    }
    headers.insert("last-event-id", HeaderValue::from_static("1"));
    headers.append("last-event-id", HeaderValue::from_static("2"));
    assert_eq!(last_event_id(&headers).unwrap_err().code, "invalid_request");
    let mut opaque = HeaderMap::new();
    opaque.insert("last-event-id", HeaderValue::from_bytes(b"\xff").unwrap());
    assert_eq!(last_event_id(&opaque).unwrap_err().code, "invalid_request");
}
