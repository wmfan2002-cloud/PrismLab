use serde_json::{Value, json};

use super::{
    ExperimentLedgerAccept, ExperimentLedgerCreate, ExperimentLedgerDecline,
    ExperimentLedgerPropose,
};
use crate::MessageAuthor;

pub(crate) fn ledger_permission_summary(kind: &str, payload: &Value) -> Option<String> {
    let label = match kind {
        "mcp__prismlab__lab_experiment_ledger_list" => {
            if payload.as_object().is_none_or(|fields| !fields.is_empty()) {
                return None;
            }
            "读取本对话的实验台账列表和未决采纳"
        }
        "mcp__prismlab__lab_experiment_ledger_read" => {
            let value: super::ExperimentLedgerRead =
                serde_json::from_value(payload.clone()).ok()?;
            value.validate().ok()?;
            "读取确切实验台账版本及追加／更正提案"
        }
        "mcp__prismlab__lab_create_experiment_ledger" => {
            let value: ExperimentLedgerCreate = serde_json::from_value(payload.clone()).ok()?;
            crate::valid_id(&value.material_id).ok()?;
            super::text(&value.title, 800, false).ok()?;
            "创建本对话的空实验台账资料"
        }
        "mcp__prismlab__lab_propose_experiment_ledger" => {
            serde_json::from_value::<ExperimentLedgerPropose>(payload.clone())
                .ok()?
                .validate()
                .ok()?;
            "保存准确起始版本上的实验结果追加／更正提案，尚未改动台账"
        }
        "mcp__prismlab__lab_accept_experiment_ledger_proposal" => {
            serde_json::from_value::<ExperimentLedgerAccept>(payload.clone())
                .ok()?
                .validate()
                .ok()?;
            "采纳确切实验提案，生成台账新版本并保留旧值和来源"
        }
        "mcp__prismlab__lab_decline_experiment_ledger_proposal" => {
            let value: ExperimentLedgerDecline = serde_json::from_value(payload.clone()).ok()?;
            crate::valid_id(&value.proposal_id).ok()?;
            super::text(&value.change_note, 4096, false).ok()?;
            "记录不采纳实验提案的决定和理由，保留提案原文"
        }
        _ => return None,
    };
    Some(format!(
        "{label}（{kind}）\n{}",
        serde_json::to_string_pretty(payload).ok()?
    ))
}

pub(crate) fn ledger_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    if !matches!(role, MessageAuthor::Coordinator | MessageAuthor::Executor) {
        return vec![];
    }
    let values = json!({
        "type": "object",
        "properties": {
            "experiment": {"type": "string"},
            "metric": {"type": "string"},
            "value": {"type": "string", "description": "Literal reported value, never a calculated estimate."},
            "unit": {"type": ["string", "null"]},
            "statistic": {"type": ["string", "null"]},
            "conditions": {"type": "string"},
            "conclusion": {"type": "string"},
            "environment_summary": {
                "type": ["string", "null"],
                "maxLength": super::EXPERIMENT_LEDGER_ENVIRONMENT_SUMMARY_MAX_CHARS,
                "description": "Optional recorded hardware/OS/runtime provenance (for example, 'RTX 4090 · CUDA 12.4 · PyTorch 2.5'). Omit or set null when not actually observed; never fabricate."
            }
        },
        "required": ["experiment", "metric", "value", "unit", "statistic"],
        "additionalProperties": false
    });
    let reference = json!({"type":"object","properties":{"material_id":{"type":"string"},"version":{"type":"string"}},"required":["material_id","version"],"additionalProperties":false});
    let mut tools = vec![
        json!({"name":"lab_experiment_ledger_list","description":"List this conversation's managed experiment ledgers. Other conversations require explicit publication and import; no cross-conversation lookup.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"lab_experiment_ledger_read","description":"Read one exact saved ledger Material version, literal observations, their complete change/source history and a bounded proposal page. Continue with proposals_next_after while present. This is reading, not execution or adoption.","inputSchema":{"type":"object","properties":{"material_id":{"type":"string"},"version":{"type":"string"},"after":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":50}},"required":["material_id","version"],"additionalProperties":false}}),
        json!({"name":"lab_propose_experiment_ledger","description":"Propose one appended observation (entry_id null) or corrected entry on the exact current base_version. Preserve literal value, unit and reported statistic; include change_note and exact saved source Materials. Executor origin is bound to the current live Task/Run and sources must be its own output or explicitly adopted input. A proposal does not alter the ledger. After a conflict read the latest version, review differences, and submit a new proposal with revises_proposal_id; no silent rebasing.","inputSchema":{"type":"object","properties":{"material_id":{"type":"string"},"base_version":{"type":"string"},"entry_id":{"type":["string","null"]},"values":values,"change_note":{"type":"string"},"origin":{"type":["object","null"],"properties":{"task_id":{"type":"string"},"run_id":{"type":["string","null"]},"revision":{"type":"integer","minimum":1}},"required":["task_id","run_id","revision"],"additionalProperties":false},"sources":{"type":"array","minItems":1,"maxItems":32,"items":reference},"revises_proposal_id":{"type":["string","null"]}},"required":["material_id","base_version","entry_id","values","change_note","sources","origin","revises_proposal_id"],"additionalProperties":false}}),
    ];
    if role == MessageAuthor::Coordinator {
        tools.extend([
            json!({"name":"lab_create_experiment_ledger","description":"Create an empty versioned ledger Material in this conversation. Observations enter only through proposals and explicit acceptance.","inputSchema":{"type":"object","properties":{"material_id":{"type":"string"},"title":{"type":"string"}},"required":["material_id","title"],"additionalProperties":false}}),
            json!({"name":"lab_accept_experiment_ledger_proposal","description":"Accept one pending proposal only when its base is the exact expected current ledger version. Generates one immutable Material version; keeps previous values, proposal/acceptance reasons, actor, Task/Run and source versions. A changed base requires a reviewed new proposal; no auto-merge or scientific recalculation.","inputSchema":{"type":"object","properties":{"proposal_id":{"type":"string"},"expected_version":{"type":"string"},"change_note":{"type":"string"}},"required":["proposal_id","expected_version","change_note"],"additionalProperties":false}}),
            json!({"name":"lab_decline_experiment_ledger_proposal","description":"Decline one pending proposal with a recorded reason. Keeps the proposal and does not write a new ledger version.","inputSchema":{"type":"object","properties":{"proposal_id":{"type":"string"},"change_note":{"type":"string"}},"required":["proposal_id","change_note"],"additionalProperties":false}}),
        ]);
    }
    tools
}
