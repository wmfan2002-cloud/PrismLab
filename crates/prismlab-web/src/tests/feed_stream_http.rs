//! Feed push invalidation over the real routes, security layer, Project owner
//! and store. Native frames come from the synthetic channel; nothing calls an
//! Agent. The stream only prompts the existing incremental read.

use super::*;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use http_body_util::BodyExt;
use tokio::sync::watch;
use tower::ServiceExt;

use crate::feed_stream::{PROJECT_STREAMS, Push, SERVICE_STREAMS, Timing};

const PROJECT: &str = "/api/v1/projects/stream-project";
const STREAM: &str = "/api/v1/projects/stream-project/feed/stream";
const AUTH: (&str, &str) = (
    "authorization",
    "Bearer synthetic-browser-token-not-a-bridge-capability",
);

struct Streams {
    router: Router,
    closed: watch::Sender<bool>,
    push: Push,
    host: String,
}

impl Streams {
    fn new(project: &LiveProject, timing: Timing) -> Self {
        let host = project
            .endpoint
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .to_owned();
        let closed = watch::Sender::new(false);
        let push = Push::new(project.projects.clone(), closed.subscribe(), timing);
        let router = crate::feed_stream::routes(push.clone())
            .merge(crate::projects::routes(project.projects.clone()))
            .layer(middleware::from_fn_with_state(
                Security {
                    host: host.clone(),
                    origin: format!("http://{host}"),
                    token: Arc::new(UI_TOKEN.into()),
                },
                crate::security::protect,
            ));
        Self {
            router,
            closed,
            push,
            host,
        }
    }

    async fn send(&self, path: &str, headers: &[(&str, &str)]) -> Response {
        let mut request = Request::builder()
            .method("GET")
            .uri(path)
            .header("host", &self.host);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn refused(&self, path: &str, headers: &[(&str, &str)]) -> (StatusCode, Value) {
        let response = self.send(path, headers).await;
        assert!(
            response.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("application/json")
        );
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn open(&self, headers: &[(&str, &str)]) -> Body {
        let response = self.send(STREAM, headers).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/event-stream; charset=utf-8"
        );
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        response.into_body()
    }

    async fn feed(&self, query: &str) -> Value {
        let response = self.send(&format!("{PROJECT}/feed?{query}"), &[AUTH]).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }
}

async fn frame(body: &mut Body) -> Option<String> {
    let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
        .await
        .expect("a frame within the bound")?;
    let data = frame.unwrap().into_data().unwrap();
    Some(String::from_utf8(data.to_vec()).unwrap())
}

/// The counter of an invalidation, after checking it carries nothing else.
fn counter(frame: &str) -> String {
    let lines = frame
        .strip_suffix("\n\n")
        .unwrap()
        .split('\n')
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 3, "{frame}");
    let id = lines[0].strip_prefix("id: ").unwrap();
    assert_eq!(lines[1], "event: invalidate");
    let data: Value = serde_json::from_str(lines[2].strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(data, json!({ "rev": id }), "{frame}");
    id.to_owned()
}

fn number(value: &str) -> u64 {
    value.parse().unwrap()
}

/// One coordinator text through the synthetic channel, then the scheduler's
/// publication step.
fn say(project: &LiveProject, message: &str, text: &str) {
    project.factory.text("main", message, text);
    project.tick();
    crate::feed_stream::publish(&project.projects);
}

fn texts(page: &Value) -> Vec<String> {
    page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["text"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_accepts_only_the_header_credential_and_explicit_inputs() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "stream-project").await;
    let streams = Streams::new(&project, Timing::DEFAULT);
    let in_url = format!("{STREAM}?token={UI_TOKEN}");
    type Case<'a> = (&'a str, Vec<(&'a str, &'a str)>, StatusCode, &'a str);
    let cases: [Case; 9] = [
        (
            STREAM,
            vec![],
            StatusCode::UNAUTHORIZED,
            "authentication_required",
        ),
        (
            &in_url,
            vec![],
            StatusCode::UNAUTHORIZED,
            "authentication_required",
        ),
        (
            STREAM,
            vec![("authorization", "Bearer another-token")],
            StatusCode::UNAUTHORIZED,
            "authentication_required",
        ),
        (
            &in_url,
            vec![AUTH],
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            STREAM,
            vec![AUTH, ("origin", "https://evil.example")],
            StatusCode::FORBIDDEN,
            "forbidden",
        ),
        (
            STREAM,
            vec![AUTH, ("sec-fetch-site", "cross-site")],
            StatusCode::FORBIDDEN,
            "forbidden",
        ),
        (
            STREAM,
            vec![AUTH, ("last-event-id", "01")],
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            STREAM,
            vec![AUTH, ("last-event-id", "1"), ("last-event-id", "2")],
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            "/api/v1/projects/missing-project/feed/stream",
            vec![AUTH],
            StatusCode::NOT_FOUND,
            "not_found",
        ),
    ];
    for (path, headers, status, code) in cases {
        let (actual, body) = streams.refused(path, &headers).await;
        assert_eq!(actual, status, "{path} {headers:?}: {body}");
        assert_eq!(body["error"]["code"], code, "{path} {headers:?}");
    }
    // A refusal never takes a stream slot.
    let mut held = vec![];
    for _ in 0..PROJECT_STREAMS {
        held.push(streams.open(&[AUTH]).await);
    }
    drop(held);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_is_announced_by_counter_only_and_read_through_the_feed() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "stream-project").await;
    let streams = Streams::new(&project, Timing::DEFAULT);
    let window = streams.feed("").await;
    let mut body = streams.open(&[AUTH]).await;
    // Without a known counter the first frame states the current one.
    let first = counter(&frame(&mut body).await.unwrap());
    assert_eq!(first, window["rev"]);

