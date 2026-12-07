use super::*;
use prismlab_application::{MaterialAuthor, MaterialContentView, MaterialView};

fn owner() -> MaterialEvidenceOwner {
    MaterialEvidenceOwner {
        project_id: "project".into(),
        conversation_id: "default".into(),
    }
}

fn inline(text: &str) -> MaterialBytes {
    MaterialBytes {
        view: MaterialView {
            material_id: "source".into(),
            version: "1".into(),
            latest_version: "1".into(),
            title: "Source".into(),
            category: "evidence".into(),
            tags: vec![],
            kind: "markdown".into(),
            change_note: "Original bytes".into(),
            author: MaterialAuthor {
                role: "user".into(),
                instance_id: None,
            },
            origin: None,
            inputs: vec![],
            created_at_ms: "1".into(),
            shared_source: None,
            content: MaterialContentView {
                media_type: "text/markdown".into(),
                byte_length: text.len().to_string(),
                file_name: None,
                source_path: None,
                external_url: None,
                preview: "text".into(),
                text: Some(text.into()),
            },
        },
        file: None,
        text: Some(text.as_bytes().to_vec()),
        expected_digest: Some(material_integrity::digest(text.as_bytes())),
    }
}

fn request(start: u32, end: Option<u32>, cursor: Option<TextExcerptCursor>) -> TextExcerptRequest {
    TextExcerptRequest {
        range: TextLineRange {
            start_line: start,
            end_line: end,
        },
        cursor,
    }
}

fn check_span(source: &str, result: &TextExcerpt) {
    let EvidenceLocation::TextSpan {
        start_byte,
        end_byte,
    } = &result.reference.location
    else {
        panic!("expected a text reference");
    };
    let start: usize = start_byte.parse().unwrap();
    let end: usize = end_byte.parse().unwrap();
    assert!(end > start);
    assert_eq!(&source.as_bytes()[start..end], result.text.as_bytes());
    assert_eq!(
        result.reference.content_digest,
        material_integrity::digest(source.as_bytes())
    );
    assert!(result.text.chars().count() <= MAX_EXCERPT_SCALARS);
    assert!(result.end_line - result.start_line < MAX_EXCERPT_LINES);
}

#[test]
fn evidence_line_syntax_preserves_terminators_bom_and_unicode() {
    assert_eq!(
        material_text_excerpt(owner(), inline(""), request(1, None, None)),
        Err(MaterialExcerptError::InvalidRange)
    );
    for (text, lines) in [
        ("\n", 1),
        ("a\n", 1),
        ("a\n\n", 2),
        ("\r\n", 1),
        ("a\rb", 1),
        ("\u{feff}标题\r\n🧪", 2),
        ("a\u{2028}b\u{2029}c", 1),
        ("a\nlast", 2),
    ] {
        let result = material_text_excerpt(owner(), inline(text), request(1, None, None)).unwrap();
        assert_eq!(result.text, text);
        assert_eq!(result.total_lines, lines);
        assert!(result.next_cursor.is_none());
        check_span(text, &result);
    }
    let text = "head\r\n第二行\nlast";
    let result = material_text_excerpt(owner(), inline(text), request(2, Some(2), None)).unwrap();
    assert_eq!(result.text, "第二行\n");
    assert_eq!((result.start_line, result.end_line), (2, 2));
    check_span(text, &result);
}

#[test]
fn evidence_ranges_are_rejected_instead_of_clamped() {
    for (start, end) in [
        (0, None),
        (2, Some(1)),
        (1, Some(0)),
        (1, Some(3)),
        (3, None),
    ] {
        assert_eq!(
            material_text_excerpt(owner(), inline("a\nb"), request(start, end, None)),
            Err(MaterialExcerptError::InvalidRange)
        );
    }
}

