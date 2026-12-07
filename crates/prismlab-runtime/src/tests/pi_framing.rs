use super::*;
use std::{collections::VecDeque, sync::mpsc};

const LIMIT: usize = 256;

fn repeated_messages() -> Vec<Value> {
    (0..12)
        .map(|index| {
            json!({"role":"toolResult","toolCallId":format!("image-{index}"),
                "content":[{"type":"image","data":"x".repeat(96)}]})
        })
        .collect()
}

fn aggregate(last: Value) -> Value {
    let mut messages = repeated_messages();
    messages.push(last);
    json!({"type":"agent_end","messages":messages,"willRetry":false})
}

fn frame(bytes: &[u8], limit: usize) -> Result<Value, FrameError> {
    read_frame(&mut Cursor::new(bytes), limit)
        .unwrap()
        .expect("one input frame")
}

fn encoded(value: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).unwrap();
    bytes.push(b'\n');
    bytes
}

#[test]
fn small_frames_and_lf_semantics_match_the_generic_decoder() {
    let bytes = "{\"text\":\"修订\\n\\\"\\\\\u{2028}\u{2029}\"}\r\nnot-json\n[]\n\n{\"ok\":true}\n"
        .as_bytes();
    let mut generic = crate::NdjsonDecoder::new(LIMIT).unwrap();
    let expected = generic.push(bytes);
    let mut reader = BufReader::with_capacity(1, Cursor::new(bytes));
    let mut actual = Vec::new();
    while let Some(value) = read_frame(&mut reader, LIMIT).unwrap() {
        actual.push(value);
    }
    assert_eq!(actual, expected);
    assert_eq!(frame(b"\xff\n", LIMIT), Err(FrameError::InvalidUtf8));
    assert_eq!(frame(b"{}", LIMIT), Err(FrameError::TruncatedFrame));
    assert_eq!(frame(b"{}\n", 2), Ok(json!({})));
    assert_eq!(frame(b"{}\r\n", 2), Err(FrameError::TooLarge));
}

#[test]
fn oversized_aggregate_projects_only_the_last_assistant_status() {
    let mut messages = repeated_messages();
    messages.insert(
        0,
        json!({"role":"assistant","stopReason":"error","errorMessage":"old"}),
    );
    messages.push(json!({"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"final"}],"usage":{"totalTokens":11}}));
    messages.push(json!({"role":"toolResult","content":[]}));
    let value =
        json!({"messages":messages,"type":"agent_end","willRetry":true,"future":{"ok":true}});
    let bytes = encoded(&value);
    assert!(bytes.len() > LIMIT);
    assert_eq!(
        frame(&bytes, LIMIT),
        Ok(
            json!({"type":"agent_end","messages":[{"role":"assistant","stopReason":"stop"}],"willRetry":true})
        )
    );
    // The ordinary decoder does not gain this exception for other runtimes.
    let mut generic = crate::NdjsonDecoder::new(LIMIT).unwrap();
    assert_eq!(generic.push(&bytes), vec![Err(FrameError::TooLarge)]);
}

#[test]
fn last_assistant_errors_and_missing_stop_are_not_replaced_with_success() {
    for last in [
        json!({"role":"assistant","stopReason":"error","errorMessage":"upstream failed"}),
        json!({"role":"assistant","stopReason":"aborted"}),
        json!({"role":"assistant","stopReason":"length"}),
        json!({"role":"assistant"}),
        json!({"role":"assistant","stopReason":false}),
    ] {
        assert_eq!(
            frame(&encoded(&aggregate(last.clone())), LIMIT),
            Ok(json!({
                "type":"agent_end","messages":[last],"willRetry":false
            }))
        );
    }
    let no_assistant = json!({"type":"agent_end","messages":repeated_messages()});
    assert_eq!(
        frame(&encoded(&no_assistant), LIMIT),
        Ok(json!({"type":"agent_end","messages":[]}))
    );
}

struct SplitReader<'a> {
    chunks: VecDeque<&'a [u8]>,
}

impl Read for SplitReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while let Some(chunk) = self.chunks.front_mut() {
            if chunk.is_empty() {
                self.chunks.pop_front();
                continue;
            }
            let length = buffer.len().min(chunk.len());
            buffer[..length].copy_from_slice(&chunk[..length]);
            *chunk = &chunk[length..];
            return Ok(length);
        }
        Ok(0)
    }
}

#[test]
fn every_read_boundary_preserves_unicode_escapes_and_the_next_frame() {
    let last = json!({"role":"assistant","stopReason":"error","errorMessage":"修订\n\"\\\u{2028}\u{2029}"});
    let mut bytes = encoded(&aggregate(last.clone()));
    bytes.extend_from_slice(b"{\"type\":\"agent_settled\",\"aborted\":false}\n");
    let expected = json!({"type":"agent_end","messages":[last],"willRetry":false});
    for split in 0..=bytes.len() {
        let input = SplitReader {
            chunks: [&bytes[..split], &bytes[split..]].into(),
        };
        let mut reader = BufReader::with_capacity(17, input);
        assert_eq!(
            read_frame(&mut reader, LIMIT).unwrap(),
            Some(Ok(expected.clone())),
            "split {split}"
        );
        assert_eq!(
            read_frame(&mut reader, LIMIT).unwrap(),
            Some(Ok(json!({"type":"agent_settled","aborted":false})))
        );
        assert_eq!(read_frame(&mut reader, LIMIT).unwrap(), None);
    }
}

