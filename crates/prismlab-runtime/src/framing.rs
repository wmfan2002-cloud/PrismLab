use std::{error::Error, fmt};

use serde_json::Value;

/// Safe diagnostics: errors never include bytes from a native output stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    ZeroLimit,
    TooLarge,
    InvalidUtf8,
    InvalidJson,
    ExpectedObject,
    TruncatedFrame,
    Closed,
}

impl fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ZeroLimit => "native frame byte limit must be positive",
            Self::TooLarge => "native frame exceeded the configured byte limit",
            Self::InvalidUtf8 => "native frame is not valid UTF-8",
            Self::InvalidJson => "native frame is not valid JSON",
            Self::ExpectedObject => "native frame must be a JSON object",
            Self::TruncatedFrame => "native stream ended before a frame delimiter",
            Self::Closed => "native stream decoder is already closed",
        })
    }
}

impl Error for FrameError {}

impl FrameError {
    /// Stable, content-free classification; never includes native bytes.
    pub fn diagnostic_code(self) -> &'static str {
        match self {
            Self::ZeroLimit => "native_frame_zero_limit",
            Self::TooLarge => "native_frame_too_large",
            Self::InvalidUtf8 => "native_frame_invalid_utf8",
            Self::InvalidJson => "native_frame_invalid_json",
            Self::ExpectedObject => "native_frame_expected_object",
            Self::TruncatedFrame => "native_frame_truncated",
            Self::Closed => "native_frame_decoder_closed",
        }
    }
}

/// Incrementally decodes newline-delimited JSON objects from stdout bytes.
///
/// A limit applies to bytes before LF, including an optional CR. Empty lines are
/// invalid JSON. Each bad frame produces one error; the next LF resynchronizes
/// parsing. Valid frames before or after an error remain available to callers.
/// This recovery is framing only: a transport must decide whether it is safe to
/// continue a protocol after the error. Stderr must never be mixed into this input.
#[derive(Clone)]
pub struct NdjsonDecoder {
    limit: usize,
    pending: Vec<u8>,
    discarding: bool,
    closed: bool,
}

impl fmt::Debug for NdjsonDecoder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NdjsonDecoder")
            .field("limit", &self.limit)
            .field("buffered_bytes", &self.pending.len())
            .field("discarding", &self.discarding)
            .field("closed", &self.closed)
            .finish()
    }
}

impl NdjsonDecoder {
    pub fn new(max_frame_bytes: usize) -> Result<Self, FrameError> {
        if max_frame_bytes == 0 {
            return Err(FrameError::ZeroLimit);
        }
        Ok(Self {
            limit: max_frame_bytes,
            pending: Vec::new(),
            discarding: false,
            closed: false,
        })
    }

    /// Returns completed frames and errors in arrival order, without losing a
    /// successful prefix when a later frame in the same read is malformed.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Value, FrameError>> {
        if self.closed {
            return vec![Err(FrameError::Closed)];
        }
        let mut frames = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                if self.discarding {
                    self.discarding = false;
                } else {
                    frames.push(parse_frame(&self.pending));
                    self.pending.clear();
                }
            } else if !self.discarding {
                if self.pending.len() == self.limit {
                    self.pending.clear();
                    self.discarding = true;
                    frames.push(Err(FrameError::TooLarge));
                } else {
                    self.pending.push(byte);
                }
            }
        }
        frames
    }

    /// Closes this stream. An unterminated final object is not delivered as a
    /// complete frame. Oversize frames already reported by `push` are not repeated.
    /// Closing twice is harmless; reuse requires a new decoder and transport.
    pub fn finish(&mut self) -> Result<(), FrameError> {
        self.closed = true;
        self.discarding = false;
        if self.pending.is_empty() {
            Ok(())
        } else {
            self.pending.clear();
            Err(FrameError::TruncatedFrame)
        }
    }
}

pub(crate) fn parse_frame(bytes: &[u8]) -> Result<Value, FrameError> {
    let text = std::str::from_utf8(bytes).map_err(|_| FrameError::InvalidUtf8)?;
    let value: Value = serde_json::from_str(text).map_err(|_| FrameError::InvalidJson)?;
    if !value.is_object() {
        return Err(FrameError::ExpectedObject);
    }
    Ok(value)
}
