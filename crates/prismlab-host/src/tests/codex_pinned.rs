use super::*;

#[test]
fn pinned_written_facts_are_deduplicated_bounded_and_unknown_writes_are_not_counted() {
    let (mut state, _) = CodexState::start().unwrap();
    state.set_pinned(Some(PreparedResources {
        manifest: prismlab_application::FrozenToolSet {
            snapshot_id: "slot".into(),
            capture_id: "capture".into(),
            scope: prismlab_application::ToolResourceScope {
                project_id: "project".into(),
                conversation_id: "conversation".into(),
            },
            resources: vec![],
        },
        root: std::path::PathBuf::new(),
        skills: vec![],
        mcp_servers: vec![],
        secrets: vec![],
    }));
    state.pinned.as_mut().unwrap().inputs.push(SkillInput {
        name: "review".into(),
        path: "/private/SKILL.md".into(),
    });
    state.pinned_written(Some("not-written"), &WriteOutcome::NotWritten);
    state.pinned_written(
        Some("unknown"),
        &WriteOutcome::Indeterminate {
            bytes_confirmed: 4,
            kind: std::io::ErrorKind::BrokenPipe,
        },
    );
    for index in 0..256 {
        state.pinned_written(
            Some(&format!("turn-{index}")),
            &WriteOutcome::Written { bytes: 10 },
        );
    }
    state.pinned_written(Some("turn-0"), &WriteOutcome::Written { bytes: 10 });
    assert!(!state.pinned_report().unwrap().input_written_turns_truncated);
    state.pinned_written(Some("turn-256"), &WriteOutcome::Written { bytes: 10 });
    let report = state.pinned_report().unwrap();
    assert_eq!(report.input_written_turns.len(), 256);
    assert!(report.input_written_turns_truncated);
    assert_eq!(report.full_skill_content_loaded, None);
}
