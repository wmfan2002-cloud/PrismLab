//! Multiplexed Chrome DevTools Protocol (CDP) JSON-RPC client over `ws.rs`.
//!
//! Splits the WebSocket connection into dedicated background reader and writer
//! tasks, routes JSON-RPC responses by `id: u64` with flat `sessionId` support,
//! enforces per-call deadlines (default 12s), and broadcasts incoming CDP events.

use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Map, Value, json};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    task::AbortHandle,
    time::timeout,
};

use super::ws::{WsConnection, WsError, WsMessage, WsReader, WsWriter};

pub(crate) const DEFAULT_CDP_TIMEOUT: Duration = Duration::from_secs(12);
const WRITER_QUEUE_CAPACITY: usize = 256;
const EVENT_BROADCAST_CAPACITY: usize = 512;

#[derive(Debug, Clone)]
pub(crate) struct CdpEvent {
    pub session_id: Option<String>,
    pub method: String,
    pub params: Value,
}

#[derive(Debug, Clone)]
pub(crate) enum CdpError {
    Transport(String),
    Protocol {
        code: i64,
        message: String,
        data: Option<String>,
    },
    Timeout {
        method: String,
        timeout_ms: u64,
    },
    Disconnected(String),
    Serialization(String),
}

impl fmt::Display for CdpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(msg) => write!(f, "CDP transport error: {msg}"),
            Self::Protocol {
                code,
                message,
                data,
            } => match data {
                Some(extra) if !extra.is_empty() => {
                    write!(f, "CDP error ({code}): {message} ({extra})")
                }
                _ => write!(f, "CDP error ({code}): {message}"),
            },
            Self::Timeout { method, timeout_ms } => {
                write!(f, "CDP call '{method}' timed out after {timeout_ms}ms")
            }
            Self::Disconnected(reason) => write!(f, "CDP connection closed: {reason}"),
            Self::Serialization(msg) => write!(f, "CDP serialization error: {msg}"),
        }
    }
}

impl std::error::Error for CdpError {}

impl From<WsError> for CdpError {
    fn from(value: WsError) -> Self {
        Self::Transport(value.to_string())
    }
}

enum WriterCmd {
    Text(String),
    Pong(Vec<u8>),
    Close,
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, CdpError>>>>>;

struct CdpInner {
    next_id: AtomicU64,
    connected: Arc<AtomicBool>,
    writer_tx: mpsc::Sender<WriterCmd>,
    pending: PendingMap,
    events_tx: broadcast::Sender<CdpEvent>,
    reader_abort: AbortHandle,
    writer_abort: AbortHandle,
}

impl Drop for CdpInner {
    fn drop(&mut self) {
        self.connected.store(false, Ordering::Release);
        self.reader_abort.abort();
        self.writer_abort.abort();
    }
}

#[derive(Clone)]
pub(crate) struct CdpClient {
    inner: Arc<CdpInner>,
}

impl fmt::Debug for CdpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CdpClient")
            .field("connected", &self.is_connected())
            .finish_non_exhaustive()
    }
}

impl CdpClient {
    pub(crate) async fn connect(port: u16, ws_path: &str) -> Result<Self, CdpError> {
        let connection = WsConnection::connect_loopback(port, ws_path).await?;
        let (reader, writer) = connection.into_split();

        let connected = Arc::new(AtomicBool::new(true));
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (writer_tx, writer_rx) = mpsc::channel::<WriterCmd>(WRITER_QUEUE_CAPACITY);
        let (events_tx, _) = broadcast::channel::<CdpEvent>(EVENT_BROADCAST_CAPACITY);

        let writer_connected = connected.clone();
        let writer_pending = pending.clone();
        let writer_handle = tokio::spawn(run_writer_task(
            writer,
            writer_rx,
            writer_connected,
            writer_pending,
        ));

        let reader_connected = connected.clone();
        let reader_pending = pending.clone();
        let reader_writer_tx = writer_tx.clone();
        let reader_events_tx = events_tx.clone();
        let reader_handle = tokio::spawn(run_reader_task(
            reader,
            reader_connected,
            reader_pending,
            reader_writer_tx,
            reader_events_tx,
        ));

        Ok(Self {
            inner: Arc::new(CdpInner {
                next_id: AtomicU64::new(1),
                connected,
                writer_tx,
                pending,
                events_tx,
                reader_abort: reader_handle.abort_handle(),
                writer_abort: writer_handle.abort_handle(),
            }),
        })
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::Acquire)
    }

    pub(crate) fn subscribe_events(&self) -> broadcast::Receiver<CdpEvent> {
        self.inner.events_tx.subscribe()
    }

    pub(crate) async fn call_default(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.call(session_id, method, params, DEFAULT_CDP_TIMEOUT)
            .await
    }

    pub(crate) async fn call(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        deadline: Duration,
    ) -> Result<Value, CdpError> {
        if !self.is_connected() {
            return Err(CdpError::Disconnected("not connected".to_owned()));
        }

        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut envelope = Map::with_capacity(4);
        envelope.insert("id".to_owned(), json!(id));
        envelope.insert("method".to_owned(), json!(method));
        envelope.insert(
            "params".to_owned(),
            if params.is_null() { json!({}) } else { params },
        );
        if let Some(sid) = session_id {
            envelope.insert("sessionId".to_owned(), json!(sid));
        }
        let payload = serde_json::to_string(&Value::Object(envelope))
            .map_err(|err| CdpError::Serialization(err.to_string()))?;

        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut guard = self
                .inner
                .pending
                .lock()
                .map_err(|_| CdpError::Disconnected("pending map poisoned".to_owned()))?;
            if !self.is_connected() {
                return Err(CdpError::Disconnected("connection closed".to_owned()));
            }
            guard.insert(id, resp_tx);
        }

        if self
            .inner
            .writer_tx
            .send(WriterCmd::Text(payload))
            .await
            .is_err()
        {
            if let Ok(mut guard) = self.inner.pending.lock() {
                guard.remove(&id);
            }
            return Err(CdpError::Disconnected("writer task stopped".to_owned()));
        }

        match timeout(deadline, resp_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CdpError::Disconnected(
                "response channel closed before reply".to_owned(),
            )),
            Err(_) => {
                if let Ok(mut guard) = self.inner.pending.lock() {
                    guard.remove(&id);
                }
                Err(CdpError::Timeout {
                    method: method.to_owned(),
                    timeout_ms: deadline.as_millis() as u64,
                })
            }
        }
    }

    /// Best-effort fire-and-forget call (used for `Page.screencastFrameAck`).
    pub(crate) fn send_fire_and_forget(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) {
        if !self.is_connected() {
            return;
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut envelope = Map::with_capacity(4);
        envelope.insert("id".to_owned(), json!(id));
        envelope.insert("method".to_owned(), json!(method));
        envelope.insert(
            "params".to_owned(),
            if params.is_null() { json!({}) } else { params },
        );
        if let Some(sid) = session_id {
            envelope.insert("sessionId".to_owned(), json!(sid));
        }
        if let Ok(payload) = serde_json::to_string(&Value::Object(envelope)) {
            let _ = self.inner.writer_tx.try_send(WriterCmd::Text(payload));
        }
    }

    pub(crate) async fn close(&self) {
        self.inner.connected.store(false, Ordering::Release);
        let _ = self.inner.writer_tx.try_send(WriterCmd::Close);
        fail_all_pending(&self.inner.pending, "client closed");
    }
}