#[test]
fn evidence_long_line_continuation_covers_each_original_byte_once() {
    let text = format!(
        "{}\r\n{}\r\nlast\n",
        "a".repeat(3_999),
        "汉🧪".repeat(5_000)
    );
    let mut cursor = None;
    let mut joined = String::new();
    let mut pages = 0;
    loop {
        pages += 1;
        assert!(pages < 20);
        let result =
            material_text_excerpt(owner(), inline(&text), request(1, None, cursor)).unwrap();
        check_span(&text, &result);
        if pages == 1 {
            assert_eq!(result.text, "a".repeat(3_999));
            assert_eq!(result.next_cursor.as_ref().unwrap().next_byte, "3999");
        }
        if let Some(next) = &result.next_cursor {
            let next: usize = next.next_byte.parse().unwrap();
            assert!(next > joined.len());
            assert!(!(text.as_bytes()[next - 1] == b'\r' && text.as_bytes()[next] == b'\n'));
        }
        joined.push_str(&result.text);
        cursor = result.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(pages >= 4);
    assert_eq!(joined, text);
}

#[test]
fn evidence_newline_dense_limit_has_no_per_line_collection() {
    let text = "\n".repeat(MAX_EXCERPT_SOURCE_BYTES);
    let result = material_text_excerpt(owner(), inline(&text), request(1, None, None)).unwrap();
    assert_eq!(result.text, "\n".repeat(MAX_EXCERPT_LINES as usize));
    assert_eq!(result.total_lines as usize, MAX_EXCERPT_SOURCE_BYTES);
    assert_eq!(result.next_cursor.unwrap().next_byte, "200");
}

#[test]
fn evidence_cursor_identity_range_and_offsets_are_not_repaired() {
    let text = format!("{}\r\nlast\n", "🧪".repeat(5_000));
    let cursor = material_text_excerpt(owner(), inline(&text), request(1, None, None))
        .unwrap()
        .next_cursor
        .unwrap();
    let mut invalid = Vec::new();
    let mut bad = cursor.clone();
    bad.owner.conversation_id = "other".into();
    invalid.push(bad);
    let mut bad = cursor.clone();
    bad.material.material_id = "other".into();
    invalid.push(bad);
    let mut bad = cursor.clone();
    bad.material.version = "2".into();
    invalid.push(bad);
    let mut bad = cursor.clone();
    bad.content_digest = material_integrity::digest(b"other");
    invalid.push(bad);
    let mut bad = cursor.clone();
    bad.range.end_line = Some(1);
    invalid.push(bad);
    for offset in [
        "-1",
        "01",
        "18446744073709551616",
        "16001",
        "20001",
        "99999999",
    ] {
        let mut bad = cursor.clone();
        bad.next_byte = offset.into();
        invalid.push(bad);
    }
    let mut bad = cursor.clone();
    bad.next_byte = text.len().to_string();
    invalid.push(bad);
    for bad in invalid {
        assert_eq!(
            material_text_excerpt(owner(), inline(&text), request(1, None, Some(bad))),
            Err(MaterialExcerptError::InvalidCursor)
        );
    }
}

#[test]
fn evidence_complete_source_and_reference_are_checked_before_small_range() {
    let mut source = inline("first\nlast");
    source.expected_digest = None;
    assert_eq!(
        material_text_excerpt(owner(), source, request(1, Some(1), None)),
        Err(MaterialExcerptError::DigestUnavailable)
    );
    let mut source = inline("first\nlast");
    source.text = Some(b"first\nlost".to_vec());
    assert_eq!(
        material_text_excerpt(owner(), source, request(1, Some(1), None)),
        Err(MaterialExcerptError::SourceChanged)
    );
    let mut source = inline("first\nlast");
    source.expected_digest = Some(material_integrity::digest(b"not the source"));
    assert_eq!(
        material_text_excerpt(owner(), source, request(1, Some(1), None)),
        Err(MaterialExcerptError::SourceChanged)
    );
    let mut source = inline("text");
    source.view.version = "01".into();
    assert_eq!(
        material_text_excerpt(owner(), source, request(1, None, None)),
        Err(MaterialExcerptError::InvalidReference)
    );
    let mut source = inline("text");
    source.view.material_id = "invalid id".into();
    assert_eq!(
        material_text_excerpt(owner(), source, request(1, None, None)),
        Err(MaterialExcerptError::InvalidReference)
    );
    assert_eq!(
        material_text_excerpt(owner(), inline("text\0hidden"), request(1, None, None)),
        Err(MaterialExcerptError::NotText)
    );
    assert_eq!(
        material_text_excerpt(
            owner(),
            inline(&"a".repeat(MAX_EXCERPT_SOURCE_BYTES + 1)),
            request(1, Some(1), None)
        ),
        Err(MaterialExcerptError::SourceTooLarge)
    );
}

#[test]
fn evidence_actual_read_limit_does_not_trust_a_small_metadata_hint() {
    let bytes = vec![b'a'; MAX_EXCERPT_SOURCE_BYTES + 1];
    assert_eq!(
        read_bounded(bytes.as_slice(), 1),
        Err(MaterialExcerptError::SourceTooLarge)
    );
    assert_eq!(
        read_bounded(&bytes[..MAX_EXCERPT_SOURCE_BYTES], 1)
            .unwrap()
            .len(),
        MAX_EXCERPT_SOURCE_BYTES
    );
    assert_eq!(
        read_bounded(b"x".as_slice(), MAX_EXCERPT_SOURCE_BYTES as u64 + 1),
        Err(MaterialExcerptError::SourceTooLarge)
    );
}

#[test]
fn evidence_wire_shrinking_retains_crlf_line_labels_and_exact_continuation() {
    let text = format!("{}\r\n{}", "\u{1}".repeat(1_999), "\u{1}".repeat(2_000));
    let first = material_text_excerpt(owner(), inline(&text), request(1, None, None)).unwrap();
    assert_eq!(first.text, "\u{1}".repeat(1_999));
    assert_eq!((first.start_line, first.end_line), (1, 1));
    assert_eq!(first.next_cursor.as_ref().unwrap().next_byte, "1999");
    check_span(&text, &first);
    let second = material_text_excerpt(
        owner(),
        inline(&text),
        request(1, None, first.next_cursor.clone()),
    )
    .unwrap();
    assert!(second.text.starts_with("\r\n"));
    assert_eq!((second.start_line, second.end_line), (1, 2));
    assert!(second.next_cursor.is_none());
    check_span(&text, &second);
    assert_eq!(first.text + &second.text, text);
}

#[test]
fn evidence_max_metadata_and_text_escaping_remain_bounded_without_data_loss() {
    let text = "\u{1}".repeat(6_000);
    let mut scoped_owner = owner();
    scoped_owner.project_id = "\"".repeat(512);
    scoped_owner.conversation_id = "\\".repeat(512);
    let mut cursor = None;
    let mut combined = String::new();
    for _ in 0..20 {
        let mut source = inline(&text);
        source.view.material_id = "\"".repeat(512);
        let result =
            material_text_excerpt(scoped_owner.clone(), source, request(1, None, cursor)).unwrap();
        check_span(&text, &result);
        let envelope = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{
            "content":[{"type":"text","text":serde_json::to_string(&result).unwrap()}],
            "structuredContent":result
        }});
        assert!(serde_json::to_vec(&envelope).unwrap().len() <= MAX_EXCERPT_WIRE_BYTES);
        combined.push_str(&result.text);
        cursor = result.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(combined, text);
}

