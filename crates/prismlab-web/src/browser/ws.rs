//! Pure safe-Rust RFC 6455 loopback WebSocket client for Chromium DevTools Protocol.
//!
//! Uses only `tokio::net::TcpStream`, `getrandom`, `ring` (SHA-1 for RFC 6455
//! `Sec-WebSocket-Accept`), and `base64`. Enforces loopback-only connections,
//! masked client frames, unmasked server frames up to 32 MiB, fragmented frames,
//! automatic Pong replies to Ping, and clean Close handling.

use std::{fmt, io, net::Ipv4Addr, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    time::timeout,
};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HANDSHAKE_HEADERS_BYTES: usize = 16 * 1024;
pub(crate) const MAX_FRAME_PAYLOAD: usize = 32 * 1024 * 1024;

const OPCODE_CONTINUATION: u8 = 0x0;
const OPCODE_TEXT: u8 = 0x1;
const OPCODE_BINARY: u8 = 0x2;
const OPCODE_CLOSE: u8 = 0x8;
const OPCODE_PING: u8 = 0x9;
const OPCODE_PONG: u8 = 0xA;

#[derive(Debug)]
pub(crate) enum WsError {
    InvalidPath,
    RandomUnavailable,
    Timeout,
    Io(io::Error),
    Handshake(String),
    Protocol(String),
    PayloadTooLarge(usize),
    Closed,
}

impl fmt::Display for WsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => f.write_str("invalid WebSocket path"),
            Self::RandomUnavailable => f.write_str("OS randomness unavailable"),
            Self::Timeout => f.write_str("WebSocket handshake timed out"),
            Self::Io(err) => write!(f, "WebSocket I/O error: {err}"),
            Self::Handshake(msg) => write!(f, "WebSocket handshake failed: {msg}"),
            Self::Protocol(msg) => write!(f, "WebSocket protocol error: {msg}"),
            Self::PayloadTooLarge(size) => {
                write!(
                    f,
                    "WebSocket frame/message size {size} exceeds 32 MiB limit"
                )
            }
            Self::Closed => f.write_str("WebSocket connection closed"),
        }
    }
}

impl std::error::Error for WsError {}

impl From<io::Error> for WsError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close { code: Option<u16>, reason: String },
}

pub(crate) struct WsConnection {
    reader: WsReader,
    writer: WsWriter,
}

impl fmt::Debug for WsConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WsConnection").finish_non_exhaustive()
    }
}

impl WsConnection {
    /// Connects to a loopback CDP WebSocket endpoint at `127.0.0.1:<port><ws_path>`.
    pub(crate) async fn connect_loopback(port: u16, ws_path: &str) -> Result<Self, WsError> {
        if port == 0 || !ws_path.starts_with('/') || ws_path.bytes().any(|b| b <= 0x20 || b == 0x7f)
        {
            return Err(WsError::InvalidPath);
        }

        let stream = timeout(
            HANDSHAKE_TIMEOUT,
            TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
        )
        .await
        .map_err(|_| WsError::Timeout)??;
        let _ = stream.set_nodelay(true);

        let (read_half, mut write_half) = stream.into_split();
        let mut buf_reader = BufReader::with_capacity(64 * 1024, read_half);

        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| WsError::RandomUnavailable)?;
        let sec_key = BASE64.encode(nonce);
        let expected_accept = compute_accept_key(&sec_key);

        let request = format!(
            "GET {ws_path} HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {sec_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\
             \r\n"
        );

        timeout(HANDSHAKE_TIMEOUT, async {
            write_half.write_all(request.as_bytes()).await?;
            write_half.flush().await?;
            verify_handshake_response(&mut buf_reader, &expected_accept).await
        })
        .await
        .map_err(|_| WsError::Timeout)??;

        Ok(Self {
            reader: WsReader {
                inner: buf_reader,
                frag_opcode: None,
                frag_buf: Vec::new(),
            },
            writer: WsWriter { inner: write_half },
        })
    }

    pub(crate) fn into_split(self) -> (WsReader, WsWriter) {
        (self.reader, self.writer)
    }
}

fn compute_accept_key(sec_key: &str) -> String {
    let mut input = String::with_capacity(sec_key.len() + WS_GUID.len());
    input.push_str(sec_key);
    input.push_str(WS_GUID);
    let hash = digest(&SHA1_FOR_LEGACY_USE_ONLY, input.as_bytes());
    BASE64.encode(hash.as_ref())
}

