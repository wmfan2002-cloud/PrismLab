import type { MaterialAuthor, MaterialOrigin, MaterialRef, MaterialView } from './types';

export type ExperimentLedgerValues = {
  experiment: string; metric: string; value: string; unit: string | null; statistic: string | null;
  conditions: string; conclusion: string;
  environment_summary?: string | null;
};
export type ExperimentLedgerActor = { actor: MaterialAuthor; project_id: string; conversation_id: string; source_turn_id: string | null; at_ms: string };
export type ExperimentLedgerSource = {
  project_id: string; conversation_id: string; material: MaterialRef; title: string;
  origin: MaterialOrigin | null; shared_source: MaterialView['shared_source'];
};
export type ExperimentLedgerChange = {
  proposal_id: string; values: ExperimentLedgerValues; change_note: string; acceptance_note: string;
  base: MaterialRef; result: MaterialRef; proposed_by: ExperimentLedgerActor; accepted_by: ExperimentLedgerActor;
  origin: (MaterialOrigin & { environment_summary?: string | null }) | null;
  environment_summary?: string | null;
  sources: ExperimentLedgerSource[];
};
export type ExperimentLedgerEntry = { entry_id: string; history: ExperimentLedgerChange[] };
export type ExperimentLedgerDocument = { schema: 'prismlab.experiment-ledger.v1'; created_by: ExperimentLedgerActor; entries: ExperimentLedgerEntry[] };
export type ExperimentLedgerPropose = {
  material_id: string; base_version: string; entry_id: string | null; values: ExperimentLedgerValues;
  change_note: string; origin: MaterialOrigin | null; sources: MaterialRef[]; revises_proposal_id: string | null;
};
export type ExperimentLedgerDecision = {
  outcome: 'accepted' | 'declined' | 'superseded'; decided_by: ExperimentLedgerActor; change_note: string;
  material: MaterialRef | null; superseded_by: string | null;
};
export type ExperimentLedgerProposal = {
  proposal_id: string; request: ExperimentLedgerPropose; entry_id: string; proposed_by: ExperimentLedgerActor;
  sources: ExperimentLedgerSource[]; decision: ExperimentLedgerDecision | null;
  coordinator_notice: string | null;
};
export type ExperimentLedgerView = {
  material: MaterialView; document: ExperimentLedgerDocument; proposals: ExperimentLedgerProposal[];
  proposals_total: number; proposals_pending: number; proposals_next_after: string | null;
  pending_command_id: string | null; max_utf8_bytes: number;
};
export type ExperimentLedgerList = { items: MaterialView[]; pending: { command_id: string; material_id: string; title: string; action: string }[] };

const MARKER = '<!-- prismlab:experiment-ledger:v1 -->\n';
const DATA_START = '\n```prismlab-experiment-ledger\n';
export function isManagedExperimentLedger(value: MaterialView) { return value.kind === 'markdown' && !!value.content.text?.startsWith(MARKER); }

/** Decode the exact saved document, not a reconstruction from its display table. */
export function experimentLedgerDocument(value: MaterialView): ExperimentLedgerDocument {
  const text = value.content.text;
  if (!isManagedExperimentLedger(value) || !text?.endsWith('\n```\n')) throw new Error('此版本没有完整的结构化台账记录，请重新读取确切版本。');
  const index = text.lastIndexOf(DATA_START);
  if (index < 0) throw new Error('台账的结构化记录缺失，请从原保存版本核对。');
  const document = JSON.parse(text.slice(index + DATA_START.length, -5)) as ExperimentLedgerDocument;
  if (document.schema !== 'prismlab.experiment-ledger.v1' || !Array.isArray(document.entries) || document.entries.some(entry => !entry.entry_id || !Array.isArray(entry.history) || !entry.history.length || entry.history.some(change => !change || !change.values || typeof change.values.experiment !== 'string' || typeof change.values.metric !== 'string' || typeof change.values.value !== 'string' || typeof change.values.conditions !== 'string' || typeof change.values.conclusion !== 'string' || !change.proposed_by?.actor || !change.accepted_by?.actor || !change.base || !change.result || !Array.isArray(change.sources)))) throw new Error('此台账的记录结构不可读，请重新读取确切版本。');
  return document;
}

export const EMPTY_LEDGER_VALUES: ExperimentLedgerValues = { experiment: '', metric: '', value: '', unit: null, statistic: null, conditions: '', conclusion: '' };
export function experimentLedgerIssue(values: ExperimentLedgerValues, note: string, sources: MaterialRef[]) {
  for (const [label, value, bytes] of [['实验名称', values.experiment, 800], ['指标', values.metric, 800], ['数值原文', values.value, 4096]] as const) {
    if (!value.trim()) return `请填写${label}。`;
    if (new TextEncoder().encode(value).length > bytes) return `${label}超过 ${bytes} 字节，请保留关键原文。`;
  }
  for (const [label, value, bytes] of [['单位', values.unit, 4096], ['统计口径', values.statistic, 4096], ['条件', values.conditions, 8192], ['结论', values.conclusion, 8192]] as const) {
    if (value && new TextEncoder().encode(value).length > bytes) return `${label}超过 ${bytes} 字节。`;
  }
  if (values.unit !== null && !values.unit.trim()) return '单位请填写原声明；未声明时留空。';
  if (values.statistic !== null && !values.statistic.trim()) return '统计口径请填写原声明；未声明时留空。';
  if (!note.trim()) return '请填写追加或更正的理由。';
  if (new TextEncoder().encode(note).length > 4096) return '改动理由最多 4 KiB。';
  if (!sources.length) return '请选择至少一份确切材料版本作为结果依据。';
  if (sources.length > 32) return '每个提案最多选择 32 份确切材料版本。';
  return null;
}
