//! A scoped stdio MCP relay, and the same relay as a command-line client for
//! Agents that reach the Lab tools by running a shell command (see `cli`).
//! It contains no task interpretation or model client.

use axum::{
    body::Bytes,
    http::{Request, StatusCode, Uri},
};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};

// Eight attempts in total. Each attempt keeps the original JSON-RPC id/body.
const RETRY_DELAYS_MS: [u64; 7] = [150, 250, 400, 600, 800, 1000, 1000];

#[derive(Debug)]
enum PostFailure {
    Connection,
    Other,
}

impl From<BridgeError> for PostFailure {
    fn from(_: BridgeError) -> Self {
        Self::Other
    }
}

#[path = "bridge_cli.rs"]
mod cli;
pub use cli::run_bridge_cli;

struct AbortConnection(tokio::task::AbortHandle);
impl Drop for AbortConnection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BridgeError;
impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrismLab MCP bridge could not complete the scoped local request")
    }
}
impl std::error::Error for BridgeError {}

/// Runs only when the native MCP client explicitly starts this executable.
/// Secrets are obtained from that owned process environment, never argv/logs.
pub async fn run_bridge() -> Result<(), BridgeError> {
    let (uri, token) = endpoint()?;
    let mut input = std::io::BufReader::new(std::io::stdin());
    let mut output = std::io::stdout().lock();
    loop {
        let mut line = vec![];
        let count = (&mut input)
            .take(128 * 1024 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| BridgeError)?;
        if count == 0 {
            return Ok(());
        }
        if count > 128 * 1024 {
            return Err(BridgeError);
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let request: Value = serde_json::from_slice(&line).map_err(|_| BridgeError)?;
        let id = request.get("id").cloned();
        let response=match relay(&uri,&token,&request).await{
            Ok(response)=>response,
            Err(_)=>id.map(|id|json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"No complete Lab answer arrived. Check the task or tool read entry, then retain the same request id if repeating.","data":{"outcome_unknown":true}}})),
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response).map_err(|_| BridgeError)?;
            output
                .write_all(b"\n")
                .and_then(|()| output.flush())
                .map_err(|_| BridgeError)?;
        }
    }
}

/// The loopback endpoint and run-scoped capability from the owned process
/// environment. Neither value is ever printed.
fn endpoint() -> Result<(Uri, String), BridgeError> {
    let endpoint = std::env::var("PRISMLAB_BRIDGE_URL").map_err(|_| BridgeError)?;
    let token = std::env::var("PRISMLAB_BRIDGE_TOKEN").map_err(|_| BridgeError)?;
    let uri: Uri = endpoint.parse().map_err(|_| BridgeError)?;
    if uri.scheme_str() != Some("http")
        || uri.host() != Some("127.0.0.1")
        || uri.port_u16().is_none_or(|p| p == 0)
        || uri.path() != "/api/bridge/v1"
        || uri.query().is_some()
        || token.len() < 16
        || token.len() > 512
        || token.chars().any(char::is_whitespace)
    {
        return Err(BridgeError);
    }
    Ok((uri, token))
}

async fn relay(uri: &Uri, token: &str, request: &Value) -> Result<Option<Value>, BridgeError> {
    let (status, bytes) = post(uri, token, request).await?;
    if status == StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if !status.is_success() {
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| BridgeError)?;
        let message = body["error"]["message"]
            .as_str()
            .unwrap_or("The Lab refused the request.");
        let retry_safe = body["error"]["retry_safe"] == true;
        let outcome_unknown =
            body["error"]["outcome_unknown"] == true || (!retry_safe && status.is_server_error());
        return Ok(request.get("id").cloned().map(|id|json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":message,"data":{"cause":body["error"]["code"],"retry_safe":retry_safe,"outcome_unknown":outcome_unknown}}})));
    }
    let response: Value = serde_json::from_slice(&bytes).map_err(|_| BridgeError)?;
    if response["jsonrpc"] != "2.0"
        || response.get("id") != request.get("id")
        || response.get("result").is_some() == response.get("error").is_some()
    {
        return Err(BridgeError);
    }
    Ok(Some(response))
}

/// Shared by stdio MCP and the shell client. Only an explicit admission
/// refusal can replay a tool call; connection loss is retryable solely for
/// the read-only MCP handshake. Unknown tool outcomes always reach the caller.
async fn post(uri: &Uri, token: &str, body: &Value) -> Result<(StatusCode, Bytes), BridgeError> {
    for attempt in 0..=RETRY_DELAYS_MS.len() {
        let result = post_once(uri, token, body).await;
        let retry = match &result {
            Ok((status, bytes)) => retry_safe_busy(*status, bytes),
            Err(PostFailure::Connection) => retryable_handshake(body),
            Err(PostFailure::Other) => false,
        };
        if !retry || attempt == RETRY_DELAYS_MS.len() {
            return result.map_err(|_| BridgeError);
        }
        // Independent bridge processes must not retry in lockstep under a
        // multi-Agent startup burst. This jitter contains no request data.
        let jitter = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos() as u64
            + u64::from(std::process::id());
        tokio::time::sleep(std::time::Duration::from_millis(
            RETRY_DELAYS_MS[attempt] + jitter % 51,
        ))
        .await;
    }
    unreachable!("the last attempt returns its outcome")
}

fn retry_safe_busy(status: StatusCode, bytes: &[u8]) -> bool {
    status == StatusCode::SERVICE_UNAVAILABLE
        && serde_json::from_slice::<Value>(bytes).is_ok_and(|body| {
            body["error"]["retry_safe"] == true && body["error"]["outcome_unknown"] != true
        })
}

fn retryable_handshake(body: &Value) -> bool {
    matches!(body["method"].as_str(), Some("initialize" | "tools/list"))
}

fn connection_failure(error: &hyper::Error) -> PostFailure {
    use std::error::Error;
    let mut source = error.source();
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return io_failure(io);
        }
        source = cause.source();
    }
    if error.is_closed() || error.is_incomplete_message() {
        PostFailure::Connection
    } else {
        PostFailure::Other
    }
}

