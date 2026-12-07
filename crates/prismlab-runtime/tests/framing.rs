use prismlab_runtime::{FrameError, NdjsonDecoder};
use serde_json::json;

#[test]
fn split_utf8_crlf_and_many_frames_are_decoded_in_order() {
    let bytes = "{\"message\":\"修订完成\"}\r\n{\"id\":2}\n".as_bytes();
    // Every possible read boundary includes splits within multibyte characters.
    for split in 0..=bytes.len() {
        let mut decoder = NdjsonDecoder::new(256).unwrap();
        let mut frames = decoder.push(&bytes[..split]);
        frames.extend(decoder.push(&bytes[split..]));
        assert_eq!(
            frames,
            vec![Ok(json!({"message":"修订完成"})), Ok(json!({"id":2}))]
        );
        assert_eq!(decoder.finish(), Ok(()));
    }
}

#[test]
fn bad_frame_does_not_hide_a_valid_prefix_or_suffix() {
    let mut decoder = NdjsonDecoder::new(64).unwrap();
    assert_eq!(
        decoder.push(b"{}\nnot-json\n[]\n\xff\n\n{\"ok\":true}\n"),
        vec![
            Ok(json!({})),
            Err(FrameError::InvalidJson),
            Err(FrameError::ExpectedObject),
            Err(FrameError::InvalidUtf8),
            Err(FrameError::InvalidJson),
            Ok(json!({"ok":true})),
        ]
    );
    assert_eq!(decoder.finish(), Ok(()));
}

#[test]
fn oversize_frame_is_reported_once_without_retaining_its_tail() {
    let mut decoder = NdjsonDecoder::new(2).unwrap();
    assert_eq!(
        decoder.push(b"{}\n123"),
        vec![Ok(json!({})), Err(FrameError::TooLarge)]
    );
    assert!(decoder.push(&vec![b'x'; 100_000]).is_empty());
    assert!(format!("{decoder:?}").contains("buffered_bytes: 0"));
    assert_eq!(decoder.push(b"\n{}\n"), vec![Ok(json!({}))]);
    assert_eq!(decoder.finish(), Ok(()));
    let mut partial = NdjsonDecoder::new(1).unwrap();
    assert_eq!(partial.push(b"{}"), vec![Err(FrameError::TooLarge)]);
    assert_eq!(partial.finish(), Ok(()));
}

#[test]
fn eof_does_not_turn_an_unterminated_object_into_a_delivery() {
    assert_eq!(NdjsonDecoder::new(0).unwrap_err(), FrameError::ZeroLimit);
    let mut decoder = NdjsonDecoder::new(100).unwrap();
    assert!(decoder.push(b"{\"secret\":\"private-content\"}").is_empty());
    assert!(!format!("{decoder:?}").contains("private-content"));
    assert_eq!(decoder.finish(), Err(FrameError::TruncatedFrame));
    assert_eq!(decoder.finish(), Ok(()));
    assert_eq!(decoder.push(b"{}\n"), vec![Err(FrameError::Closed)]);
}

#[test]
fn frame_errors_are_safe_and_actionable() {
    let errors = [
        FrameError::ZeroLimit,
        FrameError::TooLarge,
        FrameError::InvalidUtf8,
        FrameError::InvalidJson,
        FrameError::ExpectedObject,
        FrameError::TruncatedFrame,
        FrameError::Closed,
    ];
    for error in errors {
        let as_error: &dyn std::error::Error = &error;
        assert!(!as_error.to_string().is_empty());
        assert!(as_error.source().is_none());
    }
}
