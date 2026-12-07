//! Bounded, project-scoped history of observed browser-agent actions.

use std::collections::{HashMap, VecDeque};

use serde::Serialize;

use super::hub::AgentActionSummary;

pub(crate) const MAX_LEDGER_ENTRIES: usize = 200;
pub(crate) const MAX_LEDGER_PROJECTS: usize = 128;

const MAX_ACTION_ID_BYTES: usize = 64;
const MAX_PROJECT_ID_BYTES: usize = 128;
const MAX_TAB_ID_BYTES: usize = 128;
const MAX_ACTOR_LABEL_BYTES: usize = 128;
const MAX_TOOL_BYTES: usize = 128;
const MAX_SUMMARY_BYTES: usize = 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserActionPhase {
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct BrowserActionLedgerEntry {
    pub id: String,
    pub tab_id: String,
    pub actor_label: String,
    pub tool: String,
    pub summary: String,
    pub phase: BrowserActionPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
    pub timestamp_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BrowserActionLedger {
    entries: VecDeque<BrowserActionLedgerEntry>,
    next_generated_id: u64,
}

impl BrowserActionLedger {
    /// Add an observed event, or transition the entry for the same invocation.
    pub(crate) fn upsert(
        &mut self,
        action: &AgentActionSummary,
        started_action: Option<&AgentActionSummary>,
    ) {
        let phase = action_phase(action);
        let invocation_id = action
            .action_id
            .or_else(|| started_action.and_then(|started| started.action_id));
        let started_action = started_action
            .filter(|started| invocation_id.is_some_and(|id| started.action_id == Some(id)));
        let tab_id = truncate_utf8_bytes(
            action.tab_id.as_deref().unwrap_or_default(),
            MAX_TAB_ID_BYTES,
        );
        let actor_label = nonempty_or_agent(&action.actor);
        let tool = truncate_utf8_bytes(&action.tool, MAX_TOOL_BYTES);
        let summary = truncate_utf8_bytes(action.summary.trim(), MAX_SUMMARY_BYTES);
        let timestamp_ms = started_action
            .map(|started| started.timestamp_ms)
            .unwrap_or(action.timestamp_ms);
        let id = invocation_id.map_or_else(
            || self.next_generated_id(),
            |id| truncate_utf8_bytes(&id.to_string(), MAX_ACTION_ID_BYTES),
        );
        let updated_at_ms = action.timestamp_ms.max(timestamp_ms);

        let index = invocation_id.and_then(|_| {
            self.entries
                .iter()
                .position(|entry| entry.id.as_str() == id.as_str())
        });

        if let Some(index) = index {
            let existing = &mut self.entries[index];
            if existing.phase != BrowserActionPhase::Running && phase == BrowserActionPhase::Running
            {
                return;
            }
            existing.phase = phase;
            if !tab_id.is_empty() {
                existing.tab_id = tab_id;
            }
            existing.actor_label = actor_label;
            existing.tool = tool;
            if !summary.is_empty() {
                existing.summary = summary;
            }
            if action.rect.is_some() {
                existing.rect = action.rect;
            }
            existing.updated_at_ms = existing.updated_at_ms.max(updated_at_ms);
            return;
        }

        let entry = BrowserActionLedgerEntry {
            id,
            tab_id,
            actor_label,
            tool,
            summary,
            phase,
            rect: action.rect,
            timestamp_ms,
            updated_at_ms,
        };
        if self.entries.len() >= MAX_LEDGER_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    /// Return entries in chronological order, optionally restricted to a tab.
    pub(crate) fn list(&self, tab_id: Option<&str>) -> Vec<BrowserActionLedgerEntry> {
        self.entries
            .iter()
            .filter(|entry| tab_id.is_none_or(|tab_id| entry.tab_id == tab_id))
            .cloned()
            .collect()
    }

    /// Remove all entries, or only the entries belonging to one tab.
    pub(crate) fn clear(&mut self, tab_id: Option<&str>) -> usize {
        let before = self.entries.len();
        match tab_id {
            Some(tab_id) => self.entries.retain(|entry| entry.tab_id != tab_id),
            None => self.entries.clear(),
        }
        before - self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn next_generated_id(&mut self) -> String {
        let id = self.next_generated_id;
        self.next_generated_id = self.next_generated_id.saturating_add(1);
        format!("event-{id}")
    }
}

#[derive(Debug, Clone, Default)]
struct ProjectActionLedger {
    ledger: BrowserActionLedger,
    last_updated_order: u64,
}

/// Bounded project registry for browser action ledgers.
#[derive(Debug, Clone, Default)]
pub(crate) struct BrowserActionLedgerStore {
    projects: HashMap<String, ProjectActionLedger>,
    next_updated_order: u64,
}

impl BrowserActionLedgerStore {
    pub(crate) fn upsert(
        &mut self,
        project_id: &str,
        action: &AgentActionSummary,
        started_action: Option<&AgentActionSummary>,
    ) {
        if project_id.is_empty() || project_id.len() > MAX_PROJECT_ID_BYTES {
            return;
        }
        if !self.projects.contains_key(project_id) && self.projects.len() >= MAX_LEDGER_PROJECTS {
            self.evict_least_recently_updated();
        }

        let update_order = self.next_update_order();
        let project = self.projects.entry(project_id.to_owned()).or_default();
        project.last_updated_order = update_order;
        project.ledger.upsert(action, started_action);
    }

    pub(crate) fn list(
        &self,
        project_id: &str,
        tab_id: Option<&str>,
    ) -> Vec<BrowserActionLedgerEntry> {
        self.projects
            .get(project_id)
            .map(|project| project.ledger.list(tab_id))
            .unwrap_or_default()
    }

    pub(crate) fn clear(&mut self, project_id: &str, tab_id: Option<&str>) -> usize {
        let Some(project) = self.projects.get_mut(project_id) else {
            return 0;
        };
        let cleared = project.ledger.clear(tab_id);
        let is_empty = project.ledger.is_empty();
        if is_empty {
            self.remove_project(project_id);
        } else if cleared > 0 {
            let update_order = self.next_update_order();
            if let Some(project) = self.projects.get_mut(project_id) {
                project.last_updated_order = update_order;
            }
        }
        cleared
    }

    pub(crate) fn remove_project(&mut self, project_id: &str) -> bool {
        self.projects.remove(project_id).is_some()
    }

    fn evict_least_recently_updated(&mut self) {
        let oldest_project = self
            .projects
            .iter()
            .min_by_key(|(_, project)| project.last_updated_order)
            .map(|(project_id, _)| project_id.clone());
        if let Some(project_id) = oldest_project {
            self.remove_project(&project_id);
        }
    }

    fn next_update_order(&mut self) -> u64 {
        if self.next_updated_order == u64::MAX {
            let mut projects = self
                .projects
                .iter()
                .map(|(project_id, project)| (project_id.clone(), project.last_updated_order))
                .collect::<Vec<_>>();
            projects.sort_by_key(|(_, order)| *order);
            for (order, (project_id, _)) in projects.into_iter().enumerate() {
                if let Some(project) = self.projects.get_mut(&project_id) {
                    project.last_updated_order = order as u64;
                }
            }
            self.next_updated_order = self.projects.len() as u64;
        }
        let order = self.next_updated_order;
        self.next_updated_order += 1;
        order
    }
}

fn action_phase(action: &AgentActionSummary) -> BrowserActionPhase {
    match action.phase.as_deref() {
        Some("running") => BrowserActionPhase::Running,
        Some("error") => BrowserActionPhase::Error,
        Some("done") if !action.ok => BrowserActionPhase::Error,
        Some("done") => BrowserActionPhase::Done,
        _ if !action.ok => BrowserActionPhase::Error,
        _ => BrowserActionPhase::Done,
    }
}

fn nonempty_or_agent(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        "Agent".to_owned()
    } else {
        truncate_utf8_bytes(value, MAX_ACTOR_LABEL_BYTES)
    }
}

fn truncate_utf8_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(phase: &str, timestamp_ms: u64) -> AgentActionSummary {
        AgentActionSummary {
            action_id: Some(timestamp_ms.saturating_add(1)),
            actor: "Codex".into(),
            tool: "lab_browser_click".into(),
            summary: "Clicked submit".into(),
            tab_id: Some("tab-a".into()),
            ok: phase != "error",
            error: (phase == "error").then(|| "element not found".into()),
            phase: Some(phase.into()),
            rect: None,
            timestamp_ms,
        }
    }

    #[test]
    fn deduplicates_repeated_events_and_preserves_the_original_identity() {
        let mut ledger = BrowserActionLedger::default();
        let running = action("running", 100);
        ledger.upsert(&running, None);
        ledger.upsert(&running, None);

        assert_eq!(ledger.entries.len(), 1);
        assert_eq!(ledger.entries[0].id, "101");
        assert_eq!(ledger.entries[0].updated_at_ms, 100);
    }

    #[test]
    fn completion_transitions_the_same_action_and_keeps_its_rect() {
        let mut ledger = BrowserActionLedger::default();
        let mut running = action("running", 100);
        running.rect = Some([10.0, 20.0, 30.0, 40.0]);
        ledger.upsert(&running, None);

        let mut done = action("done", 125);
        done.action_id = running.action_id;
        done.summary = "Submit button clicked".into();
        ledger.upsert(&done, Some(&running));

        assert_eq!(ledger.entries.len(), 1);
        assert_eq!(ledger.entries[0].phase, BrowserActionPhase::Done);
        assert_eq!(ledger.entries[0].summary, "Submit button clicked");
        assert_eq!(ledger.entries[0].rect, Some([10.0, 20.0, 30.0, 40.0]));
        assert_eq!(ledger.entries[0].timestamp_ms, 100);
        assert_eq!(ledger.entries[0].updated_at_ms, 125);
    }

    #[test]
    fn errors_transition_the_same_action_and_keep_a_later_observed_rect() {
        let mut ledger = BrowserActionLedger::default();
        let running = action("running", 200);
        ledger.upsert(&running, None);

        let mut failed = action("error", 240);
        failed.action_id = running.action_id;
        failed.summary = "Click failed".into();
        failed.rect = Some([1.0, 2.0, 3.0, 4.0]);
        ledger.upsert(&failed, Some(&running));

        assert_eq!(ledger.entries.len(), 1);
        assert_eq!(ledger.entries[0].phase, BrowserActionPhase::Error);
        assert_eq!(ledger.entries[0].rect, Some([1.0, 2.0, 3.0, 4.0]));
        assert_eq!(ledger.entries[0].updated_at_ms, 240);
    }

    #[test]
    fn evicts_the_oldest_entry_after_two_hundred_records() {
        let mut ledger = BrowserActionLedger::default();
        for timestamp_ms in 0..=MAX_LEDGER_ENTRIES as u64 {
            let mut entry = action("done", timestamp_ms);
            entry.summary = format!("action {timestamp_ms}");
            ledger.upsert(&entry, None);
        }

        assert_eq!(ledger.entries.len(), MAX_LEDGER_ENTRIES);
        assert_eq!(ledger.entries.front().unwrap().timestamp_ms, 1);
        assert_eq!(ledger.entries.back().unwrap().timestamp_ms, 200);
    }

    #[test]
    fn filters_and_clears_by_tab_without_affecting_other_tabs() {
        let mut ledger = BrowserActionLedger::default();
        let first = action("done", 1);
        ledger.upsert(&first, None);
        let mut second = action("done", 2);
        second.tab_id = Some("tab-b".into());
        ledger.upsert(&second, None);

        assert_eq!(ledger.list(Some("tab-a")).len(), 1);
        assert_eq!(ledger.list(Some("tab-b")).len(), 1);
        assert_eq!(ledger.clear(Some("tab-a")), 1);
        assert_eq!(ledger.list(None).len(), 1);
        assert_eq!(ledger.clear(None), 1);
        assert!(ledger.is_empty());
    }

    #[test]
    fn truncates_record_strings_at_utf8_boundaries() {
        let mut ledger = BrowserActionLedger::default();
        let mut record = action("done", 7);
        record.actor = format!("{}中", "a".repeat(MAX_ACTOR_LABEL_BYTES - 1));
        record.tool = format!("{}中", "t".repeat(MAX_TOOL_BYTES - 1));
        record.summary = format!("{}🧪", "s".repeat(MAX_SUMMARY_BYTES - 1));
        record.tab_id = Some(format!("{}中", "b".repeat(MAX_TAB_ID_BYTES - 1)));
        ledger.upsert(&record, None);

        let entry = &ledger.entries[0];
        assert_eq!(entry.actor_label.len(), MAX_ACTOR_LABEL_BYTES - 1);
        assert_eq!(entry.tool.len(), MAX_TOOL_BYTES - 1);
        assert_eq!(entry.summary.len(), MAX_SUMMARY_BYTES - 1);
        assert_eq!(entry.tab_id.len(), MAX_TAB_ID_BYTES - 1);
        assert!(entry.id.len() <= MAX_ACTION_ID_BYTES);
        assert!(entry.actor_label.is_char_boundary(entry.actor_label.len()));
        assert!(entry.tool.is_char_boundary(entry.tool.len()));
        assert!(entry.summary.is_char_boundary(entry.summary.len()));
        assert!(entry.tab_id.is_char_boundary(entry.tab_id.len()));
    }

    #[test]
    fn evicts_the_least_recently_updated_project_at_capacity() {
        let mut store = BrowserActionLedgerStore::default();
        for index in 0..MAX_LEDGER_PROJECTS {
            let record = action("done", index as u64);
            store.upsert(&format!("project-{index}"), &record, None);
        }

        let refreshed = action("done", 1_000);
        store.upsert("project-0", &refreshed, None);
        let added = action("done", 1_001);
        store.upsert("project-new", &added, None);

        assert_eq!(store.projects.len(), MAX_LEDGER_PROJECTS);
        assert!(!store.projects.contains_key("project-1"));
        assert!(store.projects.contains_key("project-0"));
        assert!(store.projects.contains_key("project-2"));
        assert!(store.remove_project("project-0"));
        assert!(!store.remove_project("project-0"));
    }

    #[test]
    fn same_millisecond_same_summary_invocations_transition_independently() {
        let mut ledger = BrowserActionLedger::default();
        let mut first_running = action("running", 500);
        first_running.action_id = Some(10_001);
        let mut second_running = action("running", 500);
        second_running.action_id = Some(10_002);
        ledger.upsert(&first_running, None);
        ledger.upsert(&second_running, None);

        let mut first_done = action("done", 500);
        first_done.action_id = first_running.action_id;
        ledger.upsert(&first_done, Some(&first_running));

        assert_eq!(ledger.entries.len(), 2);
        let first_entry = ledger
            .entries
            .iter()
            .find(|entry| entry.id == "10001")
            .unwrap();
        let second_entry = ledger
            .entries
            .iter()
            .find(|entry| entry.id == "10002")
            .unwrap();
        assert_eq!(first_entry.phase, BrowserActionPhase::Done);
        assert_eq!(second_entry.phase, BrowserActionPhase::Running);

        let mut second_error = action("error", 500);
        second_error.action_id = second_running.action_id;
        ledger.upsert(&second_error, Some(&second_running));
        assert_eq!(ledger.entries.len(), 2);
        assert_eq!(
            ledger
                .entries
                .iter()
                .find(|entry| entry.id == "10002")
                .unwrap()
                .phase,
            BrowserActionPhase::Error
        );
    }
}
