//! Pi's `agent_end` repeats the entire low-level run, including image tool
//! results. Each original message is bounded, but their aggregate need not be.
//! Small frames follow the ordinary codec unchanged. For an oversized frame,
//! serde validates each complete message under the same byte limit, discards
//! its repeated contents, and keeps only the last assistant's stop/error.
//! This is a transport projection, never a turn-completion decision.

use std::{
    cell::Cell,
    fmt,
    io::{self, BufRead, BufReader, Cursor, Read},
    rc::Rc,
    sync::mpsc::SyncSender,
};

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};

use super::{READ_CHUNK, Stream, TransportEvent};
use crate::{FrameError, framing::parse_frame};

pub(super) fn read_stream(reader: impl Read, limit: usize, events: SyncSender<TransportEvent>) {
    let mut reader = BufReader::with_capacity(READ_CHUNK, reader);
    loop {
        let event = match read_frame(&mut reader, limit) {
            Ok(Some(Ok(frame))) => TransportEvent::Stdout(frame),
            Ok(Some(Err(error))) => TransportEvent::FrameError(error),
            Ok(None) => break,
            Err(error) => {
                let _ = events.send(TransportEvent::ReadError {
                    stream: Stream::Stdout,
                    kind: error.kind(),
                });
                break;
            }
        };
        if events.send(event).is_err() {
            return;
        }
    }
    let _ = events.send(TransportEvent::StreamClosed(Stream::Stdout));
}

fn read_frame(
    reader: &mut impl BufRead,
    limit: usize,
) -> io::Result<Option<Result<Value, FrameError>>> {
    let mut line = Line {
        reader,
        delimited: false,
    };
    let mut prefix = Vec::new();
    line.by_ref()
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut prefix)?;
    if prefix.is_empty() && !line.delimited {
        return Ok(None);
    }
    if prefix.len() <= limit {
        return Ok(Some(if line.delimited {
            parse_frame(&prefix)
        } else {
            Err(FrameError::TruncatedFrame)
        }));
    }

    let budget = Rc::new(Budget::new(limit));
    let parsed = {
        let input = BudgetRead {
            reader: Cursor::new(prefix).chain(&mut line),
            budget: budget.clone(),
        };
        let mut decoder = serde_json::Deserializer::from_reader(input);
        Aggregate(budget.clone())
            .deserialize(&mut decoder)
            .and_then(|value| decoder.end().map(|()| value))
    };
    if !budget.exceeded.get()
        && let Some(kind) = parsed
            .as_ref()
            .err()
            .and_then(serde_json::Error::io_error_kind)
    {
        return Err(kind.into());
    }
    // A rejected frame consumes only its own physical line. A later valid
    // event remains available, without making the protocol fault recoverable.
    io::copy(&mut line, &mut io::sink())?;
    Ok(Some(if !line.delimited {
        Err(FrameError::TruncatedFrame)
    } else if budget.exceeded.get() {
        Err(FrameError::TooLarge)
    } else {
        match parsed {
            Ok(Some(value)) if value.to_string().len() <= limit => Ok(value),
            Ok(_) => Err(FrameError::TooLarge),
            Err(_) => Err(FrameError::InvalidJson),
        }
    }))
}

/// Presents exactly one LF-delimited frame as a reader. Escaped newlines and
/// UTF-8 U+2028/U+2029 stay inside JSON strings; EOF never supplies a delimiter.
struct Line<'a, R> {
    reader: &'a mut R,
    delimited: bool,
}

impl<R: BufRead> Read for Line<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.delimited || buffer.is_empty() {
            return Ok(0);
        }
        let available = loop {
            match self.reader.fill_buf() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        // serde's streaming reader asks for one byte at a time. Searching the
        // whole buffered pipe chunk on each read makes a multi-megabyte replay
        // quadratic in the buffer size. Inspect only the bytes requested now.
        let available = &available[..buffer.len().min(available.len())];
        let newline = available.iter().position(|byte| *byte == b'\n');
        let length = newline.unwrap_or(available.len());
        buffer[..length].copy_from_slice(&available[..length]);
        self.delimited = newline == Some(length);
        self.reader.consume(length + usize::from(self.delimited));
        Ok(length)
    }
}

