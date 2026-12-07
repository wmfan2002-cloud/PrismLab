//! Push invalidation for the agent console feed (CONSOLE `API.md` §9).
//!
//! A stream carries only the Project's latest change counter. Every record is
//! still read through the authenticated incremental feed, so redaction, scope
//! filtering and paging keep exactly one implementation; a push is only a
//! faster prompt to pull. A stream never takes the Project owner or one of its
//! operation slots, keeps no queue for a slow reader (the newest counter
//! replaces older ones), and ends as soon as the service stops normal work.

use std::{
    convert::Infallible,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes, HttpBody},
    extract::{Path, RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
    routing::get,
};
use hyper::body::Frame;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::{Instant, sleep_until},
};

use crate::{error::ApiError, projects::Projects};

/// Streams one conversation accepts at once. Legacy routes use the default team.
pub(crate) const PROJECT_STREAMS: usize = 4;
/// Streams the whole service accepts. Each keeps a connection open and the
/// listener admits 64, so most capacity stays with ordinary requests.
pub(crate) const SERVICE_STREAMS: usize = 16;

const READY: &[u8] = b": ready\n\n";
const KEEPALIVE: &[u8] = b": keepalive\n\n";

#[derive(Clone, Copy, Debug)]
pub(crate) struct Timing {
    /// Longest silence before a comment line shows the stream is alive.
    pub heartbeat: Duration,
    /// Shortest gap between two frames; changes in between merge into one.
    pub coalesce: Duration,
}

impl Timing {
    pub(crate) const DEFAULT: Self = Self {
        heartbeat: Duration::from_secs(15),
        coalesce: Duration::from_millis(100),
    };
}

/// The latest change counter of one open conversation. The scheduler raises it
/// after each tick; streams only observe it. Dropping it (the Project's owner
/// is released) ends that Project's streams.
#[derive(Debug)]
pub(crate) struct FeedSignal {
    rev: watch::Sender<u64>,
    streams: Arc<Semaphore>,
}

impl FeedSignal {
    pub(crate) fn new(rev: u64) -> Self {
        Self {
            rev: watch::Sender::new(rev),
            streams: Arc::new(Semaphore::new(PROJECT_STREAMS)),
        }
    }

    /// Raises the counter and wakes streams; an equal or older value is ignored.
    pub(crate) fn publish(&self, rev: u64) -> bool {
        self.rev.send_if_modified(|current| {
            let newer = rev > *current;
            if newer {
                *current = rev;
            }
            newer
        })
    }
}

/// Reads each open Project's stored counter after a scheduler tick. An owner
/// busy with a request is skipped; the next tick reads it again.
#[cfg(test)]
pub(crate) fn publish(projects: &Projects) {
    let Ok(opened) = projects.opened() else {
        return;
    };
    for project in opened {
        let Ok(owner) = project.owned.try_lock() else {
            continue;
        };
        let rev = owner.conversation.feed_rev();
        drop(owner);
        if let Ok(rev) = rev {
            project.push.publish(rev);
        }
    }
}

#[derive(Clone)]
pub(crate) struct Push {
    projects: Arc<Projects>,
    closed: watch::Receiver<bool>,
    pub(crate) streams: Arc<Semaphore>,
    timing: Timing,
}

impl Push {
    /// `closed` becomes true when the service stops normal work.
    pub(crate) fn new(
        projects: Arc<Projects>,
        closed: watch::Receiver<bool>,
        timing: Timing,
    ) -> Self {
        Self {
            projects,
            closed,
            streams: Arc::new(Semaphore::new(SERVICE_STREAMS)),
            timing,
        }
    }
}

pub(crate) fn routes(push: Push) -> Router {
    Router::new()
        .route("/api/v1/projects/{project}/feed/stream", get(stream))
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/feed/stream",
            get(conversation_stream),
        )
        .with_state(push)
}

const fn limited() -> ApiError {
    ApiError {
        status: StatusCode::TOO_MANY_REQUESTS,
        code: "stream_limit",
        message: "推送连接已达上限；页面继续按间隔读取。",
    }
}

const fn stopping() -> ApiError {
    ApiError {
        status: StatusCode::CONFLICT,
        code: "service_stopping",
        message: "Lab 正在退出，不再建立推送连接。",
    }
}

/// The counter the client already has, from the previous stream's `id:`.
fn last_event_id(headers: &HeaderMap) -> Result<Option<u64>, ApiError> {
    let mut values = headers.get_all("last-event-id").iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ApiError::invalid());
    }
    let value = value.to_str().map_err(|_| ApiError::invalid())?;
    crate::dto::decimal(value).map(Some)
}

