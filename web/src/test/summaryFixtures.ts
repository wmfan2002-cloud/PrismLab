import type { QuestionRecord, SummaryDecision, SummaryReport } from '../chat/types';

export function summaryDecision(overrides: Partial<SummaryDecision> = {}): SummaryDecision {
  return { id: 'decision-one', kind: 'answer', question_id: 'question-one', task_id: 'task-one', submission_id: null, revision: 1, outcome: null, state: 'applied', detail: '答复已生效。', ...overrides };
}
export function summaryReport(overrides: Partial<SummaryReport> = {}): SummaryReport {
  return { turn_id: 'summary-turn-one', sequence: '1', coordinator_id: 'claude-one', status: 'applied', summary: '已核对本轮报告，采用数据集 A。', detail: null, decisions: [summaryDecision()], ...overrides };
}
export function summaryQuestion(overrides: Partial<QuestionRecord> = {}): QuestionRecord {
  return { id: 'question-one', task_id: 'task-one', run_id: 'run-one', instance_id: 'codex-one', revision: 1, dependent_work: '数据准备', question: '采用哪个数据集？', answer: null, answered_by: null, answers: [], ...overrides };
}
