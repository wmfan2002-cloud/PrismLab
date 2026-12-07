use std::collections::BTreeSet;

use prismlab_application::{MaterialDraft, MaterialSource, MaterialView};

use super::{E, EXPERIMENT_LEDGER_BYTES, ExperimentLedgerDocument};

const MARKER: &str = "<!-- prismlab:experiment-ledger:v1 -->\n";
const SCHEMA: &str = "prismlab.experiment-ledger.v1";
const DATA_START: &str = "\n```prismlab-experiment-ledger\n";

pub fn is_managed_experiment_ledger(material: &MaterialView) -> bool {
    material.kind == "markdown"
        && material
            .content
            .text
            .as_ref()
            .is_some_and(|text| text.starts_with(MARKER))
}

/// Called only by ordinary material writes, never by the trusted ledger writer
/// or publication import. Free-form experiment categories stay unrestricted.
pub fn validate_ordinary_ledger_write(
    current: Option<&MaterialView>,
    draft: &MaterialDraft,
) -> Result<(), E> {
    if current.is_some_and(is_managed_experiment_ledger)
        || matches!(&draft.content, MaterialSource::Markdown { text } if text.starts_with(MARKER))
    {
        Err(E::ExperimentLedgerManaged)
    } else {
        Ok(())
    }
}

pub fn experiment_ledger_document(material: &MaterialView) -> Result<ExperimentLedgerDocument, E> {
    if !is_managed_experiment_ledger(material) {
        return Err(E::InvalidInput);
    }
    let text = material.content.text.as_deref().ok_or(E::CorruptStore)?;
    let (_, json) = text.rsplit_once(DATA_START).ok_or(E::CorruptStore)?;
    let json = json.strip_suffix("\n```\n").ok_or(E::CorruptStore)?;
    let document: ExperimentLedgerDocument =
        serde_json::from_str(json).map_err(|_| E::CorruptStore)?;
    validate(&document)?;
    Ok(document)
}

pub(super) fn empty(created_by: super::ExperimentLedgerActor) -> ExperimentLedgerDocument {
    ExperimentLedgerDocument {
        schema: SCHEMA.into(),
        created_by,
        entries: Vec::new(),
    }
}

fn cell(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', "<br>")
}

pub(super) fn render(document: &ExperimentLedgerDocument) -> Result<String, E> {
    validate(document)?;
    let show_environment = document.entries.iter().any(|entry| {
        entry
            .history
            .last()
            .and_then(|change| change.values.environment_summary.as_deref())
            .is_some_and(|env| !env.trim().is_empty())
    });
    let mut text = if show_environment {
        format!(
            "{MARKER}# 实验台账\n\n## 指标与结果\n\n| 实验 | 指标 | 数值 | 单位 | 统计口径 | 条件 | 环境 |\n| --- | --- | --- | --- | --- | --- | --- |\n"
        )
    } else {
        format!(
            "{MARKER}# 实验台账\n\n## 指标与结果\n\n| 实验 | 指标 | 数值 | 单位 | 统计口径 | 条件 |\n| --- | --- | --- | --- | --- | --- |\n"
        )
    };
    for entry in &document.entries {
        let value = &entry.history.last().ok_or(E::CorruptStore)?.values;
        if show_environment {
            text.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} |\n",
                cell(&value.experiment),
                cell(&value.metric),
                cell(&value.value),
                cell(value.unit.as_deref().unwrap_or("")),
                cell(value.statistic.as_deref().unwrap_or("")),
                cell(&value.conditions),
                cell(
                    value
                        .environment_summary
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                )
            ));
        } else {
            text.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                cell(&value.experiment),
                cell(&value.metric),
                cell(&value.value),
                cell(value.unit.as_deref().unwrap_or("")),
                cell(value.statistic.as_deref().unwrap_or("")),
                cell(&value.conditions)
            ));
        }
    }
    text.push_str("\n## 结论\n\n");
    for entry in &document.entries {
        let value = &entry.history.last().ok_or(E::CorruptStore)?.values;
        if !value.conclusion.is_empty() {
            text.push_str(&format!(
                "- {} · {}：{}\n",
                cell(&value.experiment),
                cell(&value.metric),
                cell(&value.conclusion)
            ));
        }
    }
    text.push_str("\n结构化记录保留每项原值、更正理由、提案与采纳身份及准确材料来源。\n");
    text.push_str(DATA_START);
    text.push_str(&serde_json::to_string(document).map_err(|_| E::Storage)?);
    text.push_str("\n```\n");
    if text.len() > EXPERIMENT_LEDGER_BYTES {
        return Err(E::ExperimentLedgerCapacity);
    }
    Ok(text)
}

fn validate(document: &ExperimentLedgerDocument) -> Result<(), E> {
    if document.schema != SCHEMA || document.entries.len() > 1000 {
        return Err(E::CorruptStore);
    }
    actor(&document.created_by, false)?;
    let mut entries = BTreeSet::new();
    for entry in &document.entries {
        if !entries.insert(&entry.entry_id) || entry.history.is_empty() {
            return Err(E::CorruptStore);
        }
        crate::valid_id(&entry.entry_id).map_err(|_| E::CorruptStore)?;
        for change in &entry.history {
            change.values.validate().map_err(|_| E::CorruptStore)?;
            crate::valid_id(&change.proposal_id).map_err(|_| E::CorruptStore)?;
            super::text(&change.change_note, 4096, false).map_err(|_| E::CorruptStore)?;
            super::text(&change.acceptance_note, 4096, false).map_err(|_| E::CorruptStore)?;
            actor(&change.proposed_by, true)?;
            actor(&change.accepted_by, false)?;
            super::reference(&change.base.material_id, &change.base.version)
                .map_err(|_| E::CorruptStore)?;
            super::reference(&change.result.material_id, &change.result.version)
                .map_err(|_| E::CorruptStore)?;
            if change.base.material_id != change.result.material_id
                || change
                    .base
                    .version
                    .parse::<u64>()
                    .ok()
                    .and_then(|version| version.checked_add(1))
                    .map(|version| version.to_string())
                    .as_deref()
                    != Some(change.result.version.as_str())
                || change.sources.is_empty()
                || change.sources.len() > super::EXPERIMENT_LEDGER_SOURCES
            {
                return Err(E::CorruptStore);
            }
            for source in &change.sources {
                super::reference(&source.material.material_id, &source.material.version)
                    .map_err(|_| E::CorruptStore)?;
                crate::valid_id(&source.project_id).map_err(|_| E::CorruptStore)?;
                crate::valid_id(&source.conversation_id).map_err(|_| E::CorruptStore)?;
            }
        }
    }
    Ok(())
}

fn actor(actor: &super::ExperimentLedgerActor, executor: bool) -> Result<(), E> {
    crate::valid_id(&actor.project_id).map_err(|_| E::CorruptStore)?;
    crate::valid_id(&actor.conversation_id).map_err(|_| E::CorruptStore)?;
    let valid_role = matches!(actor.actor.role.as_str(), "user" | "coordinator")
        || (executor && actor.actor.role == "executor");
    if actor.at_ms.parse::<u64>().is_err() || !valid_role {
        return Err(E::CorruptStore);
    }
    Ok(())
}