    say(&project, "pushed", "STREAM_BODY_TEXT_1 新的回答");
    let announced = frame(&mut body).await.unwrap();
    assert!(!announced.contains("STREAM_BODY_TEXT_1"), "{announced}");
    let rev = counter(&announced);
    assert!(number(&rev) > number(&first));

    // The announcement only prompts the existing incremental read.
    let delta = streams.feed(&format!("since={first}")).await;
    assert_eq!(delta["rev"], rev);
    assert!(
        texts(&delta)
            .iter()
            .any(|text| text.contains("STREAM_BODY_TEXT_1"))
    );
    // Publishing an unchanged store announces nothing more.
    crate::feed_stream::publish(&project.projects);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), body.frame())
            .await
            .is_err()
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnecting_with_the_known_counter_reports_only_missed_changes() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "stream-project").await;
    let streams = Streams::new(&project, Timing::DEFAULT);
    let known = streams.feed("").await["rev"].as_str().unwrap().to_owned();
    // Nothing missed: the stream only confirms that it is open.
    let mut body = streams.open(&[AUTH, ("last-event-id", &known)]).await;
    assert_eq!(frame(&mut body).await.unwrap(), ": ready\n\n");
    drop(body);

    say(&project, "missed-1", "断线期间的第一条");
    say(&project, "missed-2", "断线期间的第二条");
    let mut body = streams.open(&[AUTH, ("last-event-id", &known)]).await;
    let rev = counter(&frame(&mut body).await.unwrap());
    // Catching up uses the incremental read from the known counter: every
    // missed record once, and nothing after the announced counter.
    let delta = streams.feed(&format!("since={known}")).await;
    assert_eq!(delta["rev"], rev);
    let caught = texts(&delta);
    for text in ["断线期间的第一条", "断线期间的第二条"] {
        assert_eq!(caught.iter().filter(|item| item.contains(text)).count(), 1);
    }
    let after = streams.feed(&format!("since={rev}")).await;
    assert_eq!(after["messages"], json!([]));
    assert_eq!(after["turns"], json!([]));
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_streams_heartbeat_and_bursts_merge_for_a_slow_reader() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "stream-project").await;
    let streams = Streams::new(
        &project,
        Timing {
            heartbeat: Duration::from_millis(150),
            coalesce: Duration::from_millis(50),
        },
    );
    let known = streams.feed("").await["rev"].as_str().unwrap().to_owned();
    let mut body = streams.open(&[AUTH, ("last-event-id", &known)]).await;
    assert_eq!(frame(&mut body).await.unwrap(), ": ready\n\n");
    for _ in 0..2 {
        let started = Instant::now();
        assert_eq!(frame(&mut body).await.unwrap(), ": keepalive\n\n");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    // The reader is not reading while five changes land; it gets one frame
    // with the newest counter, not a queue of five.
    for index in 0..5 {
        say(
            &project,
            &format!("burst-{index}"),
            &format!("连续变化 {index}"),
        );
    }
    let latest = streams.feed("").await["rev"].as_str().unwrap().to_owned();
    assert_eq!(counter(&frame(&mut body).await.unwrap()), latest);
    assert_eq!(frame(&mut body).await.unwrap(), ": keepalive\n\n");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connection_limits_per_project_and_service_are_explicit() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "stream-project").await;
    let streams = Streams::new(&project, Timing::DEFAULT);
    let mut held = vec![];
    for _ in 0..PROJECT_STREAMS {
        held.push(streams.open(&[AUTH]).await);
    }
    let (status, body) = streams.refused(STREAM, &[AUTH]).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"]["code"], "stream_limit");
    // A closed stream (its body dropped, as when the page goes away) frees
    // its slot for the next one.
    held.pop();
    held.push(streams.open(&[AUTH]).await);
    held.clear();

    let others = u32::try_from(SERVICE_STREAMS - 1).unwrap();
    let _service = streams
        .push
        .streams
        .clone()
        .try_acquire_many_owned(others)
        .unwrap();
    let last = streams.open(&[AUTH]).await;
    let (status, body) = streams.refused(STREAM, &[AUTH]).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"]["code"], "stream_limit");
    drop(last);
    drop(streams.open(&[AUTH]).await);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_service_ends_open_streams_and_refuses_new_ones() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "stream-project").await;
    let streams = Streams::new(&project, Timing::DEFAULT);
    let mut bodies = vec![streams.open(&[AUTH]).await, streams.open(&[AUTH]).await];
    for body in &mut bodies {
        frame(body).await.unwrap();
    }
    streams.closed.send_replace(true);
    for body in &mut bodies {
        assert_eq!(
            frame(body).await.unwrap(),
            "event: closing\ndata: {\"reason\":\"service_stopping\"}\n\n"
        );
        assert!(frame(body).await.is_none());
    }
    let (status, body) = streams.refused(STREAM, &[AUTH]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "service_stopping");
    // Ordinary reads keep serving the fallback.
    assert!(streams.feed("").await["rev"].is_string());
    project.close().await;
}