async fn stream(
    State(push): State<Push>,
    Path(project): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let signal = crate::feed::opened(&push.projects, &project)?.push;
    stream_for(push, signal, query, headers)
}

async fn conversation_stream(
    State(push): State<Push>,
    Path((project, conversation)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let signal = push
        .projects
        .conversation(&project, &conversation)
        .map_err(|error| {
            if error.status == StatusCode::CONFLICT {
                ApiError::not_found()
            } else {
                error
            }
        })?
        .push;
    stream_for(push, signal, query, headers)
}

fn stream_for(
    push: Push,
    signal: Arc<FeedSignal>,
    query: Option<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // Credentials travel only in the Authorization header; nothing is read
    // from the URL, and a query string is refused rather than ignored.
    if query.is_some() {
        return Err(ApiError::invalid());
    }
    let known = last_event_id(&headers)?;
    if *push.closed.borrow() {
        return Err(stopping());
    }
    let permits = vec![
        push.streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| limited())?,
        signal
            .streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| limited())?,
    ];
    let mut rev = signal.rev.subscribe();
    // Keep only the receiver: holding the signal would keep the Project's
    // sender alive after its owner is released.
    drop(signal);
    let current = *rev.borrow_and_update();
    let first = if known == Some(current) {
        Bytes::from_static(READY)
    } else {
        invalidate(current)
    };
    let events = Events {
        rev,
        closed: push.closed.clone(),
        timing: push.timing,
        sent: Instant::now(),
        _permits: permits,
    };
    let mut response = Response::new(Body::new(EventBody::Start(first, events)));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    Ok(response)
}

/// The only data a stream carries: the Project's change counter.
fn invalidate(rev: u64) -> Bytes {
    Bytes::from(format!(
        "id: {rev}\nevent: invalidate\ndata: {{\"rev\":\"{rev}\"}}\n\n"
    ))
}

/// The final frame, telling the client not to expect more on this stream.
fn closing(reason: &'static str) -> Bytes {
    Bytes::from(format!(
        "event: closing\ndata: {{\"reason\":\"{reason}\"}}\n\n"
    ))
}

struct Events {
    rev: watch::Receiver<u64>,
    closed: watch::Receiver<bool>,
    timing: Timing,
    /// When the previous frame was produced.
    sent: Instant,
    /// Released with the response body, including when the client goes away.
    _permits: Vec<OwnedSemaphorePermit>,
}

impl Events {
    /// The next frame, and the state when another frame may follow.
    async fn next(mut self) -> (Bytes, Option<Self>) {
        let heartbeat = self.sent + self.timing.heartbeat;
        tokio::select! {
            biased;
            () = closed(&mut self.closed) => return (closing("service_stopping"), None),
            changed = self.rev.changed() => {
                if changed.is_err() {
                    return (closing("project_closed"), None);
                }
            }
            () = sleep_until(heartbeat) => {
                self.sent = Instant::now();
                return (Bytes::from_static(KEEPALIVE), Some(self));
            }
        }
        // Counters published during the minimum gap replace this one.
        tokio::select! {
            biased;
            () = closed(&mut self.closed) => return (closing("service_stopping"), None),
            () = sleep_until(self.sent + self.timing.coalesce) => {}
        }
        let rev = *self.rev.borrow_and_update();
        self.sent = Instant::now();
        (invalidate(rev), Some(self))
    }
}

/// A dropped sender means the service itself is gone, which also ends a stream.
async fn closed(closed: &mut watch::Receiver<bool>) {
    let _ = closed.wait_for(|closed| *closed).await;
}

type Pending = Pin<Box<dyn Future<Output = (Bytes, Option<Events>)> + Send>>;

/// Produces one frame at a time, only when the connection asks for it, so a
/// reader that does not keep up never builds a backlog.
enum EventBody {
    Start(Bytes, Events),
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
        match std::mem::replace(this, EventBody::Done) {
            EventBody::Start(first, events) => {
                *this = EventBody::Waiting(Box::pin(events.next()));
                Poll::Ready(Some(Ok(Frame::data(first))))
            }
            EventBody::Waiting(mut pending) => match pending.as_mut().poll(cx) {
                Poll::Pending => {
                    *this = EventBody::Waiting(pending);
                    Poll::Pending
                }
                Poll::Ready((frame, rest)) => {
                    if let Some(events) = rest {
                        *this = EventBody::Waiting(Box::pin(events.next()));
                    }
                    Poll::Ready(Some(Ok(Frame::data(frame))))
                }
            },
            EventBody::Done => Poll::Ready(None),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, EventBody::Done)
    }
}

#[cfg(test)]
#[path = "tests/feed_stream.rs"]
mod tests;