/// Envelope fields share one bound. While parsing `messages`, each individual
/// message has that bound independently, so neither a giant string nor a huge
/// non-redundant tool result can evade the ordinary frame limit. Parsing into
/// Value (not IgnoredAny) also checks UTF-8, escapes and nesting in discarded
/// contents. Only one full repeated message is resident at a time.
struct Budget {
    limit: usize,
    envelope: Cell<usize>,
    message: Cell<Option<usize>>,
    exceeded: Cell<bool>,
}

impl Budget {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            envelope: Cell::new(limit),
            message: Cell::new(None),
            exceeded: Cell::new(false),
        }
    }
}

struct BudgetRead<R> {
    reader: R,
    budget: Rc<Budget>,
}

impl<R: Read> Read for BudgetRead<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let remaining = self
            .budget
            .message
            .get()
            .unwrap_or(self.budget.envelope.get());
        let allowed = buffer.len().min(remaining.saturating_add(1));
        let length = self.reader.read(&mut buffer[..allowed])?;
        if length > remaining {
            self.budget.exceeded.set(true);
            return Err(io::Error::other("native frame byte limit exceeded"));
        }
        if self.budget.message.get().is_some() {
            self.budget.message.set(Some(remaining - length));
        } else {
            self.budget.envelope.set(remaining - length);
        }
        Ok(length)
    }
}

struct Aggregate(Rc<Budget>);

impl<'de> DeserializeSeed<'de> for Aggregate {
    type Value = Option<Value>;

    fn deserialize<D: de::Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        decoder.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Aggregate {
    type Value = Option<Value>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a Pi agent_end object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Self::Value, A::Error> {
        let mut kind = None;
        let mut messages = None;
        let mut retry = None;
        while let Some(key) = fields.next_key::<String>()? {
            match key.as_str() {
                "type" => {
                    if kind.is_some() {
                        return Err(de::Error::duplicate_field("type"));
                    }
                    kind = Some(fields.next_value::<String>()?);
                }
                "messages" => {
                    if messages.is_some() {
                        return Err(de::Error::duplicate_field("messages"));
                    }
                    messages = Some(fields.next_value_seed(Messages(self.0.clone()))?);
                }
                "willRetry" => {
                    if retry.is_some() {
                        return Err(de::Error::duplicate_field("willRetry"));
                    }
                    retry = Some(fields.next_value::<bool>()?);
                }
                _ => {
                    // Future metadata is still completely validated and
                    // charged to the bounded envelope, never copied out.
                    fields.next_value::<Value>()?;
                }
            }
        }
        if kind.as_deref() != Some("agent_end") {
            return Ok(None);
        }
        let messages = messages.ok_or_else(|| de::Error::missing_field("messages"))?;
        let mut projected = json!({"type":"agent_end","messages":messages});
        if let Some(retry) = retry {
            projected["willRetry"] = json!(retry);
        }
        Ok(Some(projected))
    }
}

struct Messages(Rc<Budget>);

impl<'de> DeserializeSeed<'de> for Messages {
    type Value = Vec<Value>;

    fn deserialize<D: de::Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        decoder.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Messages {
    type Value = Vec<Value>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the repeated messages of a Pi run")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut last = None;
        loop {
            self.0.message.set(Some(self.0.limit));
            let message = sequence.next_element::<Value>();
            self.0.message.set(None);
            let Some(mut message) = message? else {
                break;
            };
            let fields = message
                .as_object_mut()
                .ok_or_else(|| de::Error::custom("Pi messages must be objects"))?;
            let role = fields
                .get("role")
                .and_then(Value::as_str)
                .ok_or_else(|| de::Error::custom("Pi messages require a role"))?;
            if role == "assistant" {
                let mut status = Map::from_iter([("role".into(), json!("assistant"))]);
                for field in ["stopReason", "errorMessage"] {
                    if let Some(value) = fields.remove(field) {
                        status.insert(field.into(), value);
                    }
                }
                last = Some(Value::Object(status));
            }
        }
        Ok(last.into_iter().collect())
    }
}

#[cfg(test)]
#[path = "../tests/pi_framing.rs"]
mod tests;