async fn verify_handshake_response(
    reader: &mut BufReader<OwnedReadHalf>,
    expected_accept: &str,
) -> Result<(), WsError> {
    let mut total_bytes = 0usize;
    let mut status_line = Vec::new();
    let n = read_header_line(reader, &mut status_line, &mut total_bytes).await?;
    if n == 0 {
        return Err(WsError::Handshake("EOF before HTTP status line".to_owned()));
    }
    let status_str = std::str::from_utf8(&status_line)
        .map_err(|_| WsError::Handshake("non-UTF-8 HTTP status line".to_owned()))?
        .trim_end_matches(['\r', '\n']);

    let mut parts = status_str.split_whitespace();
    let version = parts.next().unwrap_or("");
    let code = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") || code != "101" {
        return Err(WsError::Handshake(format!(
            "expected HTTP 101 Switching Protocols, got '{status_str}'"
        )));
    }

    let mut has_upgrade = false;
    let mut has_connection = false;
    let mut accept_value: Option<String> = None;

    loop {
        let mut line = Vec::new();
        let read = read_header_line(reader, &mut line, &mut total_bytes).await?;
        if read == 0 {
            return Err(WsError::Handshake(
                "EOF before end of HTTP headers".to_owned(),
            ));
        }
        let line_str = std::str::from_utf8(&line)
            .map_err(|_| WsError::Handshake("non-UTF-8 HTTP header".to_owned()))?
            .trim_end_matches(['\r', '\n']);
        if line_str.is_empty() {
            break;
        }
        if let Some((name, value)) = line_str.split_once(':') {
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket") {
                has_upgrade = true;
            } else if name.eq_ignore_ascii_case("connection")
                && value
                    .split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
            {
                has_connection = true;
            } else if name.eq_ignore_ascii_case("sec-websocket-accept") {
                accept_value = Some(value.to_owned());
            }
        }
    }

    if !has_upgrade || !has_connection {
        return Err(WsError::Handshake(
            "missing Upgrade: websocket or Connection: Upgrade header".to_owned(),
        ));
    }
    if accept_value.as_deref() != Some(expected_accept) {
        return Err(WsError::Handshake(
            "Sec-WebSocket-Accept header mismatch".to_owned(),
        ));
    }
    Ok(())
}

async fn read_header_line(
    reader: &mut BufReader<OwnedReadHalf>,
    buf: &mut Vec<u8>,
    total_bytes: &mut usize,
) -> Result<usize, WsError> {
    let mut count = 0usize;
    loop {
        let mut byte = [0u8; 1];
        match reader.read(&mut byte).await? {
            0 => return Ok(count),
            1 => {
                count += 1;
                *total_bytes += 1;
                if *total_bytes > MAX_HANDSHAKE_HEADERS_BYTES {
                    return Err(WsError::Handshake(
                        "HTTP handshake response headers exceeded 16 KiB".to_owned(),
                    ));
                }
                buf.push(byte[0]);
                if byte[0] == b'\n' {
                    return Ok(count);
                }
            }
            _ => unreachable!(),
        }
    }
}

pub(crate) struct WsReader {
    inner: BufReader<OwnedReadHalf>,
    frag_opcode: Option<u8>,
    frag_buf: Vec<u8>,
}

impl fmt::Debug for WsReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WsReader")
            .field("frag_opcode", &self.frag_opcode)
            .field("frag_buf_len", &self.frag_buf.len())
            .finish_non_exhaustive()
    }
}

