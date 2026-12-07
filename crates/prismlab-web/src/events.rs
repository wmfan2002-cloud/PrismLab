//! Service-wide invalidations. Payloads contain identifiers and revisions only;
//! readers retrieve authoritative data through the ordinary authenticated API.
use std::{
    collections::{BTreeMap, VecDeque},
    convert::Infallible,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes, HttpBody},
    extract::{RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
    routing::get,
};
use hyper::body::Frame;
use serde_json::Value;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::{Instant, sleep_until},
};

use crate::error::ApiError;

const CAPACITY: usize = 512;
const STREAM_LIMIT: usize = 16;
const COALESCE: Duration = Duration::from_millis(100);
const HEARTBEAT: Duration = Duration::from_secs(15);
const READY: &[u8] = b": ready\n\n";
const KEEPALIVE: &[u8] = b": keepalive\n\n";
const CLOSING: &[u8] = b"event: closing\ndata: {\"reason\":\"service_stopping\"}\n\n";
const RESYNC: &[u8] = b"event: resync\ndata: {\"reason\":\"lagged\"}\n\n";

#[derive(Clone)]
struct Event {
    seq: u64,
    topic: &'static str,
    scope_key: String,
    data: Value,
}

/// No conversation owner, work slot or database is touched by this bus.
pub(crate) struct EventBus {
    seq: AtomicU64,
    ring: Mutex<VecDeque<Event>>,
    changed: watch::Sender<u64>,
    closed: AtomicBool,
    streams: Arc<Semaphore>,
    agents_generation: Mutex<u64>,
}

impl std::fmt::Debug for EventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventBus")
            .field("seq", &self.seq.load(Ordering::Relaxed))
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .field("available_streams", &self.streams.available_permits())
            .finish()
    }
}

impl EventBus {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            seq: AtomicU64::new(0),
            ring: Mutex::new(VecDeque::with_capacity(CAPACITY)),
            changed: watch::Sender::new(0),
            closed: AtomicBool::new(false),
            streams: Arc::new(Semaphore::new(STREAM_LIMIT)),
            agents_generation: Mutex::new(0),
        })
    }

    pub(crate) fn publish(&self, topic: &'static str, scope_key: String, data: Value) -> u64 {
        let mut ring = self.ring.lock().unwrap_or_else(|error| error.into_inner());
        if self.closed.load(Ordering::Acquire) {
            return self.seq.load(Ordering::Acquire);
        }
        // Allocation and insertion share this lock, so concurrent publishers
        // cannot reorder the sequence or evict a newer item ahead of an older one.
        let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        if ring.len() == CAPACITY {
            ring.pop_front();
        }
        ring.push_back(Event {
            seq,
            topic,
            scope_key,
            data,
        });
        drop(ring);
        self.changed.send_if_modified(|latest| {
            if *latest < seq {
                *latest = seq;
                true
            } else {
                false
            }
        });
        seq
    }

    pub(crate) fn agents_changed(&self) {
        let mut generation = self
            .agents_generation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *generation += 1;
        self.publish(
            "agents",
            String::new(),
            serde_json::json!({"generation":*generation}),
        );
    }

    pub(crate) fn operation(&self, kind: &'static str, id: &str, state: &str) {
        self.publish(
            "operation",
            format!("{kind}:{id}"),
            serde_json::json!({"kind":kind,"id":id,"state":state}),
        );
    }

    pub(crate) fn close(&self) {
        let _ring = self.ring.lock().unwrap_or_else(|error| error.into_inner());
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.changed.send_modify(|_| {});
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn recorded(&self, topic: &str) -> Vec<Value> {
        self.ring
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.topic == topic)
            .map(|event| event.data.clone())
            .collect()
    }

    fn batch(&self, after: u64) -> Batch {
        let ring = self.ring.lock().unwrap_or_else(|error| error.into_inner());
        let latest = self.seq.load(Ordering::Acquire);
        if after > latest
            || ring
                .front()
                .is_some_and(|first| after < first.seq.saturating_sub(1))
        {
            return Batch::Lagged(latest);
        }
        let mut merged = BTreeMap::new();
        for event in ring.iter().filter(|event| event.seq > after) {
            merged.insert((event.topic, event.scope_key.as_str()), event);
        }
        let mut events = merged.into_values().cloned().collect::<Vec<_>>();
        events.sort_by_key(|event| event.seq);
        Batch::Events(events)
    }
}

