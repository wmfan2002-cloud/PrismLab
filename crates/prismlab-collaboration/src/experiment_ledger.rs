//! Proposed experiment observations become immutable Material versions only
//! after an exact-base decision by the coordinator or user.
use prismlab_application::{
    MaterialAuthor, MaterialDraft, MaterialOrigin, MaterialRef, MaterialView, SharedMaterialSource,
};
use serde::{Deserialize, Serialize};

use crate::{CollaborationError as E, valid_id};

mod controller;
mod document;
mod store;
mod tools;

pub use document::{
    experiment_ledger_document, is_managed_experiment_ledger, validate_ordinary_ledger_write,
};
pub(crate) use tools::{ledger_permission_summary, ledger_tool_descriptions};

pub const EXPERIMENT_LEDGER_BYTES: usize = 64 * 1024;
pub const EXPERIMENT_LEDGER_SOURCES: usize = 32;
pub const EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS: usize = 500;
const PROPOSAL_KIND: &str = "experiment_ledger_proposal";
const COMMAND_KIND: &str = "experiment_ledger_command";
const PENDING_KIND: &str = "experiment_ledger_pending";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLedgerValues {
    pub experiment: String,
    pub metric: String,
    pub value: String,
    pub unit: Option<String>,
    pub statistic: Option<String>,
    #[serde(default)]
    pub conditions: String,
    #[serde(default)]
    pub conclusion: String,
    #[serde(
        default,
        skip_serializing_if = "is_blank_environment_summary",
        deserialize_with = "deserialize_environment_summary",
        serialize_with = "serialize_environment_summary"
    )]
    pub environment_summary: Option<String>,
}

impl ExperimentLedgerValues {
    pub fn normalize(&mut self) {
        self.environment_summary =
            normalize_environment_summary(self.environment_summary.as_deref());
    }

    pub fn validate(&self) -> Result<(), E> {
        text(&self.experiment, 800, false)?;
        text(&self.metric, 800, false)?;
        text(&self.value, 4096, false)?;
        for value in [&self.unit, &self.statistic].into_iter().flatten() {
            text(value, 4096, false)?;
        }
        text(&self.conditions, 8192, true)?;
        text(&self.conclusion, 8192, true)?;
        validate_environment_summary(self.environment_summary.as_deref())
    }
}

