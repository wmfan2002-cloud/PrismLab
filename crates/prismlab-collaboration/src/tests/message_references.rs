use super::*;
use prismlab_application::{
    ContentDigest, EvidenceLocation, MaterialEvidenceOwner, MaterialIntegrityOrigin, MaterialRef,
    PdfEvidenceBbox,
};

fn references() -> ResolvedMessageReferences {
    ResolvedMessageReferences {
        references: MessageReferences {
            evidence_refs: vec![MaterialEvidenceRef {
                owner: MaterialEvidenceOwner {
                    project_id: "project".into(),
                    conversation_id: "conversation".into(),
                },
                material: MaterialRef {
                    material_id: "source".into(),
                    version: "1".into(),
                },
                content_digest: ContentDigest::from_sha256([1; 32]),
                integrity_origin: MaterialIntegrityOrigin::AuthoritativeInlineRecord,
                location: EvidenceLocation::TextSpan {
                    start_byte: "0".into(),
                    end_byte: "8".into(),
                },
            }],
            resource_refs: vec![],
            member_refs: vec![],
            file_refs: vec![],
        },
        excerpts: vec!["原文\r\n".into()],
    }
}

#[test]
fn reference_send_persists_one_atomic_message_decision_and_recovers_without_sources() {
    let root = std::env::temp_dir().join(crate::fresh_id("prismlab-message-ref-").unwrap());
    std::fs::create_dir(&root).unwrap();
    let path = root.join("store.sqlite");
    {
        let mut store = ConversationStore::open(&path, "project").unwrap();
        store
            .decide("configure", Some(0), &"configure", |state| {
                state.coordinator = Some(crate::Coordinator {
                    instance_id: "main".into(),
                    session_id: None,
                });
                state.authorization.native_config = true;
                state.authorization.model_calls = true;
                Ok(())
            })
            .unwrap();
        let value = references();
        store
            .send_reference_message("send", 1, "", value.clone())
            .unwrap();
        let message = store.messages(None, None, 10).unwrap().items.remove(0);
        assert_eq!(message.text, "");
        assert_eq!(store.state().unwrap().version, 2);
        assert!(
            store
                .message_reference_context(&[message])
                .unwrap()
                .contains("原文\\r\\n")
        );
        store
            .send_reference_message("send", 1, "", value.clone())
            .unwrap();
        assert_eq!(store.messages(None, None, 10).unwrap().items.len(), 1);
        assert!(matches!(
            store.send_reference_message("send", 1, "different", value.clone()),
            Err(E::IdempotencyConflict)
        ));
        assert!(matches!(
            store.send_reference_message("wrong-version", 1, "", value),
            Err(E::VersionConflict)
        ));
        assert!(
            !store
                .decision_replay("wrong-version", Some(1), &"anything")
                .unwrap()
        );
    }
    {
        let store = ConversationStore::open(&path, "project").unwrap();
        assert_eq!(
            store.message_references("send").unwrap(),
            references().references
        );
        assert!(
            store
                .reference_send_replay("send", 1, "", &references().references)
                .unwrap()
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn reference_limits_and_plain_message_compatibility_are_explicit() {
    let mut value = references();
    value.excerpts.clear();
    assert_eq!(value.validate(), Err(E::InvalidInput));
    let mut value = references();
    value
        .references
        .evidence_refs
        .push(value.references.evidence_refs[0].clone());
    value.excerpts.push("duplicate".into());
    assert_eq!(value.validate(), Err(E::InvalidInput));
    let mut value = references();
    value.excerpts[0] = "a".repeat(4001);
    assert_eq!(value.validate(), Err(E::InvalidInput));
    let mut value = references();
    value
        .references
        .resource_refs
        .push(ResourceProposal::Library {
            kind: ToolResourceKind::Mcp,
            name: "docs".into(),
            resource_id: "docs".into(),
            version: "01".into(),
        });
    assert_eq!(value.validate(), Err(E::InvalidInput));
    assert!(MessageReferences::default().is_empty());
    assert!(ResolvedMessageReferences::default().validate().is_ok());
    assert!(serde_json::from_value::<ResourceProposal>(serde_json::json!({"source":"library","kind":"mcp","name":"docs","resource_id":"docs","version":"1","secret":"not allowed"})).is_err());

    let pdf_bbox_ref = |bbox: Option<PdfEvidenceBbox>| MaterialEvidenceRef {
        owner: MaterialEvidenceOwner {
            project_id: "project".into(),
            conversation_id: "conversation".into(),
        },
        material: MaterialRef {
            material_id: "paper".into(),
            version: "1".into(),
        },
        content_digest: ContentDigest::from_sha256([2; 32]),
        integrity_origin: MaterialIntegrityOrigin::CapturedFile,
        location: EvidenceLocation::PdfPageText {
            page: 3,
            extractor_id: "pdf-extract@0.12.1+lopdf@0.42.0".into(),
            configuration_id: "prismlab-pdf-v1-strict".into(),
            text_digest: ContentDigest::from_sha256([3; 32]),
            start_byte: "0".into(),
            end_byte: "0".into(),
            bbox,
        },
    };
    let valid_pdf = ResolvedMessageReferences {
        references: MessageReferences {
            evidence_refs: vec![
                pdf_bbox_ref(Some(PdfEvidenceBbox::new(0.1, 0.2, 0.5, 0.3).unwrap())),
                pdf_bbox_ref(Some(PdfEvidenceBbox::new(0.1, 0.6, 0.4, 0.25).unwrap())),
            ],
            ..Default::default()
        },
        excerpts: vec![String::new(), String::new()],
    };
    assert!(valid_pdf.validate().is_ok());

    let invalid_pdf = MessageReferences {
        evidence_refs: vec![pdf_bbox_ref(Some(PdfEvidenceBbox {
            x: 0.7,
            y: 0.1,
            width: 0.5,
            height: 0.2,
        }))],
        ..Default::default()
    };
    assert_eq!(invalid_pdf.validate(), Err(E::InvalidInput));
}

#[test]
fn schema_eleven_upgrade_keeps_a_recoverable_image_and_old_messages() {
    let root = std::env::temp_dir().join(crate::fresh_id("prismlab-message-schema-").unwrap());
    std::fs::create_dir(&root).unwrap();
    let path = root.join("store.sqlite");
    {
        let store = ConversationStore::open(&path, "project").unwrap();
        store
            .connection
            .execute_batch(
                "DROP TABLE execution_control_records; \
                 DROP TABLE member_assignment_questions; \
                 DROP TABLE member_assignment_decisions; \
                 DROP TABLE member_assignment_sources; \
                 DROP TABLE cost_reservations; \
                 DROP TABLE run_usage_prices; \
                 DROP TABLE message_references; \
                 DELETE FROM conversation_migrations WHERE version>=12; \
                 PRAGMA user_version=11;",
            )
            .unwrap();
    }
    {
        let store = ConversationStore::open(&path, "project").unwrap();
        assert_eq!(
            store
                .connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            15
        );
        let backup: String = store
            .connection
            .query_row(
                "SELECT backup_path FROM conversation_migrations WHERE version=12",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let old = rusqlite::Connection::open(backup).unwrap();
        assert_eq!(
            old.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            11
        );
        assert!(old.prepare(V12_COLUMNS).is_err());
        store
            .connection
            .execute_batch("DROP TABLE message_references")
            .unwrap();
    }
    assert!(matches!(
        ConversationStore::open(&path, "project"),
        Err(E::CorruptStore)
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn reference_batches_preserve_the_queued_suffix_before_native_admission() {
    let root = std::env::temp_dir().join(crate::fresh_id("prismlab-message-batch-").unwrap());
    std::fs::create_dir(&root).unwrap();
    let path = root.join("store.sqlite");
    {
        let mut store = ConversationStore::open(&path, "project").unwrap();
        store
            .decide("configure", Some(0), &"configure", |state| {
                state.coordinator = Some(crate::Coordinator {
                    instance_id: "main".into(),
                    session_id: None,
                });
                state.authorization.native_config = true;
                state.authorization.model_calls = true;
                Ok(())
            })
            .unwrap();
        for n in 0..16 {
            let mut value = references();
            let template = value.references.evidence_refs[0].clone();
            value.references.evidence_refs = (1..=8)
                .map(|version| {
                    let mut r = template.clone();
                    r.material.version = version.to_string();
                    r
                })
                .collect();
            value.excerpts = vec!["汉".repeat(4000); 8];
            store
                .send_reference_message(&format!("large-{n}"), n + 1, "", value)
                .unwrap();
        }
        let pending = store.pending_direct("main").unwrap();
        assert_eq!(pending.len(), 16);
        let mut batch = pending.clone();
        store.bound_reference_batch(&mut batch).unwrap();
        assert!(!batch.is_empty());
        assert!(batch.len() < 16);
        let context = store.message_reference_context(&batch).unwrap();
        assert!(encode(&context).unwrap().len() < REFERENCE_BATCH_BYTES);
        assert_eq!(store.pending_direct("main").unwrap(), pending);
        assert_eq!(store.state().unwrap().authorization.used_turns, 0);
        let mut plain = pending.clone();
        for message in &mut plain {
            message.id = format!("plain-{}", message.id);
        }
        store.bound_reference_batch(&mut plain).unwrap();
        assert_eq!(plain.len(), 16);
    }
    std::fs::remove_dir_all(root).unwrap();
}
