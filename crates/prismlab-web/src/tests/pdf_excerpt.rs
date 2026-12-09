use super::*;
use prismlab_application::{EvidenceLocation, MaterialRef, PdfEvidenceBbox, PdfTextStatus};

#[cfg(target_os = "macos")]
#[test]
fn macos_pdf_memory_guard_rejects_excess_and_incomplete_samples() {
    let reading = |state, memory_bytes| ProcessResourceReading {
        source: "macos_process_group_ps",
        state,
        observed_at_ms: Some(1),
        cpu_percent: None,
        memory_bytes,
        sample_interval_ms: None,
        process_count: 1,
        uncertain_process_count: 0,
        list_truncated: false,
        processes: Vec::new(),
    };

    assert_eq!(
        check_macos_memory_limit(
            &reading(ProcessResourceState::Observed, Some(512 * 1024 * 1024)),
            512 * 1024 * 1024,
        ),
        Ok(())
    );
    assert_eq!(
        check_macos_memory_limit(
            &reading(ProcessResourceState::Observed, Some(513 * 1024 * 1024)),
            512 * 1024 * 1024,
        ),
        Err(PdfEvidenceError::MemoryLimit)
    );
    assert_eq!(
        check_macos_memory_limit(
            &reading(ProcessResourceState::Partial, None),
            512 * 1024 * 1024
        ),
        Err(PdfEvidenceError::LimitsUnavailable)
    );
    assert_eq!(
        check_macos_memory_limit(
            &reading(ProcessResourceState::NotObserved, None),
            512 * 1024 * 1024
        ),
        Err(PdfEvidenceError::LimitsUnavailable)
    );
    assert_eq!(
        check_macos_memory_limit(
            &reading(ProcessResourceState::Ended, None),
            512 * 1024 * 1024
        ),
        Ok(())
    );
}

fn page(text: &str) -> VerifiedPage {
    VerifiedPage {
        owner: MaterialEvidenceOwner {
            project_id: "p".into(),
            conversation_id: "c".into(),
        },
        material: MaterialRef {
            material_id: "pdf".into(),
            version: "2".into(),
        },
        digest: digest(b"source-pdf"),
        page: 2,
        total_pages: 3,
        text: text.into(),
    }
}

#[test]
fn pdf_excerpt_preserves_unicode_and_distinguishes_source_from_derived_text() {
    let text = "甲🧪é\r\n".repeat(1600);
    let first = excerpt::make_excerpt(
        page(&text),
        PdfExcerptRequest {
            page: 2,
            cursor: None,
        },
    )
    .unwrap();
    assert_eq!(first.text.chars().count(), 4000);
    assert!(text.starts_with(&first.text));
    assert_eq!(first.page, 2);
    assert_eq!(first.total_pages, 3);
    assert_eq!(first.reference.content_digest, digest(b"source-pdf"));
    let EvidenceLocation::PdfPageText {
        text_digest,
        start_byte,
        end_byte,
        ..
    } = &first.reference.location
    else {
        panic!()
    };
    assert_eq!(*text_digest, digest(text.as_bytes()));
    assert_eq!(start_byte, "0");
    assert_eq!(end_byte, &first.text.len().to_string());
    assert_eq!(
        excerpt::resolve(page(&text), first.reference.clone()).unwrap(),
        first.text
    );
    let next = excerpt::make_excerpt(
        page(&text),
        PdfExcerptRequest {
            page: 2,
            cursor: first.next_cursor,
        },
    )
    .unwrap();
    assert_eq!(first.text + &next.text, text);
    assert!(next.next_cursor.is_none());
}

#[test]
fn pdf_cursor_rejects_other_source_page_parser_and_non_boundary_positions() {
    let text = "🧪".repeat(4100);
    let original = excerpt::make_excerpt(
        page(&text),
        PdfExcerptRequest {
            page: 2,
            cursor: None,
        },
    )
    .unwrap()
    .next_cursor
    .unwrap();
    let mut changes = Vec::new();
    let mut changed = original.clone();
    changed.page = 1;
    changes.push(changed);
    let mut changed = original.clone();
    changed.owner.conversation_id = "other".into();
    changes.push(changed);
    let mut changed = original.clone();
    changed.content_digest = digest(b"changed");
    changes.push(changed);
    let mut changed = original.clone();
    changed.text_digest = digest(b"changed");
    changes.push(changed);
    let mut changed = original.clone();
    changed.extractor_id = "other".into();
    changes.push(changed);
    let mut changed = original.clone();
    changed.configuration_id = "other".into();
    changes.push(changed);
    let mut changed = original.clone();
    changed.next_byte = "0001".into();
    changes.push(changed);
    let mut changed = original;
    changed.next_byte = "16001".into();
    changes.push(changed);
    for cursor in changes {
        assert_eq!(
            excerpt::make_excerpt(
                page(&text),
                PdfExcerptRequest {
                    page: 2,
                    cursor: Some(cursor)
                }
            ),
            Err(PdfEvidenceError::InvalidCursor)
        );
    }
}

