//! Per-attempt tool facts, independent of the frozen execution configuration.
//! Selection, a launch projection, a native report and an actual Lab tool
//! invocation are different observations and never authorize each other.

use prismlab_host::{LaunchToolProjection, NativeSkillsReport};
use prismlab_runtime::codex::McpStartupStatus;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    AgentRuntime, AttemptObservation, CollaborationError as E, ConversationStore,
    activity_store::next_value,
    store::{decode, encode},
    valid_id,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolProjectionSource {
    LabLaunch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProjection {
    pub source: ToolProjectionSource,
    #[serde(flatten)]
    pub configuration: LaunchToolProjection,
    pub observed_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeMcpSource {
    CodexStartupStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeMcpCoverage {
    ReportedOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeMcpServerEvidence {
    pub name: String,
    pub status: McpStartupStatus,
    pub observed_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeMcpEvidence {
    pub source: NativeMcpSource,
    pub coverage: NativeMcpCoverage,
    pub servers: Vec<NativeMcpServerEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabBridgeCall {
    pub tool: String,
    pub turn_id: String,
    pub observed_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeSkillsSource {
    PiGetCommands,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeSkillsCoverage {
    CommandCatalog,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeSkillsEvidence {
    pub source: NativeSkillsSource,
    pub coverage: NativeSkillsCoverage,
    pub observed_at_ms: Option<u64>,
    #[serde(flatten)]
    pub report: NativeSkillsReport,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptToolEvidence {
    pub projection: Option<ToolProjection>,
    pub mcp: Option<NativeMcpEvidence>,
    /// Listed native commands, not Skill execution. Null is not reported;
    /// a failed query and a successful empty catalogue remain distinct.
    pub skills: Option<NativeSkillsEvidence>,
    pub lab_bridge_first_call: Option<LabBridgeCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<PinnedToolEvidence>,
    /// Public native background lifecycle, kept with its exact attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<crate::background_work::NativeBackgroundEvidence>,
    /// Passive native quota facts; absent on pre-feature attempts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<crate::quota_windows::NativeQuotaEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedToolEvidence {
    pub frozen: prismlab_application::FrozenToolSet,
    pub report: Option<prismlab_host::PinnedResourceReport>,
    pub observed_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunToolAttempt {
    pub attempt_id: String,
    pub session_id: String,
    pub runtime: AgentRuntime,
    pub runtime_version: String,
    pub resumed: bool,
    #[serde(flatten)]
    pub evidence: AttemptToolEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunToolEvidence {
    pub attempts: Vec<RunToolAttempt>,
}

impl ConversationStore {
    pub fn record_pinned_resources(
        &mut self,
        attempt: &str,
        frozen: &prismlab_application::FrozenToolSet,
        report: Option<prismlab_host::PinnedResourceReport>,
        at_ms: Option<u64>,
    ) -> Result<bool, E> {
        if report
            .as_ref()
            .is_some_and(|value| value.capture_id != frozen.capture_id)
        {
            return Err(E::InvalidInput);
        }
        self.update_tool_evidence(attempt, |evidence| {
            if evidence
                .pinned
                .as_ref()
                .is_some_and(|value| value.frozen != *frozen || value.report == report)
            {
                return false;
            }
            evidence.pinned = Some(PinnedToolEvidence {
                frozen: frozen.clone(),
                report,
                observed_at_ms: at_ms,
            });
            true
        })
    }
    /// One non-blocking query per process attempt. A late/duplicate response
    /// cannot overwrite a settled result, and a resume gets a new observation.
    pub fn record_pi_skills(
        &mut self,
        attempt: &str,
        report: NativeSkillsReport,
        at_ms: Option<u64>,
    ) -> Result<bool, E> {
        self.update_tool_evidence(attempt, |evidence| {
            if evidence.skills.is_some() {
                return false;
            }
            evidence.skills = Some(NativeSkillsEvidence {
                source: NativeSkillsSource::PiGetCommands,
                coverage: NativeSkillsCoverage::CommandCatalog,
                observed_at_ms: at_ms,
                report,
            });
            true
        })
    }

    /// The actual producer's first projection wins. A later configuration
    /// edit cannot rewrite what an existing attempt was launched with.
    pub fn record_tool_projection(
        &mut self,
        attempt: &str,
        projection: LaunchToolProjection,
        at_ms: Option<u64>,
    ) -> Result<bool, E> {
        self.update_tool_evidence(attempt, |evidence| {
            if evidence.projection.is_some() {
                return false;
            }
            evidence.projection = Some(ToolProjection {
                source: ToolProjectionSource::LabLaunch,
                configuration: projection,
                observed_at_ms: at_ms,
            });
            true
        })
    }

    /// Latest status per reported server, with a bounded partial inventory.
    /// Repeated identical status preserves its first observation time.
    pub fn record_mcp_startup(
        &mut self,
        attempt: &str,
        name: &str,
        status: McpStartupStatus,
        at_ms: Option<u64>,
    ) -> Result<bool, E> {
        if name.is_empty()
            || name.len() > 128
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(E::InvalidInput);
        }
        self.update_tool_evidence(attempt, |evidence| {
            let mcp = evidence.mcp.get_or_insert_with(|| NativeMcpEvidence {
                source: NativeMcpSource::CodexStartupStatus,
                coverage: NativeMcpCoverage::ReportedOnly,
                servers: vec![],
            });
            if let Some(server) = mcp.servers.iter_mut().find(|server| server.name == name) {
                if server.status == status {
                    return false;
                }
                server.status = status;
                server.observed_at_ms = at_ms;
            } else if mcp.servers.len() < 128 {
                mcp.servers.push(NativeMcpServerEvidence {
                    name: name.into(),
                    status,
                    observed_at_ms: at_ms,
                });
            } else {
                return false;
            }
            true
        })
    }

    /// Called only for an owned active turn and a known Lab tool. Receiving
    /// a call proves invocation, not a successful result or task completion.
    pub(crate) fn record_lab_bridge_call(
        &mut self,
        attempt: &str,
        turn: &str,
        tool: &str,
        at_ms: Option<u64>,
    ) -> Result<bool, E> {
        valid_id(turn)?;
        self.update_tool_evidence(attempt, |evidence| {
            if evidence.lab_bridge_first_call.is_some() {
                return false;
            }
            evidence.lab_bridge_first_call = Some(LabBridgeCall {
                tool: tool.into(),
                turn_id: turn.into(),
                observed_at_ms: at_ms,
            });
            true
        })
    }

    pub(crate) fn update_tool_evidence(
        &mut self,
        attempt: &str,
        update: impl FnOnce(&mut AttemptToolEvidence) -> bool,
    ) -> Result<bool, E> {
        valid_id(attempt)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(record) = tx
            .query_row(
                "SELECT record FROM attempt_observations WHERE attempt=?1",
                [attempt],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(false);
        };
        let mut observation: AttemptObservation = decode(&record)?;
        if observation.attempt_id != attempt {
            return Err(E::CorruptStore);
        }
        if !update(
            observation
                .tool_evidence
                .get_or_insert_with(Default::default),
        ) {
            return Ok(false);
        }
        tx.execute(
            "UPDATE attempt_observations SET record=?2 WHERE attempt=?1",
            params![attempt, encode(&observation)?],
        )?;
        next_value(&tx, "rev")?;
        tx.commit()?;
        Ok(true)
    }

    /// Exact task/Run attribution only; coordinator observations cannot leak
    /// into a worker. Once any attempt has evidence, later unknown attempts
    /// are retained so a cold resume cannot display an older attempt as live.
    pub fn run_tool_evidence(&self, task: &str, run: &str) -> Result<Option<RunToolEvidence>, E> {
        prismlab_domain::TaskId::new(task).map_err(|_| E::InvalidInput)?;
        prismlab_domain::RunId::new(run).map_err(|_| E::InvalidInput)?;
        let mut query = self.connection.prepare(
            "SELECT record FROM attempt_observations WHERE json_extract(record,'$.task_id')=?1 AND json_extract(record,'$.run_id')=?2 ORDER BY seq",
        )?;
        let records = query
            .query_map(params![task, run], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut any = false;
        let attempts = records
            .iter()
            .map(|record| {
                let record: AttemptObservation = decode(record)?;
                any |= record.tool_evidence.is_some();
                Ok(RunToolAttempt {
                    attempt_id: record.attempt_id,
                    session_id: record.session_id,
                    runtime: record.runtime,
                    runtime_version: record.runtime_version,
                    resumed: record.resumed,
                    evidence: record.tool_evidence.unwrap_or_default(),
                })
            })
            .collect::<Result<Vec<_>, E>>()?;
        Ok(any.then_some(RunToolEvidence { attempts }))
    }
}