enum Batch {
    Lagged(u64),
    Events(Vec<Event>),
}

pub(crate) fn routes(bus: Arc<EventBus>) -> Router {
    Router::new()
        .route("/api/v1/events", get(stream))
        .with_state(bus)
}

fn resume_id(headers: &HeaderMap) -> Result<Option<u64>, ApiError> {
    let mut values = headers.get_all("last-event-id").iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ApiError::invalid());
    }
    crate::dto::decimal(value.to_str().map_err(|_| ApiError::invalid())?).map(Some)
}

async fn stream(
    State(bus): State<Arc<EventBus>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if query.is_some() {
        return Err(ApiError::invalid());
    }
    // The outer security::protect middleware validates the credential. Keep
    // the transport's header-only requirement explicit here as well.
    let mut authorization = headers.get_all(header::AUTHORIZATION).iter();
    let bearer = authorization
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if authorization.next().is_some() || bearer.is_none_or(str::is_empty) {
        return Err(ApiError::authentication());
    }
    let known = resume_id(&headers)?;
    let permit = bus
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "stream_limit",
            message: "推送连接已达上限，请关闭多余连接后重试。",
        })?;
    let mut changed = bus.changed.subscribe();
    let current = *changed.borrow_and_update();
    let events = Stream {
        bus,
        changed,
        cursor: known.unwrap_or(current),
        sent: Instant::now(),
        _permit: permit,
    };
    let mut response = Response::new(Body::new(EventBody::Ready(events)));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

struct Stream {
    bus: Arc<EventBus>,
    changed: watch::Receiver<u64>,
    cursor: u64,
    sent: Instant,
    _permit: OwnedSemaphorePermit,
}

impl Stream {
    async fn next(mut self) -> (Bytes, Option<Self>) {
        loop {
            if self.bus.closed.load(Ordering::Acquire) {
                return (Bytes::from_static(CLOSING), None);
            }
            if self.bus.seq.load(Ordering::Acquire) != self.cursor {
                tokio::select! {
                    () = sleep_until(self.sent + COALESCE) => {},
                    result = self.changed.changed() => {
                        if result.is_err() { return (Bytes::from_static(CLOSING), None); }
                        continue;
                    }
                }
                if self.bus.closed.load(Ordering::Acquire) {
                    return (Bytes::from_static(CLOSING), None);
                }
                let batch = self.bus.batch(self.cursor);
                self.changed.borrow_and_update();
                self.sent = Instant::now();
                return match batch {
                    Batch::Lagged(latest) => {
                        self.cursor = latest;
                        (Bytes::from_static(RESYNC), Some(self))
                    }
                    Batch::Events(events) => {
                        let mut frame = String::new();
                        for event in events {
                            self.cursor = event.seq;
                            frame.push_str(&format!(
                                "id: {}\nevent: {}\ndata: {}\n\n",
                                event.seq, event.topic, event.data
                            ));
                        }
                        (Bytes::from(frame), Some(self))
                    }
                };
            }
            tokio::select! {
                result = self.changed.changed() => {
                    if result.is_err() { return (Bytes::from_static(CLOSING), None); }
                }
                () = sleep_until(self.sent + HEARTBEAT) => {
                    self.sent = Instant::now();
                    return (Bytes::from_static(KEEPALIVE), Some(self));
                }
            }
        }
    }
}

type Pending = Pin<Box<dyn Future<Output = (Bytes, Option<Stream>)> + Send>>;
enum EventBody {
    Ready(Stream),
    Waiting(Pending),
    Done,
}

impl HttpBody for EventBody {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let this = self.get_mut();
        match std::mem::replace(this, Self::Done) {
            Self::Ready(events) => {
                *this = Self::Waiting(Box::pin(events.next()));
                Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(READY)))))
            }
            Self::Waiting(mut pending) => match pending.as_mut().poll(cx) {
                Poll::Pending => {
                    *this = Self::Waiting(pending);
                    Poll::Pending
                }
                Poll::Ready((frame, rest)) => {
                    if let Some(events) = rest {
                        *this = Self::Waiting(Box::pin(events.next()));
                    }
                    Poll::Ready(Some(Ok(Frame::data(frame))))
                }
            },
            Self::Done => Poll::Ready(None),
        }
    }
    fn is_end_stream(&self) -> bool {
        matches!(self, Self::Done)
    }
}

#[cfg(test)]
#[path = "tests/events.rs"]
mod tests;