impl WsReader {
    /// Reads the next complete WebSocket message, assembling fragmented data
    /// frames and yielding interleaved Ping/Pong/Close control messages.
    pub(crate) async fn next_message(&mut self) -> Result<WsMessage, WsError> {
        loop {
            let mut header = [0u8; 2];
            match self.inner.read_exact(&mut header).await {
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(WsError::Closed);
                }
                Err(err) => return Err(WsError::Io(err)),
            }

            let fin = (header[0] & 0x80) != 0;
            let rsv = header[0] & 0x70;
            let opcode = header[0] & 0x0f;
            let masked = (header[1] & 0x80) != 0;
            let len7 = header[1] & 0x7f;

            if rsv != 0 {
                return Err(WsError::Protocol(format!(
                    "non-zero RSV bits (0x{rsv:02x}) without negotiated extension"
                )));
            }
            if masked {
                return Err(WsError::Protocol(
                    "server sent masked WebSocket frame".to_owned(),
                ));
            }

            let payload_len: usize = match len7 {
                0..=125 => usize::from(len7),
                126 => {
                    let mut ext = [0u8; 2];
                    self.inner.read_exact(&mut ext).await?;
                    usize::from(u16::from_be_bytes(ext))
                }
                127 => {
                    let mut ext = [0u8; 8];
                    self.inner.read_exact(&mut ext).await?;
                    let raw_len = u64::from_be_bytes(ext);
                    if (raw_len & (1u64 << 63)) != 0 {
                        return Err(WsError::Protocol(
                            "64-bit frame length has most significant bit set".to_owned(),
                        ));
                    }
                    if raw_len > MAX_FRAME_PAYLOAD as u64 {
                        return Err(WsError::PayloadTooLarge(
                            usize::try_from(raw_len).unwrap_or(usize::MAX),
                        ));
                    }
                    raw_len as usize
                }
                _ => unreachable!(),
            };

            if payload_len > MAX_FRAME_PAYLOAD {
                return Err(WsError::PayloadTooLarge(payload_len));
            }

            let is_control = (opcode & 0x08) != 0;
            if is_control && (!fin || payload_len > 125) {
                return Err(WsError::Protocol(
                    "invalid control frame (fragmented or payload > 125 bytes)".to_owned(),
                ));
            }

            let mut payload = vec![0u8; payload_len];
            if payload_len > 0 {
                self.inner.read_exact(&mut payload).await?;
            }

            match opcode {
                OPCODE_PING => return Ok(WsMessage::Ping(payload)),
                OPCODE_PONG => return Ok(WsMessage::Pong(payload)),
                OPCODE_CLOSE => {
                    let (code, reason) = if payload.len() >= 2 {
                        let code = u16::from_be_bytes([payload[0], payload[1]]);
                        let reason = String::from_utf8_lossy(&payload[2..]).into_owned();
                        (Some(code), reason)
                    } else {
                        (None, String::new())
                    };
                    return Ok(WsMessage::Close { code, reason });
                }
                OPCODE_TEXT | OPCODE_BINARY => {
                    if self.frag_opcode.is_some() {
                        return Err(WsError::Protocol(
                            "received new data frame while fragmented message is in progress"
                                .to_owned(),
                        ));
                    }
                    if fin {
                        return finalize_data_message(opcode, payload);
                    }
                    self.frag_opcode = Some(opcode);
                    self.frag_buf = payload;
                }
                OPCODE_CONTINUATION => {
                    let Some(initial_opcode) = self.frag_opcode else {
                        return Err(WsError::Protocol(
                            "unexpected continuation frame without initial fragment".to_owned(),
                        ));
                    };
                    let new_len = self.frag_buf.len().saturating_add(payload.len());
                    if new_len > MAX_FRAME_PAYLOAD {
                        self.frag_opcode = None;
                        self.frag_buf.clear();
                        return Err(WsError::PayloadTooLarge(new_len));
                    }
                    self.frag_buf.extend_from_slice(&payload);
                    if fin {
                        self.frag_opcode = None;
                        let assembled = std::mem::take(&mut self.frag_buf);
                        return finalize_data_message(initial_opcode, assembled);
                    }
                }
                other => {
                    return Err(WsError::Protocol(format!(
                        "unsupported WebSocket opcode 0x{other:x}"
                    )));
                }
            }
        }
    }
}

fn finalize_data_message(opcode: u8, payload: Vec<u8>) -> Result<WsMessage, WsError> {
    if opcode == OPCODE_TEXT {
        let text = String::from_utf8(payload)
            .map_err(|_| WsError::Protocol("invalid UTF-8 in text frame".to_owned()))?;
        Ok(WsMessage::Text(text))
    } else {
        Ok(WsMessage::Binary(payload))
    }
}

pub(crate) struct WsWriter {
    inner: OwnedWriteHalf,
}

impl fmt::Debug for WsWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WsWriter").finish_non_exhaustive()
    }
}

impl WsWriter {
    pub(crate) async fn send_text(&mut self, text: &str) -> Result<(), WsError> {
        self.send_frame(OPCODE_TEXT, text.as_bytes()).await
    }

    pub(crate) async fn send_pong(&mut self, payload: &[u8]) -> Result<(), WsError> {
        let bounded = if payload.len() > 125 {
            &payload[..125]
        } else {
            payload
        };
        self.send_frame(OPCODE_PONG, bounded).await
    }

    pub(crate) async fn send_close(&mut self, code: u16) -> Result<(), WsError> {
        let bytes = code.to_be_bytes();
        self.send_frame(OPCODE_CLOSE, &bytes).await
    }

    async fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), WsError> {
        if payload.len() > MAX_FRAME_PAYLOAD {
            return Err(WsError::PayloadTooLarge(payload.len()));
        }
        let mut mask = [0u8; 4];
        getrandom::fill(&mut mask).map_err(|_| WsError::RandomUnavailable)?;

        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len <= 125 {
            frame.push(0x80 | (len as u8));
        } else if len <= 65_535 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (idx, &byte) in payload.iter().enumerate() {
            frame.push(byte ^ mask[idx & 3]);
        }

        self.inner.write_all(&frame).await?;
        self.inner.flush().await?;
        Ok(())
    }
}
