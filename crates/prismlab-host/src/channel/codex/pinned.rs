//! Process-scoped, authorized Skill roots. ACK and discovery never mean body loaded.
use super::*;
use crate::agent_config::resources::PreparedResources;
use prismlab_runtime::{codex::SkillInput, process::WriteOutcome};

pub(super) struct PinnedState {
    prepared: PreparedResources,
    request: Option<(i64, bool)>,
    ids: BTreeSet<i64>,
    inputs: Vec<SkillInput>,
    report: crate::PinnedResourceReport,
    deadline: Option<std::time::Instant>,
    stopped: bool,
}
impl CodexState {
    pub(in crate::channel) fn set_pinned(&mut self, prepared: Option<PreparedResources>) {
        self.pinned = prepared.map(|prepared| PinnedState {
            report: crate::PinnedResourceReport {
                capture_id: prepared.manifest.capture_id.clone(),
                skill_catalog: if prepared.skills.is_empty() {
                    "not_requested"
                } else {
                    "pending"
                }
                .into(),
                discovered_skills: vec![],
                input_written_turns: vec![],
                input_written_turns_truncated: false,
                mcp_servers: prepared.mcp_servers.clone(),
                full_skill_content_loaded: None,
            },
            prepared,
            request: None,
            ids: BTreeSet::new(),
            inputs: vec![],
            deadline: None,
            stopped: false,
        });
    }
    pub(in crate::channel) fn pinned_report(&self) -> Option<crate::PinnedResourceReport> {
        self.pinned.as_ref().map(|state| state.report.clone())
    }
    pub(in crate::channel) fn pinned_deadline(&self) -> Option<std::time::Instant> {
        self.pinned.as_ref().and_then(|state| state.deadline)
    }
    pub(in crate::channel) fn pinned_stop(&mut self) {
        if let Some(state) = &mut self.pinned {
            state.stopped = true;
            state.deadline = None;
        }
    }
    pub(super) fn pinned_inputs(&self) -> Vec<SkillInput> {
        self.pinned
            .as_ref()
            .map(|state| state.inputs.clone())
            .unwrap_or_default()
    }
    pub(in crate::channel) fn pinned_written(
        &mut self,
        turn: Option<&str>,
        outcome: &WriteOutcome,
    ) {
        if let Some(state) = &mut self.pinned
            && !state.inputs.is_empty()
            && let Some(turn) = turn
            && matches!(outcome, WriteOutcome::Written { .. })
            && !state.report.input_written_turns.iter().any(|id| id == turn)
        {
            if state.report.input_written_turns.len() < 256 {
                state.report.input_written_turns.push(turn.into());
            } else {
                state.report.input_written_turns_truncated = true;
            }
        }
    }
}

impl SessionChannel {
    pub(super) fn codex_pinned_or_thread(&mut self) {
        if self
            .driver
            .codex()
            .pinned
            .as_ref()
            .is_some_and(|state| state.stopped)
        {
            return;
        }
        if self
            .driver
            .codex()
            .pinned
            .as_ref()
            .is_some_and(|state| !state.prepared.skills.is_empty())
        {
            self.pinned_request(false);
        } else {
            self.codex_reasoning_or_thread();
        }
    }
    fn pinned_request(&mut self, catalog: bool) {
        if self.poisoned || self.graceful_shutdown {
            return;
        }
        let Ok(id) = self.request_id() else {
            self.fault("native_request_id_exhausted");
            return;
        };
        let state = self.driver.codex().pinned.as_mut().expect("pinned state");
        if state.stopped {
            return;
        }
        state.deadline = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
        state.ids.insert(id);
        state.request = Some((id, catalog));
        let frame = if catalog {
            json!({"id":id,"method":"skills/list","params":{"cwds":[self.plan.cwd],"forceReload":true}})
        } else {
            json!({"id":id,"method":"skills/extraRoots/set","params":{"extraRoots":[state.prepared.root]}})
        };
        self.write_control(frame);
    }
    pub(super) fn codex_pinned_response(&mut self, frame: &Value) -> bool {
        if frame.get("method").is_some() {
            return false;
        }
        let Some(id) = frame["id"].as_i64() else {
            return false;
        };
        let Some(state) = self.driver.codex().pinned.as_mut() else {
            return false;
        };
        if !state.ids.contains(&id) {
            return false;
        }
        let Some((pending, catalog)) = state.request else {
            return true;
        };
        if pending != id {
            return true;
        }
        state.request = None;
        state.deadline = None;
        if state.stopped {
            return true;
        }
        if self.poisoned || self.graceful_shutdown {
            return true;
        }
        if !frame["error"].is_null() || !frame["result"].is_object() {
            self.pinned_failed("failed");
            return true;
        }
        if !catalog {
            self.pinned_request(true);
            return true;
        }
        let cwd = self.plan.cwd.clone();
        let Some(data) = frame["result"]["data"].as_array() else {
            self.pinned_failed("failed");
            return true;
        };
        let matching = data
            .iter()
            .filter(|entry| {
                entry["cwd"]
                    .as_str()
                    .is_some_and(|path| native_path_eq(std::path::Path::new(path), &cwd))
            })
            .collect::<Vec<_>>();
        if matching.len() != 1 {
            self.pinned_failed("failed");
            return true;
        }
        let entry = matching[0];
        let Some(items) = entry["skills"].as_array() else {
            self.pinned_failed("failed");
            return true;
        };
        if items.len() > 4096
            || entry["errors"]
                .as_array()
                .is_none_or(|errors| !errors.is_empty())
        {
            self.pinned_failed("partial");
            return true;
        }
        let state = self.driver.codex().pinned.as_mut().expect("pinned");
        for expected in &state.prepared.skills {
            let matches = items
                .iter()
                .filter(|skill| {
                    skill["enabled"] == true
                        && skill["path"].as_str().is_some_and(|path| {
                            native_path_eq(std::path::Path::new(path), &expected.path)
                        })
                })
                .collect::<Vec<_>>();
            if matches.len() != 1 {
                self.pinned_failed("partial");
                return true;
            }
            let Some(name) = super::super::native_identifier(&matches[0]["name"]) else {
                self.pinned_failed("partial");
                return true;
            };
            state.inputs.push(SkillInput {
                name,
                path: expected.path.to_string_lossy().into_owned(),
            });
            state
                .report
                .discovered_skills
                .push(expected.resource_id.clone());
        }
        state.report.skill_catalog = "discovered".into();
        self.codex_reasoning_or_thread();
        true
    }
    fn pinned_failed(&mut self, status: &str) {
        if let Some(state) = &mut self.driver.codex().pinned {
            state.report.skill_catalog = status.into();
            state.inputs.clear();
            state.deadline = None;
        }
        self.fault("native_pinned_resources_unconfirmed");
    }
    pub(in crate::channel) fn codex_pinned_tick(&mut self) {
        if self
            .driver
            .codex()
            .pinned_deadline()
            .is_some_and(|deadline| deadline <= std::time::Instant::now())
        {
            self.pinned_failed("timeout");
        }
    }
}

fn native_path_eq(left: &std::path::Path, right: &std::path::Path) -> bool {
    if !left.is_absolute()
        || left
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return false;
    }
    // Codex may return ordinary drive/UNC spelling for our canonical Windows
    // path. Normalize only that spelling; never accept a different file alias.
    crate::native_profile::native_cli_path(left) == crate::native_profile::native_cli_path(right)
}

#[cfg(test)]
#[path = "../../tests/codex_pinned.rs"]
mod tests;