#[test]
fn evidence_high_escaping_content_fits_a_double_encoded_transport_candidate() {
    let text = "\"\\\u{1}".repeat(1_500);
    let result = material_text_excerpt(owner(), inline(&text), request(1, None, None)).unwrap();
    let envelope = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"content":[{
        "type":"text", "text":serde_json::to_string(&result).unwrap()
    }],"structuredContent":result}});
    assert!(serde_json::to_vec(&envelope).unwrap().len() <= MAX_EXCERPT_WIRE_BYTES);
    // R2 still has to enforce the bound on its real final bridge envelope.
}

#[test]
fn evidence_reference_resolves_exact_unicode_crlf_and_rejects_forged_spans() {
    let text = "标题\r\n第二行🧪\n尾行";
    let read = material_text_excerpt(owner(), inline(text), request(2, Some(2), None)).unwrap();
    assert_eq!(
        verify_material_text_reference(owner(), inline(text), &read.reference).unwrap(),
        "第二行🧪\n"
    );
    for (start, end) in [
        ("1", "6"),
        ("7", "9"),
        ("0", "999"),
        ("01", "6"),
        ("8", "8"),
    ] {
        let mut reference = read.reference.clone();
        reference.location = EvidenceLocation::TextSpan {
            start_byte: start.into(),
            end_byte: end.into(),
        };
        assert!(verify_material_text_reference(owner(), inline(text), &reference).is_err());
    }
    let mut changed = read.reference.clone();
    changed.owner.conversation_id = "other".into();
    assert_eq!(
        verify_material_text_reference(owner(), inline(text), &changed),
        Err(MaterialExcerptError::InvalidReference)
    );
    changed = read.reference.clone();
    changed.content_digest = material_integrity::digest(b"different");
    assert_eq!(
        verify_material_text_reference(owner(), inline(text), &changed),
        Err(MaterialExcerptError::InvalidReference)
    );
    changed = read.reference;
    changed.integrity_origin = MaterialIntegrityOrigin::CapturedFile;
    assert_eq!(
        verify_material_text_reference(owner(), inline(text), &changed),
        Err(MaterialExcerptError::InvalidReference)
    );
}
