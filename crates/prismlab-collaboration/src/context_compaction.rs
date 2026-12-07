use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

use crate::{
    CollaborationError as E, ProjectController,
    output_spill::{
        PruneConfig, PruneEntry, PruneError, PruneReport, SpillLocator, SpillStore,
        prune_tool_outputs_before_compaction,
    },
};

pub(crate) const COMPACTION_TIMEOUT: Duration = Duration::from_secs(90);

pub(crate) fn compaction_timed_out(started_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(started_at) >= COMPACTION_TIMEOUT
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanContextAction {
    #[default]
    KeepContext,
    CompactContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingContextCompaction {
    pub approval_id: String,
    pub session_id: String,
    pub requested_at_ms: Option<u64>,
}

/// Prepared context after deterministic pruning and before any LLM summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionPreparation {
    /// `false` means deterministic pruning already met the byte target.
    pub llm_compaction_needed: bool,
    pub prune_report: PruneReport,
    pub spill_locators: Vec<SpillLocator>,
    /// The pruned context to retain or pass to summary compaction.
    pub remaining_entries: Vec<PruneEntry>,
}

/// Run deterministic output pruning first, returning the residual context for
/// LLM summarization only when the configured target remains unmet.
pub fn prepare_compaction_with_spill(
    mut entries: Vec<PruneEntry>,
    config: PruneConfig,
    spill_store: &SpillStore,
) -> Result<CompactionPreparation, PruneError> {
    let prune_report = prune_tool_outputs_before_compaction(&mut entries, config, spill_store)?;
    let llm_compaction_needed = !prune_report.target_reached;
    let spill_locators = prune_report.spills.clone();
    Ok(CompactionPreparation {
        llm_compaction_needed,
        prune_report,
        spill_locators,
        remaining_entries: entries,
    })
}

impl ProjectController {
    pub(crate) fn advance_context_compaction_timeouts(&mut self) -> Result<(), E> {
        let now = Instant::now();
        let timed_out = self
            .channels
            .iter()
            .filter_map(|(session, channel)| {
                channel
                    .compacting_approval
                    .as_ref()
                    .zip(channel.compacting_started_at)
                    .filter(|(_, started_at)| compaction_timed_out(*started_at, now))
                    .map(|(approval, _)| (session.clone(), approval.clone()))
            })
            .collect::<Vec<_>>();
        for (session, approval) in timed_out {
            if self
                .state()?
                .pending_compactions
                .get(&session)
                .is_some_and(|pending| pending.approval_id == approval.as_str())
            {
                self.settle_pending_compaction(
                    &session,
                    "failed",
                    "上下文压缩超时，已保留当前上下文。",
                )?;
            } else if let Some(channel) = self.channels.get_mut(&session) {
                channel
                    .compaction_writes
                    .retain(|_, pending_approval| pending_approval != &approval);
                if channel.compacting_approval.as_deref() == Some(approval.as_str()) {
                    channel.compacting_approval = None;
                    channel.compacting_started_at = None;
                }
            }
            if self.channels.get(&session).is_some_and(|channel| {
                channel.role == crate::MessageAuthor::Coordinator
                    && channel.turn.is_none()
                    && !channel.closed
            }) {
                let _ = self.close_channel(&session)?;
            }
        }
        Ok(())
    }

    pub(crate) fn reconcile_pending_compactions_on_open(&mut self) -> Result<(), E> {
        let sessions = self
            .state()?
            .pending_compactions
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for session in sessions {
            self.settle_pending_compaction(
                &session,
                "failed",
                "服务重启打断了待执行的上下文压缩，已保留原上下文。",
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LabState;
    use crate::output_spill::PruneEntryKind;
    use std::{fs, path::PathBuf};

    struct CompactionDirectories(PathBuf);

    impl CompactionDirectories {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "prismlab-compaction-test-{}",
                crate::fresh_id("").expect("test directory id")
            ));
            fs::create_dir_all(root.join("workspace")).expect("workspace directory");
            fs::create_dir_all(root.join("private_state")).expect("private state directory");
            Self(root)
        }

        fn store(&self) -> SpillStore {
            SpillStore::new(
                self.0.join("private_state"),
                self.0.join("workspace"),
                crate::output_spill::SpillLimits {
                    max_spill_bytes: 8 * 1024,
                    max_retained_bytes: 32 * 1024,
                    max_retained_entries: 8,
                    preview_bytes: 8,
                },
            )
            .expect("spill store opens")
        }
    }

    impl Drop for CompactionDirectories {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn context_entries(old_output: String, latest_assistant: String) -> Vec<PruneEntry> {
        vec![
            PruneEntry {
                turn_index: 1,
                kind: PruneEntryKind::ToolCall {
                    call_id: "tool-1".to_owned(),
                },
                content: "search".to_owned(),
            },
            PruneEntry {
                turn_index: 1,
                kind: PruneEntryKind::ToolResult {
                    call_id: "tool-1".to_owned(),
                },
                content: old_output,
            },
            PruneEntry {
                turn_index: 2,
                kind: PruneEntryKind::User,
                content: "Continue".to_owned(),
            },
            PruneEntry {
                turn_index: 2,
                kind: PruneEntryKind::Assistant,
                content: latest_assistant,
            },
        ]
    }

    #[test]
    fn context_action_uses_the_locked_snake_case_wire_values() {
        assert_eq!(
            serde_json::to_value(PlanContextAction::KeepContext).unwrap(),
            serde_json::json!("keep_context")
        );
        assert_eq!(
            serde_json::to_value(PlanContextAction::CompactContext).unwrap(),
            serde_json::json!("compact_context")
        );
        assert_eq!(PlanContextAction::default(), PlanContextAction::KeepContext);
    }

    #[test]
    fn old_lab_state_without_pending_compactions_deserializes_as_empty() {
        let mut state = serde_json::to_value(LabState::new("project".into())).unwrap();
        state.as_object_mut().unwrap().remove("pending_compactions");
        let restored: LabState = serde_json::from_value(state).unwrap();
        assert!(restored.pending_compactions.is_empty());
    }

    #[test]
    fn deterministic_pruning_can_skip_llm_summary_when_target_is_met() {
        let directories = CompactionDirectories::new();
        let store = directories.store();
        let result = prepare_compaction_with_spill(
            context_entries(
                "verbose tool output ".repeat(200),
                "Short conclusion".to_owned(),
            ),
            PruneConfig {
                target_context_bytes: 512,
                preserve_recent_turns: 1,
            },
            &store,
        )
        .expect("deterministic prune completes");

        assert!(!result.llm_compaction_needed);
        assert!(result.prune_report.target_reached);
        assert_eq!(result.prune_report.pruned_entries, 1);
        assert_eq!(result.spill_locators.len(), 1);
        assert_eq!(
            store.read(&result.spill_locators[0]).unwrap(),
            b"verbose tool output ".repeat(200)
        );
        assert!(
            result.remaining_entries[1]
                .content
                .contains("Tool output spilled")
        );
    }

    #[test]
    fn llm_summary_remains_needed_when_unprunable_recent_context_exceeds_target() {
        let directories = CompactionDirectories::new();
        let store = directories.store();
        let entries = context_entries(
            "older tool output ".repeat(200),
            "Important current exchange. ".repeat(100),
        );
        let bytes_before = entries
            .iter()
            .map(|entry| entry.content.len() as u64)
            .sum::<u64>();
        let result = prepare_compaction_with_spill(
            entries,
            PruneConfig {
                target_context_bytes: 100,
                preserve_recent_turns: 1,
            },
            &store,
        )
        .expect("deterministic prune completes");
        let bytes_after = result
            .remaining_entries
            .iter()
            .map(|entry| entry.content.len() as u64)
            .sum::<u64>();

        assert!(result.llm_compaction_needed);
        assert!(!result.prune_report.target_reached);
        assert_eq!(result.prune_report.pruned_entries, 1);
        assert_eq!(result.prune_report.bytes_saved, bytes_before - bytes_after);
        assert!(result.prune_report.bytes_saved > 0);
        assert_eq!(result.spill_locators.len(), 1);
        assert!(
            result.remaining_entries[1]
                .content
                .contains("Tool output spilled")
        );
    }

    #[test]
    fn successful_write_receipt_does_not_end_or_restart_compaction_flight() {
        let now = Instant::now();
        let mut channel = crate::ActiveChannel::new(
            Box::new(CompactionTestChannel),
            crate::ChannelContext {
                project: crate::ProjectRegistration {
                    project_id: "project".into(),
                    name: "Test".into(),
                    workspace: "work".into(),
                    private_state: "private".into(),
                },
                instance: crate::AgentInstance {
                    instance_id: "coordinator".into(),
                    version: 0,
                    label: "Coordinator".into(),
                    runtime: crate::AgentRuntime::Claude,
                    model: None,
                    role_description: None,
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    profile: None,
                },
                session_id: "session".into(),
                attempt_id: "attempt".into(),
                private_state: "private".into(),
                resume_native: None,
                bridge_url: String::new(),
                bridge_token: String::new(),
                mode: crate::ControlMode::Automatic,
                summary_only: false,
                runtime_version: "test".into(),
                restricted_builtin_tools: None,
                frozen_tools: None,
                launch: crate::LaunchObservation::default(),
            },
            crate::MessageAuthor::Coordinator,
            None,
        );
        channel.compacting_approval = Some("approval".into());
        channel.compacting_started_at = Some(now);
        channel.compaction_writes.insert(41, "approval".into());
        channel.control_writes.insert(42);

        assert_eq!(
            channel.compaction_writes.remove(&41).as_deref(),
            Some("approval")
        );
        assert_eq!(channel.compacting_approval.as_deref(), Some("approval"));
        assert_eq!(channel.compacting_started_at, Some(now));
        assert!(channel.control_writes.contains(&42));
        assert!(!compaction_timed_out(
            now,
            now + COMPACTION_TIMEOUT - Duration::from_millis(1)
        ));
        assert!(compaction_timed_out(now, now + COMPACTION_TIMEOUT));
    }

    struct CompactionTestChannel;

    impl crate::NativeChannel for CompactionTestChannel {
        fn ready(&self) -> bool {
            true
        }

        fn send_turn(&mut self, _id: &str, _text: &str) -> Result<u64, E> {
            Err(E::Unsupported)
        }

        fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
            Err(E::Unsupported)
        }

        fn permission(
            &mut self,
            _id: &str,
            _decision: prismlab_host::ChannelPermissionDecision,
        ) -> Result<u64, E> {
            Err(E::Unsupported)
        }

        fn poll(&mut self, _limit: usize) -> Result<Vec<prismlab_host::ChannelEvent>, E> {
            Ok(Vec::new())
        }

        fn shutdown(&mut self) -> Result<prismlab_host::ChannelShutdown, E> {
            Ok(prismlab_host::ChannelShutdown {
                events: Vec::new(),
                leader_exit: None,
                termination_error: None,
                wait_error: None,
                complete: true,
                timed_out: false,
                batch_limit_reached: false,
            })
        }
    }
}