#[test]
fn pdf_reference_validation_never_clamps_or_reuses_a_changed_derivation() {
    let original = excerpt::make_excerpt(
        page("甲🧪乙"),
        PdfExcerptRequest {
            page: 2,
            cursor: None,
        },
    )
    .unwrap()
    .reference;
    assert_eq!(
        excerpt::resolve(page("changed"), original.clone()),
        Err(PdfEvidenceError::InvalidReference)
    );
    let mut wrong = original.clone();
    wrong.owner.project_id = "another".into();
    assert_eq!(
        excerpt::resolve(page("甲🧪乙"), wrong),
        Err(PdfEvidenceError::InvalidReference)
    );
    for (start, end) in [("1", "3"), ("0", "999"), ("4", "0"), ("00", "3")] {
        let mut wrong = original.clone();
        if let EvidenceLocation::PdfPageText {
            start_byte,
            end_byte,
            ..
        } = &mut wrong.location
        {
            *start_byte = start.into();
            *end_byte = end.into();
        }
        assert_eq!(
            excerpt::resolve(page("甲🧪乙"), wrong),
            Err(PdfEvidenceError::InvalidReference)
        );
    }
    assert_eq!(
        excerpt::make_excerpt(
            page("ok"),
            PdfExcerptRequest {
                page: 1,
                cursor: None
            }
        ),
        Err(PdfEvidenceError::InvalidPage)
    );

    // A valid normalized bbox resolves cleanly (including on pages without text); invalid bboxes fail closed.
    let mut with_bbox = original.clone();
    if let EvidenceLocation::PdfPageText { bbox, .. } = &mut with_bbox.location {
        *bbox = Some(PdfEvidenceBbox::new(0.1, 0.2, 0.5, 0.3).unwrap());
    }
    assert_eq!(
        excerpt::resolve(page("甲🧪乙"), with_bbox).unwrap(),
        "甲🧪乙"
    );

    let mut chart_only = excerpt::make_excerpt(
        page(""),
        PdfExcerptRequest {
            page: 2,
            cursor: None,
        },
    )
    .unwrap()
    .reference;
    if let EvidenceLocation::PdfPageText { bbox, .. } = &mut chart_only.location {
        *bbox = Some(PdfEvidenceBbox::new(0.15, 0.25, 0.6, 0.4).unwrap());
    }
    assert_eq!(excerpt::resolve(page(""), chart_only.clone()).unwrap(), "");

    if let EvidenceLocation::PdfPageText { bbox, .. } = &mut chart_only.location {
        *bbox = Some(PdfEvidenceBbox {
            x: 0.8,
            y: 0.2,
            width: 0.5,
            height: 0.4,
        });
    }
    assert_eq!(
        excerpt::resolve(page(""), chart_only),
        Err(PdfEvidenceError::InvalidReference)
    );
}

#[test]
fn pdf_empty_text_is_an_explicit_fact_and_escaped_output_is_bounded() {
    let empty = excerpt::make_excerpt(
        page(""),
        PdfExcerptRequest {
            page: 2,
            cursor: None,
        },
    )
    .unwrap();
    assert_eq!(empty.status, PdfTextStatus::NoExtractableText);
    assert!(empty.next_cursor.is_none());
    let escaped = excerpt::make_excerpt(
        page(&"\u{0001}".repeat(6000)),
        PdfExcerptRequest {
            page: 2,
            cursor: None,
        },
    )
    .unwrap();
    assert!(serde_json::to_vec(&escaped).unwrap().len() <= 20 * 1024);
    assert!(!escaped.text.is_empty());
    assert!(escaped.next_cursor.is_some());
    assert_eq!(
        excerpt::make_excerpt(
            page(&"x".repeat(MAX_PDF_PAGE_TEXT_BYTES + 1)),
            PdfExcerptRequest {
                page: 2,
                cursor: None
            }
        ),
        Err(PdfEvidenceError::OutputLimit)
    );
}

#[test]
fn pdf_errors_and_cancellation_are_bounded_and_do_not_include_input_details() {
    let error = PdfEvidenceError::Encrypted;
    assert_eq!(error.to_string(), "pdf_encrypted");
    let cancel = PdfCancellation::default();
    assert!(!cancel.is_cancelled());
    cancel.clone().cancel();
    assert!(cancel.is_cancelled());
    let guard = CancelOnDrop(Some(PdfCancellation::default()));
    let observed = guard.0.as_ref().unwrap().clone();
    drop(guard);
    assert!(observed.is_cancelled());
}

fn peer() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("pdf_helper_peer{}", std::env::consts::EXE_SUFFIX))
}