#[test]
fn individual_messages_and_combined_envelope_fields_remain_bounded() {
    for value in [
        json!({"type":"message_end","message":{"role":"assistant","text":"x".repeat(512)}}),
        aggregate(json!({"role":"toolResult","content":"x".repeat(512)})),
        json!({"type":"agent_end","messages":repeated_messages(),"extra":"x".repeat(512)}),
        json!({"type":"agent_end","messages":repeated_messages(),"extra1":"x".repeat(150),"extra2":"x".repeat(150)}),
        json!({"type":"future_event","messages":repeated_messages()}),
    ] {
        assert_eq!(frame(&encoded(&value), LIMIT), Err(FrameError::TooLarge));
    }
}

#[test]
fn malformed_redundant_content_and_envelope_are_fully_validated() {
    let messages = serde_json::to_string(&repeated_messages()).unwrap();
    for suffix in [
        r#",{"role":"toolResult","content":"bad\q"}]}"#,
        r#",{"role":"toolResult","content":"\uD800"}]}"#,
        r#",{"role":"toolResult","content":NaN}]}"#,
        r#",{"role":"toolResult","content":[]}],"willRetry":"false"}"#,
        r#",false]}"#,
        r#",{"content":[]}]}"#,
        r#",{"role":7}]}"#,
        r#"],"type":"agent_end"}"#,
        r#"],"messages":[]}"#,
        r#"],"willRetry":false,"willRetry":true}"#,
        r#"]} {}"#,
    ] {
        let input = format!(
            "{{\"type\":\"agent_end\",\"messages\":{}{}\n",
            &messages[..messages.len() - 1],
            suffix
        );
        assert_eq!(
            frame(input.as_bytes(), LIMIT),
            Err(FrameError::InvalidJson),
            "{suffix}"
        );
    }
    let mut invalid_utf8 = format!(
        "{{\"type\":\"agent_end\",\"messages\":{},{{\"role\":\"toolResult\",\"content\":\"",
        &messages[..messages.len() - 1]
    )
    .into_bytes();
    invalid_utf8.extend_from_slice(b"\xff\"}]}\n");
    assert_eq!(frame(&invalid_utf8, LIMIT), Err(FrameError::InvalidJson));
}

#[test]
fn discarded_unknown_metadata_cannot_hide_invalid_json() {
    let value = aggregate(json!({"role":"assistant","stopReason":"stop"}));
    let text = value.to_string();
    let input = format!("{},\"future\":\"\\uD800\"}}\n", &text[..text.len() - 1]);
    assert_eq!(frame(input.as_bytes(), LIMIT), Err(FrameError::InvalidJson));
    let nesting = format!("{}0{}", "[".repeat(130), "]".repeat(130));
    let mut value = value.to_string();
    value.pop();
    let input = format!("{value},\"future\":{nesting}}}\n");
    assert!(frame(input.as_bytes(), 512).is_err());
}

#[test]
fn rejected_line_does_not_consume_a_following_valid_frame() {
    let mut bytes = encoded(&aggregate(json!({"role":7})));
    bytes.extend_from_slice(b"{\"next\":true}\n");
    let mut reader = BufReader::with_capacity(13, Cursor::new(bytes));
    assert_eq!(
        read_frame(&mut reader, LIMIT).unwrap(),
        Some(Err(FrameError::InvalidJson))
    );
    assert_eq!(
        read_frame(&mut reader, LIMIT).unwrap(),
        Some(Ok(json!({"next":true})))
    );
    assert_eq!(read_frame(&mut reader, LIMIT).unwrap(), None);
}

#[test]
fn complete_json_without_physical_lf_never_becomes_a_frame() {
    let bytes = encoded(&aggregate(json!({"role":"assistant","stopReason":"stop"})));
    for end in [LIMIT + 1, bytes.len() - 2, bytes.len() - 1] {
        assert_eq!(frame(&bytes[..end], LIMIT), Err(FrameError::TruncatedFrame));
    }
}

struct FailingReader {
    remaining: Cursor<Vec<u8>>,
    interrupted: bool,
}

impl Read for FailingReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.interrupted {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        let length = self.remaining.read(buffer)?;
        if length == 0 {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(length)
        }
    }
}

#[test]
fn io_errors_are_reported_without_raw_frame_contents() {
    let bytes = encoded(&aggregate(json!({"role":"assistant","stopReason":"stop"})));
    for end in [1, LIMIT + 10] {
        let (sender, receiver) = mpsc::sync_channel(4);
        read_stream(
            FailingReader {
                remaining: Cursor::new(bytes[..end].to_vec()),
                interrupted: false,
            },
            LIMIT,
            sender,
        );
        assert_eq!(
            receiver.into_iter().collect::<Vec<_>>(),
            vec![
                TransportEvent::ReadError {
                    stream: Stream::Stdout,
                    kind: io::ErrorKind::BrokenPipe
                },
                TransportEvent::StreamClosed(Stream::Stdout),
            ]
        );
    }
}

#[test]
fn stream_emits_projected_and_ordinary_frames_in_order_and_honors_receiver_drop() {
    let value = aggregate(json!({"role":"assistant","stopReason":"stop"}));
    let mut bytes = encoded(&value);
    bytes.extend_from_slice(b"{}\n");
    let (sender, receiver) = mpsc::sync_channel(4);
    read_stream(Cursor::new(bytes.clone()), LIMIT, sender);
    assert_eq!(
        receiver.into_iter().collect::<Vec<_>>(),
        vec![
            TransportEvent::Stdout(
                json!({"type":"agent_end","messages":[{"role":"assistant","stopReason":"stop"}],"willRetry":false})
            ),
            TransportEvent::Stdout(json!({})),
            TransportEvent::StreamClosed(Stream::Stdout),
        ]
    );
    let (sender, receiver) = mpsc::sync_channel(1);
    drop(receiver);
    read_stream(Cursor::new(bytes), LIMIT, sender);
}