/// References carry their conversation namespace, including after publication
/// and explicit import. Foreign IDs never resolve against the local database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentLedgerSource {
    pub project_id: String,
    pub conversation_id: String,
    pub material: MaterialRef,
    pub title: String,
    pub origin: Option<MaterialOrigin>,
    pub shared_source: Option<SharedMaterialSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentLedgerActor {
    pub actor: MaterialAuthor,
    pub project_id: String,
    pub conversation_id: String,
    pub source_turn_id: Option<String>,
    pub at_ms: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentLedgerChange {
    pub proposal_id: String,
    pub values: ExperimentLedgerValues,
    pub change_note: String,
    pub acceptance_note: String,
    pub base: MaterialRef,
    pub result: MaterialRef,
    pub proposed_by: ExperimentLedgerActor,
    pub accepted_by: ExperimentLedgerActor,
    pub origin: Option<MaterialOrigin>,
    pub sources: Vec<ExperimentLedgerSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentLedgerEntry {
    pub entry_id: String,
    /// The last change is the currently adopted observation. Earlier values
    /// remain in every later version and in their original Material snapshots.
    pub history: Vec<ExperimentLedgerChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentLedgerDocument {
    pub schema: String,
    pub created_by: ExperimentLedgerActor,
    pub entries: Vec<ExperimentLedgerEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLedgerCreate {
    pub material_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLedgerPropose {
    pub material_id: String,
    pub base_version: String,
    /// None appends a new observation; Some corrects this exact entry.
    pub entry_id: Option<String>,
    pub values: ExperimentLedgerValues,
    pub change_note: String,
    pub origin: Option<MaterialOrigin>,
    pub sources: Vec<MaterialRef>,
    pub revises_proposal_id: Option<String>,
}

impl ExperimentLedgerPropose {
    pub fn normalize(&mut self) {
        self.values.normalize();
    }

    pub fn validate(&self) -> Result<(), E> {
        reference(&self.material_id, &self.base_version)?;
        if let Some(id) = &self.entry_id {
            valid_id(id)?;
        }
        if let Some(id) = &self.revises_proposal_id {
            valid_id(id)?;
        }
        self.values.validate()?;
        text(&self.change_note, 4096, false)?;
        if self.sources.is_empty() || self.sources.len() > EXPERIMENT_LEDGER_SOURCES {
            return Err(E::InvalidInput);
        }
        prismlab_application::validate_material_refs(&self.sources).map_err(crate::app_error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLedgerAccept {
    pub proposal_id: String,
    pub expected_version: String,
    pub change_note: String,
}

impl ExperimentLedgerAccept {
    pub fn validate(&self) -> Result<(), E> {
        valid_id(&self.proposal_id)?;
        reference("ledger", &self.expected_version)?;
        text(&self.change_note, 4096, false)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLedgerDecline {
    pub proposal_id: String,
    pub change_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentLedgerDecision {
    pub outcome: String,
    pub decided_by: ExperimentLedgerActor,
    pub change_note: String,
    pub material: Option<MaterialRef>,
    pub superseded_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentLedgerProposal {
    pub proposal_id: String,
    pub request: ExperimentLedgerPropose,
    pub entry_id: String,
    pub proposed_by: ExperimentLedgerActor,
    pub sources: Vec<ExperimentLedgerSource>,
    pub decision: Option<ExperimentLedgerDecision>,
    pub coordinator_notice: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExperimentLedgerView {
    pub material: MaterialView,
    pub document: ExperimentLedgerDocument,
    pub proposals: Vec<ExperimentLedgerProposal>,
    pub proposals_total: usize,
    pub proposals_pending: usize,
    pub proposals_next_after: Option<String>,
    pub pending_command_id: Option<String>,
    pub max_utf8_bytes: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentLedgerRead {
    pub material_id: String,
    pub version: String,
    pub after: Option<String>,
    pub limit: Option<usize>,
}

impl ExperimentLedgerRead {
    fn validate(&self) -> Result<(), E> {
        reference(&self.material_id, &self.version)?;
        if let Some(after) = &self.after {
            valid_id(after)?;
        }
        if self.limit.is_some_and(|value| !(1..=50).contains(&value)) {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ExperimentLedgerList {
    pub items: Vec<MaterialView>,
    pub pending: Vec<ExperimentLedgerPending>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExperimentLedgerPending {
    pub command_id: String,
    pub material_id: String,
    pub title: String,
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LedgerIntent {
    material_id: String,
    expected_version: Option<u64>,
    draft: MaterialDraft,
    actor: ExperimentLedgerActor,
    proposal_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LedgerCommand {
    canonical: String,
    intent: Option<LedgerIntent>,
    material: Option<MaterialView>,
    proposal: Option<ExperimentLedgerProposal>,
    failure: Option<String>,
}

pub fn normalize_environment_summary(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|trimmed| !trimmed.is_empty())
        .map(str::to_owned)
}

fn is_blank_environment_summary(value: &Option<String>) -> bool {
    value.as_deref().is_none_or(|raw| raw.trim().is_empty())
}

fn serialize_environment_summary<S>(
    value: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match value
        .as_deref()
        .map(str::trim)
        .filter(|trimmed| !trimmed.is_empty())
    {
        Some(trimmed) => serializer.serialize_str(trimmed),
        None => serializer.serialize_none(),
    }
}

fn deserialize_environment_summary<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(normalize_environment_summary(raw.as_deref()))
}

fn validate_environment_summary(value: Option<&str>) -> Result<(), E> {
    let Some(trimmed) = value.map(str::trim).filter(|trimmed| !trimmed.is_empty()) else {
        return Ok(());
    };
    if trimmed.chars().count() > EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(E::InvalidInput);
    }
    Ok(())
}

fn text(value: &str, max: usize, empty: bool) -> Result<(), E> {
    if value.len() > max || value.contains('\0') || (!empty && value.trim().is_empty()) {
        Err(E::InvalidInput)
    } else {
        Ok(())
    }
}

fn reference(id: &str, version: &str) -> Result<(), E> {
    prismlab_application::validate_material_refs(&[MaterialRef {
        material_id: id.into(),
        version: version.into(),
    }])
    .map_err(crate::app_error)
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    use prismlab_application::{
        MaterialAuthor, MaterialContentView, MaterialDraft, MaterialRef, MaterialSource,
        MaterialView,
    };
    use prismlab_domain::ProjectId;
    use prismlab_host::WorkspaceLease;
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        AgentInstance, Availability, ChannelContext, ChannelFactory, MessageAuthor, NativeChannel,
        ProjectController,
    };

    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(1);

    struct LedgerFixture {
        root: PathBuf,
    }

    impl LedgerFixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "prismlab-ledger-unit-{}-{}",
                std::process::id(),
                NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).unwrap();
            for dir in ["work", "private"] {
                std::fs::create_dir(root.join(dir)).unwrap();
            }
            Self { root }
        }

        fn owner(&self) -> ProjectController {
            ProjectController::open(
                WorkspaceLease::acquire(
                    &self.root.join("work"),
                    &self.root.join("private"),
                    ProjectId::new("project").unwrap(),
                )
                .unwrap(),
                "Ledger Unit Test".into(),
                "user-token".into(),
                Box::new(StubFactory),
                "http://127.0.0.1:1/api/bridge/v1".into(),
            )
            .unwrap()
        }
    }

    impl Drop for LedgerFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    struct StubFactory;

    impl ChannelFactory for StubFactory {
        fn availability(&self, _: &AgentInstance) -> Availability {
            Availability {
                availability: "available",
                detail: Some("unit-test".into()),
            }
        }

        fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
            Err(E::Unsupported)
        }
    }

    fn base_values(environment_summary: Option<String>) -> ExperimentLedgerValues {
        ExperimentLedgerValues {
            experiment: "SparseAttn".into(),
            metric: "accuracy".into(),
            value: "0.913".into(),
            unit: Some("%".into()),
            statistic: Some("mean".into()),
            conditions: "seed=42".into(),
            conclusion: "Observed verbatim from run output.".into(),
            environment_summary,
        }
    }

    fn create_source_and_ledger(owner: &mut ProjectController) -> MaterialRef {
        let source = owner
            .write_project_material(
                "create-source",
                "source-report",
                None,
                MaterialDraft {
                    title: "Run Output".into(),
                    category: "结果".into(),
                    tags: vec!["metrics".into()],
                    content: MaterialSource::Markdown {
                        text: "accuracy = 0.913%".into(),
                    },
                    change_note: "Record raw output".into(),
                    origin: None,
                    inputs: Vec::new(),
                },
            )
            .unwrap();
        owner
            .create_experiment_ledger(
                "create-ledger",
                ExperimentLedgerCreate {
                    material_id: "ledger-1".into(),
                    title: "Sparse Attention Ledger".into(),
                },
            )
            .unwrap();
        MaterialRef {
            material_id: source.material_id,
            version: source.version,
        }
    }

    #[test]
    fn legacy_ledger_json_without_environment_summary_deserializes_as_none() {
        let legacy_doc = json!({
            "schema": "prismlab.experiment-ledger.v1",
            "created_by": {
                "actor": {"role": "user", "instance_id": null},
                "project_id": "project",
                "conversation_id": "default",
                "source_turn_id": null,
                "at_ms": "1793126400000"
            },
            "entries": [{
                "entry_id": "entry-legacy",
                "history": [{
                    "proposal_id": "proposal-legacy",
                    "values": {
                        "experiment": "Baseline",
                        "metric": "F1",
                        "value": "88.4",
                        "unit": "%",
                        "statistic": "mean",
                        "conditions": "seed=7",
                        "conclusion": "Legacy entry"
                    },
                    "change_note": "Initial record",
                    "acceptance_note": "Verified",
                    "base": {"material_id": "ledger-1", "version": "1"},
                    "result": {"material_id": "ledger-1", "version": "2"},
                    "proposed_by": {
                        "actor": {"role": "user", "instance_id": null},
                        "project_id": "project",
                        "conversation_id": "default",
                        "source_turn_id": null,
                        "at_ms": "1793126400000"
                    },
                    "accepted_by": {
                        "actor": {"role": "user", "instance_id": null},
                        "project_id": "project",
                        "conversation_id": "default",
                        "source_turn_id": null,
                        "at_ms": "1793126400001"
                    },
                    "origin": null,
                    "sources": [{
                        "project_id": "project",
                        "conversation_id": "default",
                        "material": {"material_id": "source-report", "version": "1"},
                        "title": "Run Output",
                        "origin": null,
                        "shared_source": null
                    }]
                }]
            }]
        });
        let text = format!(
            "<!-- prismlab:experiment-ledger:v1 -->\n# 实验台账\n\n```prismlab-experiment-ledger\n{}\n```\n",
            serde_json::to_string(&legacy_doc).unwrap()
        );
        let material = MaterialView {
            material_id: "ledger-1".into(),
            version: "2".into(),
            latest_version: "2".into(),
            title: "Legacy Ledger".into(),
            category: "实验台账".into(),
            tags: Vec::new(),
            kind: "markdown".into(),
            content: MaterialContentView {
                media_type: "text/markdown; charset=utf-8".into(),
                byte_length: text.len().to_string(),
                file_name: None,
                source_path: None,
                external_url: None,
                preview: "text".into(),
                text: Some(text),
            },
            change_note: "Legacy adoption".into(),
            author: MaterialAuthor {
                role: "user".into(),
                instance_id: None,
            },
            created_at_ms: "1793126400001".into(),
            origin: None,
            inputs: Vec::new(),
            shared_source: None,
        };

        let decoded = experiment_ledger_document(&material).unwrap();
        let values = &decoded.entries[0].history[0].values;
        assert_eq!(values.environment_summary, None);

        let serialized = serde_json::to_value(values).unwrap();
        assert!(
            serialized.get("environment_summary").is_none(),
            "omitted environment_summary must stay omitted in JSON: {serialized}"
        );
    }

    #[test]
    fn propose_and_accept_persists_environment_summary_and_preserves_across_revisions() {
        let fixture = LedgerFixture::new();
        let mut owner = fixture.owner();
        let source = create_source_and_ledger(&mut owner);

        let first_env = "RTX 4090 · CUDA 12.4 · PyTorch 2.5";
        let proposal_1 = owner
            .propose_experiment_ledger(
                "propose-1",
                ExperimentLedgerPropose {
                    material_id: "ledger-1".into(),
                    base_version: "1".into(),
                    entry_id: None,
                    values: base_values(Some(format!("  {first_env}  "))),
                    change_note: "Record initial benchmark result".into(),
                    origin: None,
                    sources: vec![source.clone()],
                    revises_proposal_id: None,
                },
            )
            .unwrap();
        assert_eq!(
            proposal_1.request.values.environment_summary.as_deref(),
            Some(first_env)
        );
        let proposal_1_json = serde_json::to_value(&proposal_1).unwrap();
        assert_eq!(
            proposal_1_json["request"]["values"]["environment_summary"],
            json!(first_env)
        );

        let saved_v2 = owner
            .accept_experiment_ledger(
                "accept-1",
                ExperimentLedgerAccept {
                    proposal_id: proposal_1.proposal_id.clone(),
                    expected_version: "1".into(),
                    change_note: "Accept initial benchmark".into(),
                },
            )
            .unwrap();
        assert_eq!(saved_v2.version, "2");
        let saved_v2_text = saved_v2.content.text.as_deref().unwrap();
        assert!(saved_v2_text.contains("| 环境 |"));
        assert!(saved_v2_text.contains(first_env));

        let view_v2 = owner.experiment_ledger("ledger-1", Some("2")).unwrap();
        assert_eq!(
            view_v2.document.entries[0].history[0]
                .values
                .environment_summary
                .as_deref(),
            Some(first_env)
        );
        let view_v2_json = serde_json::to_value(&view_v2).unwrap();
        assert_eq!(
            view_v2_json["document"]["entries"][0]["history"][0]["values"]["environment_summary"],
            json!(first_env)
        );

        // Revise the same entry with a new environment summary; previous revision must stay intact.
        let second_env = "H100 80GB · CUDA 12.6 · PyTorch 2.6";
        let mut revised_values = base_values(Some(second_env.into()));
        revised_values.value = "0.921".into();
        let proposal_2 = owner
            .propose_experiment_ledger(
                "propose-2",
                ExperimentLedgerPropose {
                    material_id: "ledger-1".into(),
                    base_version: "2".into(),
                    entry_id: Some(proposal_1.entry_id.clone()),
                    values: revised_values,
                    change_note: "Re-run on H100 node".into(),
                    origin: None,
                    sources: vec![source.clone()],
                    revises_proposal_id: None,
                },
            )
            .unwrap();
        let saved_v3 = owner
            .accept_experiment_ledger(
                "accept-2",
                ExperimentLedgerAccept {
                    proposal_id: proposal_2.proposal_id.clone(),
                    expected_version: "2".into(),
                    change_note: "Accept H100 verification".into(),
                },
            )
            .unwrap();
        assert_eq!(saved_v3.version, "3");

        let decoded_v3 = experiment_ledger_document(&saved_v3).unwrap();
        assert_eq!(decoded_v3.entries.len(), 1);
        assert_eq!(decoded_v3.entries[0].history.len(), 2);
        assert_eq!(
            decoded_v3.entries[0].history[0]
                .values
                .environment_summary
                .as_deref(),
            Some(first_env)
        );
        assert_eq!(
            decoded_v3.entries[0].history[1]
                .values
                .environment_summary
                .as_deref(),
            Some(second_env)
        );

        // An entry with omitted environment_summary must stay None (never fabricated).
        let proposal_3 = owner
            .propose_experiment_ledger(
                "propose-3",
                ExperimentLedgerPropose {
                    material_id: "ledger-1".into(),
                    base_version: "3".into(),
                    entry_id: None,
                    values: base_values(None),
                    change_note: "Record entry without environment".into(),
                    origin: None,
                    sources: vec![source],
                    revises_proposal_id: None,
                },
            )
            .unwrap();
        let saved_v4 = owner
            .accept_experiment_ledger(
                "accept-3",
                ExperimentLedgerAccept {
                    proposal_id: proposal_3.proposal_id,
                    expected_version: "3".into(),
                    change_note: "Accept entry without environment".into(),
                },
            )
            .unwrap();
        let decoded_v4 = experiment_ledger_document(&saved_v4).unwrap();
        assert_eq!(decoded_v4.entries.len(), 2);
        assert_eq!(
            decoded_v4.entries[1].history[0].values.environment_summary,
            None
        );
        let decoded_v4_json = serde_json::to_value(&decoded_v4).unwrap();
        assert!(
            decoded_v4_json["entries"][1]["history"][0]["values"]
                .get("environment_summary")
                .is_none()
        );
    }

    #[test]
    fn blank_environment_summary_normalizes_to_none_and_is_never_emitted() {
        // 1. JSON deserialization collapses empty / whitespace-only strings to None.
        for raw in [json!(""), json!("   "), json!(" \t\n "), json!(null)] {
            let parsed: ExperimentLedgerValues = serde_json::from_value(json!({
                "experiment": "Ablation",
                "metric": "loss",
                "value": "0.142",
                "unit": null,
                "statistic": "mean",
                "conditions": "",
                "conclusion": "",
                "environment_summary": raw
            }))
            .unwrap();
            assert_eq!(parsed.environment_summary, None);
            assert!(parsed.validate().is_ok());
            let encoded = serde_json::to_value(&parsed).unwrap();
            assert!(
                encoded.get("environment_summary").is_none(),
                "blank environment_summary must not be serialized: {encoded}"
            );
        }

        // 2. Direct Rust struct with blank Some("   ") normalizes to None on persist and serialize.
        let mut direct = base_values(Some("   ".into()));
        assert!(direct.validate().is_ok());
        assert!(
            serde_json::to_value(&direct)
                .unwrap()
                .get("environment_summary")
                .is_none()
        );
        direct.normalize();
        assert_eq!(direct.environment_summary, None);

        let fixture = LedgerFixture::new();
        let mut owner = fixture.owner();
        let source = create_source_and_ledger(&mut owner);
        let proposal = owner
            .propose_experiment_ledger(
                "propose-blank",
                ExperimentLedgerPropose {
                    material_id: "ledger-1".into(),
                    base_version: "1".into(),
                    entry_id: None,
                    values: base_values(Some("   ".into())),
                    change_note: "Blank environment collapses cleanly".into(),
                    origin: None,
                    sources: vec![source],
                    revises_proposal_id: None,
                },
            )
            .unwrap();
        assert_eq!(proposal.request.values.environment_summary, None);
        assert!(
            serde_json::to_value(&proposal).unwrap()["request"]["values"]
                .get("environment_summary")
                .is_none()
        );

        let accepted = owner
            .accept_experiment_ledger(
                "accept-blank",
                ExperimentLedgerAccept {
                    proposal_id: proposal.proposal_id,
                    expected_version: "1".into(),
                    change_note: "Accept normalized blank environment".into(),
                },
            )
            .unwrap();
        let text = accepted.content.text.as_deref().unwrap();
        assert!(!text.contains("\"environment_summary\""));
        assert!(!text.contains("| 环境 |"));
        let decoded = experiment_ledger_document(&accepted).unwrap();
        assert_eq!(
            decoded.entries[0].history[0].values.environment_summary,
            None
        );
    }

    #[test]
    fn overlong_and_control_char_environment_summary_are_rejected() {
        let exact_ascii = "a".repeat(EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS);
        assert!(base_values(Some(exact_ascii)).validate().is_ok());

        let exact_unicode = "环".repeat(EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS);
        assert!(base_values(Some(exact_unicode)).validate().is_ok());

        let overlong_ascii = "a".repeat(EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS + 1);
        assert_eq!(
            base_values(Some(overlong_ascii.clone())).validate(),
            Err(E::InvalidInput)
        );

        let overlong_unicode = "环".repeat(EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS + 1);
        assert_eq!(
            base_values(Some(overlong_unicode)).validate(),
            Err(E::InvalidInput)
        );

        for invalid in [
            "RTX 4090\nCUDA 12.4",
            "RTX 4090\rCUDA 12.4",
            "RTX 4090\tCUDA 12.4",
            "RTX 4090\0CUDA 12.4",
            "\x07RTX 4090",
        ] {
            assert_eq!(
                base_values(Some(invalid.into())).validate(),
                Err(E::InvalidInput),
                "control character input must be rejected: {invalid:?}"
            );
        }

        let fixture = LedgerFixture::new();
        let mut owner = fixture.owner();
        let source = create_source_and_ledger(&mut owner);
        let rejected = owner.propose_experiment_ledger(
            "propose-overlong",
            ExperimentLedgerPropose {
                material_id: "ledger-1".into(),
                base_version: "1".into(),
                entry_id: None,
                values: base_values(Some(overlong_ascii)),
                change_note: "Should be rejected".into(),
                origin: None,
                sources: vec![source.clone()],
                revises_proposal_id: None,
            },
        );
        assert_eq!(rejected, Err(E::InvalidInput));

        let rejected_control = owner.propose_experiment_ledger(
            "propose-control",
            ExperimentLedgerPropose {
                material_id: "ledger-1".into(),
                base_version: "1".into(),
                entry_id: None,
                values: base_values(Some("RTX 4090\nCUDA 12.4".into())),
                change_note: "Should reject control char".into(),
                origin: None,
                sources: vec![source],
                revises_proposal_id: None,
            },
        );
        assert_eq!(rejected_control, Err(E::InvalidInput));
    }

    #[test]
    fn ledger_tool_schema_and_permission_summary_support_optional_environment_summary() {
        for role in [MessageAuthor::Coordinator, MessageAuthor::Executor] {
            let tools = ledger_tool_descriptions(role);
            let propose = tools
                .iter()
                .find(|tool| tool["name"] == "lab_propose_experiment_ledger")
                .expect("propose tool must be present");
            let values_schema = &propose["inputSchema"]["properties"]["values"];
            let env_schema = &values_schema["properties"]["environment_summary"];
            assert_eq!(env_schema["type"], json!(["string", "null"]));
            assert_eq!(
                env_schema["maxLength"],
                json!(EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS)
            );
            let required = values_schema["required"].as_array().unwrap();
            assert!(
                !required
                    .iter()
                    .any(|field| field == "environment_summary"),
                "environment_summary must remain optional in tool schema"
            );
        }

        let valid_payload = |env: Option<Value>| {
            let mut values = json!({
                "experiment": "SparseAttn",
                "metric": "accuracy",
                "value": "0.913",
                "unit": "%",
                "statistic": "mean",
                "conditions": "seed=42",
                "conclusion": ""
            });
            if let Some(env) = env {
                values["environment_summary"] = env;
            }
            json!({
                "material_id": "ledger-1",
                "base_version": "1",
                "entry_id": null,
                "values": values,
                "change_note": "Record result",
                "origin": null,
                "sources": [{"material_id": "source-report", "version": "1"}],
                "revises_proposal_id": null
            })
        };

        assert!(
            ledger_permission_summary(
                "mcp__prismlab__lab_propose_experiment_ledger",
                &valid_payload(None)
            )
            .is_some()
        );
        assert!(
            ledger_permission_summary(
                "mcp__prismlab__lab_propose_experiment_ledger",
                &valid_payload(Some(json!("   ")))
            )
            .is_some()
        );
        assert!(
            ledger_permission_summary(
                "mcp__prismlab__lab_propose_experiment_ledger",
                &valid_payload(Some(json!("RTX 4090 · CUDA 12.4 · PyTorch 2.5")))
            )
            .is_some()
        );
        assert!(
            ledger_permission_summary(
                "mcp__prismlab__lab_propose_experiment_ledger",
                &valid_payload(Some(json!(
                    "a".repeat(EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS + 1)
                )))
            )
            .is_none()
        );
        assert!(
            ledger_permission_summary(
                "mcp__prismlab__lab_propose_experiment_ledger",
                &valid_payload(Some(json!("RTX 4090\nCUDA 12.4")))
            )
            .is_none()
        );
    }
}