#[test]
fn pdf_helper_wall_and_malformed_protocol_fail_closed() {
    for (mode, expected) in [
        ("duplicate", PdfEvidenceError::HelperProtocol),
        ("oversize", PdfEvidenceError::OutputLimit),
        ("malformed", PdfEvidenceError::HelperProtocol),
        ("empty-exit", PdfEvidenceError::HelperExited),
        ("bad-exit", PdfEvidenceError::HelperExited),
    ] {
        assert_eq!(
            run_process(
                &peer(),
                mode.as_bytes().to_vec(),
                vec![1],
                &PdfCancellation::default(),
                Duration::from_secs(3)
            )
            .unwrap_err(),
            expected
        );
    }
    assert_eq!(
        run_process(
            &peer(),
            b"wait".to_vec(),
            vec![1],
            &PdfCancellation::default(),
            Duration::from_millis(100)
        )
        .unwrap_err(),
        PdfEvidenceError::TimedOut
    );
    let cancel = PdfCancellation::default();
    cancel.cancel();
    assert_eq!(
        run_process(
            &peer(),
            b"wait".to_vec(),
            vec![1],
            &cancel,
            Duration::from_secs(3)
        )
        .unwrap_err(),
        PdfEvidenceError::Cancelled
    );
}

#[test]
fn pdf_helper_cancel_after_input_releases_the_owned_process() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let marker = std::env::temp_dir().join(format!(
        "prismlab-pdf-cancel-{}-{unique}",
        std::process::id()
    ));
    let cancel = PdfCancellation::default();
    let worker_cancel = cancel.clone();
    let worker_marker = marker.clone();
    let worker = std::thread::spawn(move || {
        run_process(
            &peer(),
            format!("wait:{}", worker_marker.display()).into_bytes(),
            vec![1],
            &worker_cancel,
            Duration::from_secs(5),
        )
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while !marker.exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(POLL);
    }
    cancel.cancel();
    assert_eq!(
        worker.join().unwrap().unwrap_err(),
        PdfEvidenceError::Cancelled
    );
    #[cfg(windows)]
    {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match std::fs::OpenOptions::new().write(true).open(&marker) {
                Ok(file) => {
                    drop(file);
                    break;
                }
                Err(_) => {
                    assert!(
                        Instant::now() < deadline,
                        "helper retained its exclusive handle"
                    );
                    std::thread::sleep(POLL);
                }
            }
        }
    }
    std::fs::remove_file(marker).unwrap();
}

#[tokio::test]
async fn pdf_helper_concurrency_and_dropped_future_keep_process_ownership() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "prismlab-pdf-slots-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir(&root).unwrap();
    let source = |name: &str, content: String| {
        let path = root.join(name);
        std::fs::write(&path, &content).unwrap();
        Source {
            owner: page("").owner,
            material: page("").material,
            digest: digest(content.as_bytes()),
            file: std::fs::File::open(path).unwrap(),
            length: content.len() as u64,
        }
    };
    let helper = PdfHelper::from_executable(peer());
    // Exercise the production pool path with a dedicated pool so unrelated
    // HTTP PDF tests can run concurrently in this same test process.
    let pool = Arc::new(Semaphore::new(2));
    let mut handles = Vec::new();
    let mut cancellations = Vec::new();
    let markers: Vec<_> = (0..2)
        .map(|index| root.join(format!("started-{index}")))
        .collect();
    for (index, marker) in markers.iter().enumerate() {
        let input = source(
            &format!("source-{index}"),
            format!("wait:{}", marker.display()),
        );
        let worker = helper.clone();
        let worker_pool = pool.clone();
        let cancel = PdfCancellation::default();
        cancellations.push(cancel.clone());
        handles.push(tokio::spawn(async move {
            worker.page_in_pool(input, 1, cancel, worker_pool).await
        }));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while markers.iter().any(|marker| !marker.exists()) {
        assert!(
            Instant::now() < deadline,
            "both permitted helpers should start"
        );
        tokio::time::sleep(POLL).await;
    }
    assert!(matches!(
        helper
            .page_in_pool(
                source("third", "unused".into()),
                1,
                PdfCancellation::default(),
                pool.clone(),
            )
            .await,
        Err(PdfEvidenceError::Busy)
    ));
    for (handle, cancel) in handles.into_iter().zip(&cancellations) {
        handle.abort();
        assert!(matches!(handle.await, Err(error) if error.is_cancelled()));
        assert!(cancel.is_cancelled());
    }
    // A slot is reusable only after its blocking worker has reclaimed its
    // helper. The remaining response is the peer's intentional PDF error.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = helper
            .page_in_pool(
                source("replacement", "invalid".into()),
                1,
                PdfCancellation::default(),
                pool.clone(),
            )
            .await;
        if !matches!(result, Err(PdfEvidenceError::Busy)) {
            assert!(matches!(result, Err(PdfEvidenceError::InvalidPdf)));
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(POLL).await;
    }
    #[cfg(windows)]
    for marker in &markers {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if std::fs::OpenOptions::new().write(true).open(marker).is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "abandoned helper retained a handle"
            );
            tokio::time::sleep(POLL).await;
        }
    }
    for name in [
        "source-0",
        "source-1",
        "third",
        "replacement",
        "started-0",
        "started-1",
    ] {
        std::fs::remove_file(root.join(name)).unwrap();
    }
    std::fs::remove_dir(root).unwrap();
}
