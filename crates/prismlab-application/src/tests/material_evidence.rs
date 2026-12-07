use super::*;
use serde_json::json;

#[test]
fn evidence_digest_validates_persisted_values_and_has_canonical_encoding() {
    let digest = ContentDigest::from_sha256([0xab; 32]);
    assert_eq!(digest.as_str(), "ab".repeat(32));
    assert_eq!(
        serde_json::to_value(&digest).unwrap(),
        json!("ab".repeat(32))
    );
    assert_eq!(
        serde_json::from_value::<ContentDigest>(json!(digest)).unwrap(),
        digest
    );
    for value in [
        json!("0".repeat(63)),
        json!("0".repeat(65)),
        json!("AB".repeat(32)),
        json!("gg".repeat(32)),
        json!(42),
        json!({"sha256": "0".repeat(64)}),
        json!(null),
    ] {
        assert!(serde_json::from_value::<ContentDigest>(value).is_err());
    }
}

#[test]
fn pdf_evidence_bbox_is_optional_backward_compatible_and_bounds_checked() {
    let digest = ContentDigest::from_sha256([0xcd; 32]);
    let legacy = json!({
        "kind": "pdf_page_text",
        "page": 2,
        "extractor_id": "pdf-extract@0.12.1+lopdf@0.42.0",
        "configuration_id": "prismlab-pdf-v1-strict",
        "text_digest": digest.as_str(),
        "start_byte": "0",
        "end_byte": "12"
    });
    let parsed: EvidenceLocation = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(
        parsed,
        EvidenceLocation::PdfPageText {
            page: 2,
            extractor_id: "pdf-extract@0.12.1+lopdf@0.42.0".into(),
            configuration_id: "prismlab-pdf-v1-strict".into(),
            text_digest: digest.clone(),
            start_byte: "0".into(),
            end_byte: "12".into(),
            bbox: None,
        }
    );
    // Omitting None keeps serialized JSON identical to pre-bbox payloads.
    assert_eq!(serde_json::to_value(&parsed).unwrap(), legacy);

    let with_bbox = json!({
        "kind": "pdf_page_text",
        "page": 3,
        "extractor_id": "pdf-extract@0.12.1+lopdf@0.42.0",
        "configuration_id": "prismlab-pdf-v1-strict",
        "text_digest": digest.as_str(),
        "start_byte": "0",
        "end_byte": "0",
        "bbox": { "x": 0.125, "y": 0.25, "width": 0.5, "height": 0.4 }
    });
    let parsed_bbox: EvidenceLocation = serde_json::from_value(with_bbox.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed_bbox).unwrap(), with_bbox);

    // Negative zero normalizes to positive zero for deterministic equality.
    assert_eq!(
        PdfEvidenceBbox::new(-0.0, 0.0, 0.5, 0.5).unwrap(),
        PdfEvidenceBbox::new(0.0, -0.0, 0.5, 0.5).unwrap()
    );
    assert!(PdfEvidenceBbox::new(0.5, 0.5, 0.5, 0.5).is_ok());

    for invalid in [
        json!({ "x": -0.01, "y": 0.0, "width": 0.5, "height": 0.5 }),
        json!({ "x": 0.0, "y": -0.01, "width": 0.5, "height": 0.5 }),
        json!({ "x": 0.0, "y": 0.0, "width": 0.0, "height": 0.5 }),
        json!({ "x": 0.0, "y": 0.0, "width": 0.5, "height": 0.0 }),
        json!({ "x": 0.0, "y": 0.0, "width": -0.2, "height": 0.5 }),
        json!({ "x": 0.6, "y": 0.0, "width": 0.5, "height": 0.5 }),
        json!({ "x": 0.0, "y": 0.7, "width": 0.5, "height": 0.4 }),
        json!({ "x": 1.1, "y": 0.0, "width": 0.1, "height": 0.1 }),
        json!({ "x": 0.1, "y": 0.1, "width": 0.2, "height": 0.2, "extra": 1 }),
    ] {
        assert!(
            serde_json::from_value::<PdfEvidenceBbox>(invalid.clone()).is_err(),
            "expected invalid bbox to fail: {invalid}"
        );
    }
    assert!(PdfEvidenceBbox::new(f64::NAN, 0.0, 0.2, 0.2).is_err());
    assert!(PdfEvidenceBbox::new(0.0, f64::INFINITY, 0.2, 0.2).is_err());
}

#[test]
fn pdf_evidence_bbox_rejects_overhangs_and_float_degenerate_extents() {
    assert!(PdfEvidenceBbox::new(0.75, 0.0, 0.251, 0.25).is_err());
    assert!(PdfEvidenceBbox::new(0.0, 0.75, 0.25, 0.251).is_err());

    // The positive width is too small to advance the representable right edge.
    assert!(PdfEvidenceBbox::new(1.0, 0.1, f64::MIN_POSITIVE, 0.2).is_err());
    assert!(PdfEvidenceBbox::new(0.5, 0.1, 1e-20, 0.2).is_err());
    assert!(PdfEvidenceBbox::new(0.1, 1.0, 0.2, f64::MIN_POSITIVE).is_err());
    assert!(PdfEvidenceBbox::new(0.1, 0.5, 0.2, 1e-20).is_err());
}