fn io_failure(error: &std::io::Error) -> PostFailure {
    match error.kind() {
        std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::UnexpectedEof => PostFailure::Connection,
        _ => PostFailure::Other,
    }
}

/// One request to the Lab. Timeouts, malformed answers and size-limit errors
/// are not transient connection resets and do not trigger automatic retries.
async fn post_once(
    uri: &Uri,
    token: &str,
    body: &Value,
) -> Result<(StatusCode, Bytes), PostFailure> {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", uri.port_u16().ok_or(BridgeError)?))
        .await
        .map_err(|error| io_failure(&error))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| connection_failure(&error))?;
    let connection = tokio::spawn(connection);
    let _connection_guard = AbortConnection(connection.abort_handle());
    let request = Request::builder()
        .method("POST")
        .uri(uri.path())
        .header("host", uri.authority().ok_or(BridgeError)?.as_str())
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("connection", "close")
        .body(Full::new(Bytes::from(
            serde_json::to_vec(body).map_err(|_| BridgeError)?,
        )))
        .map_err(|_| BridgeError)?;
    // An on-demand MCP call waits for a server to start or a tool to return.
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(75),
        sender.send_request(request),
    )
    .await
    .map_err(|_| BridgeError)?
    .map_err(|error| connection_failure(&error))?;
    let status = response.status();
    let bytes = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        Limited::new(response.into_body(), 1024 * 1024).collect(),
    )
    .await
    .map_err(|_| BridgeError)?
    .map_err(|error| {
        error
            .downcast_ref::<hyper::Error>()
            .map(connection_failure)
            .unwrap_or(PostFailure::Other)
    })?
    .to_bytes();
    connection.abort();
    Ok((status, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn scripted_relay(
        request: &Value,
        replies: Vec<Option<(StatusCode, Value)>>,
    ) -> (Result<Option<Value>, BridgeError>, Vec<Value>) {
        use std::sync::{Arc, Mutex};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}/api/bridge/v1", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = seen.clone();
        let peer = tokio::spawn(async move {
            for reply in replies {
                let (stream, _) = listener.accept().await.unwrap();
                let recorded = recorded.clone();
                let disconnect = reply.is_none();
                let service = hyper::service::service_fn(
                    move |request: hyper::Request<hyper::body::Incoming>| {
                        let recorded = recorded.clone();
                        let reply = reply.clone();
                        async move {
                            let bytes = request
                                .into_body()
                                .collect()
                                .await
                                .map_err(std::io::Error::other)?
                                .to_bytes();
                            recorded
                                .lock()
                                .unwrap()
                                .push(serde_json::from_slice::<Value>(&bytes).unwrap());
                            let Some((status, body)) = reply else {
                                return Err(std::io::ErrorKind::ConnectionReset.into());
                            };
                            Ok::<_, std::io::Error>(
                                axum::http::Response::builder()
                                    .status(status)
                                    .header("connection", "close")
                                    .body(Full::new(Bytes::from(body.to_string())))
                                    .unwrap(),
                            )
                        }
                    },
                );
                let served = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
                if !disconnect {
                    served.unwrap();
                }
            }
        });
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            relay(&uri, "synthetic-bridge-token", request),
        )
        .await
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), peer)
            .await
            .unwrap()
            .unwrap();
        let requests = seen.lock().unwrap().clone();
        (response, requests)
    }

    #[tokio::test]
    async fn busy_admission_recovers_initialize_discovery_and_safe_tool_calls() {
        for method in ["initialize", "tools/list", "tools/call"] {
            let request = json!({"jsonrpc":"2.0", "id":"original-id", "method":method,
                "params":{"name":"lab_submit", "arguments":{"summary":"done"}}});
            let answer = json!({"jsonrpc":"2.0", "id":"original-id",
                "result":{"tools":[{"name":"lab_submit"}]}});
            let (response, seen) = scripted_relay(
                &request,
                vec![
                    Some((
                        StatusCode::SERVICE_UNAVAILABLE,
                        json!({"error":{"code":"busy","retry_safe":true}}),
                    )),
                    Some((StatusCode::OK, answer.clone())),
                ],
            )
            .await;
            assert_eq!(response.unwrap(), Some(answer));
            assert_eq!(seen, vec![request.clone(), request]);
        }
    }

    #[tokio::test]
    async fn unknown_tool_outcomes_return_without_replay() {
        let request = json!({"jsonrpc":"2.0", "id":17, "method":"tools/call"});
        for error in [
            json!({"code":"busy","retry_safe":false,"outcome_unknown":true}),
            json!({"code":"busy","retry_safe":true,"outcome_unknown":true}),
        ] {
            let (response, seen) = scripted_relay(
                &request,
                vec![Some((
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({"error":error}),
                ))],
            )
            .await;
            let response = response.unwrap().unwrap();
            assert_eq!(response["error"]["code"], -32000);
            assert_eq!(response["error"]["data"]["outcome_unknown"], true);
            assert_eq!(seen, vec![request.clone()]);
        }
    }

    #[tokio::test]
    async fn sustained_busy_stops_after_eight_attempts_with_admission_evidence() {
        let request = json!({"jsonrpc":"2.0", "id":19, "method":"initialize"});
        let busy = Some((
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":{"code":"busy","retry_safe":true}}),
        ));
        let (response, seen) = scripted_relay(&request, vec![busy; 8]).await;
        let response = response.unwrap().unwrap();
        assert_eq!(seen, vec![request; 8]);
        assert_eq!(response["error"]["code"], -32000);
        assert_eq!(response["error"]["data"]["retry_safe"], true);
        assert_eq!(response["error"]["data"]["outcome_unknown"], false);
    }

    #[tokio::test]
    async fn lost_response_retries_handshake_but_never_replays_tool_execution() {
        for method in ["initialize", "tools/list"] {
            let request = json!({"jsonrpc":"2.0", "id":23, "method":method});
            let answer = json!({"jsonrpc":"2.0", "id":23, "result":{}});
            let (response, seen) =
                scripted_relay(&request, vec![None, Some((StatusCode::OK, answer.clone()))]).await;
            assert_eq!(response.unwrap(), Some(answer));
            assert_eq!(seen, vec![request.clone(), request]);
        }
        let request = json!({"jsonrpc":"2.0", "id":24, "method":"tools/call"});
        let (response, seen) = scripted_relay(&request, vec![None]).await;
        assert_eq!(response, Err(BridgeError));
        assert_eq!(seen, vec![request]);
    }

    #[test]
    fn only_explicit_safe_503_admission_failures_can_replay_tool_calls() {
        let busy = br#"{"error":{"code":"busy","retry_safe":true}}"#;
        assert!(retry_safe_busy(StatusCode::SERVICE_UNAVAILABLE, busy));
        assert!(!retry_safe_busy(StatusCode::INTERNAL_SERVER_ERROR, busy));
        for body in [
            br#"{"error":{"retry_safe":false}}"#.as_slice(),
            br#"{"error":{"retry_safe":"true"}}"#,
            br#"{"error":{"retry_safe":true,"outcome_unknown":true}}"#,
            b"unreadable",
        ] {
            assert!(!retry_safe_busy(StatusCode::SERVICE_UNAVAILABLE, body));
        }
        assert_eq!(RETRY_DELAYS_MS.len() + 1, 8);
    }

    #[test]
    fn connection_loss_retries_only_the_read_only_handshake() {
        for method in ["initialize", "tools/list"] {
            assert!(retryable_handshake(&json!({"method": method})));
        }
        for method in ["tools/call", "notifications/initialized", "unknown"] {
            assert!(!retryable_handshake(&json!({"method": method})));
        }
        assert!(matches!(
            io_failure(&std::io::ErrorKind::ConnectionReset.into()),
            PostFailure::Connection
        ));
        assert!(matches!(
            io_failure(&std::io::ErrorKind::TimedOut.into()),
            PostFailure::Other
        ));
    }
}