async fn run_writer_task(
    mut writer: WsWriter,
    mut rx: mpsc::Receiver<WriterCmd>,
    connected: Arc<AtomicBool>,
    pending: PendingMap,
) {
    while let Some(cmd) = rx.recv().await {
        let res = match cmd {
            WriterCmd::Text(text) => writer.send_text(&text).await,
            WriterCmd::Pong(payload) => writer.send_pong(&payload).await,
            WriterCmd::Close => {
                let _ = writer.send_close(1000).await;
                break;
            }
        };
        if let Err(err) = res {
            connected.store(false, Ordering::Release);
            fail_all_pending(&pending, &format!("write failed: {err}"));
            return;
        }
    }
    connected.store(false, Ordering::Release);
    fail_all_pending(&pending, "writer closed");
}

async fn run_reader_task(
    mut reader: WsReader,
    connected: Arc<AtomicBool>,
    pending: PendingMap,
    writer_tx: mpsc::Sender<WriterCmd>,
    events_tx: broadcast::Sender<CdpEvent>,
) {
    let reason = loop {
        match reader.next_message().await {
            Ok(WsMessage::Text(text)) => {
                handle_incoming_text(&text, &pending, &events_tx);
            }
            Ok(WsMessage::Binary(_)) => {
                // CDP JSON-RPC uses text frames; ignore unexpected binary frames.
            }
            Ok(WsMessage::Ping(payload)) => {
                let _ = writer_tx.try_send(WriterCmd::Pong(payload));
            }
            Ok(WsMessage::Pong(_)) => {}
            Ok(WsMessage::Close { code, reason }) => {
                let _ = writer_tx.try_send(WriterCmd::Close);
                break match code {
                    Some(c) if !reason.is_empty() => format!("peer closed ({c}: {reason})"),
                    Some(c) => format!("peer closed ({c})"),
                    None => "peer closed".to_owned(),
                };
            }
            Err(err) => break err.to_string(),
        }
    };

    connected.store(false, Ordering::Release);
    fail_all_pending(&pending, &reason);
}

fn handle_incoming_text(text: &str, pending: &PendingMap, events_tx: &broadcast::Sender<CdpEvent>) {
    let Ok(mut value) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let Some(obj) = value.as_object_mut() else {
        return;
    };

    if let Some(id) = obj.get("id").and_then(Value::as_u64) {
        let sender = pending.lock().ok().and_then(|mut map| map.remove(&id));
        if let Some(tx) = sender {
            let reply = if let Some(err_val) = obj.remove("error") {
                let code = err_val
                    .get("code")
                    .and_then(Value::as_i64)
                    .unwrap_or(-32000);
                let message = err_val
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown CDP error")
                    .to_owned();
                let data = err_val.get("data").and_then(|v| {
                    v.as_str()
                        .map(ToOwned::to_owned)
                        .or_else(|| Some(v.to_string()))
                });
                Err(CdpError::Protocol {
                    code,
                    message,
                    data,
                })
            } else {
                Ok(obj.remove("result").unwrap_or_else(|| json!({})))
            };
            let _ = tx.send(reply);
        }
        return;
    }

    if let Some(method) = obj
        .get("method")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
    {
        let session_id = obj
            .get("sessionId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let params = obj.remove("params").unwrap_or_else(|| json!({}));
        let _ = events_tx.send(CdpEvent {
            session_id,
            method,
            params,
        });
    }
}

fn fail_all_pending(pending: &PendingMap, reason: &str) {
    if let Ok(mut guard) = pending.lock() {
        for (_, tx) in guard.drain() {
            let _ = tx.send(Err(CdpError::Disconnected(reason.to_owned())));
        }
    }
}
