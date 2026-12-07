import type { CriterionAssessment, ReviewOutcome } from '../api';

export type ReviewIssue = { field: 'rationale' | `verdict-${number}` | `evidence-${number}`; message: string };
const tooLong = (value: string) => new TextEncoder().encode(value.trim()).length > 16384;

export function reviewIssue(outcome: ReviewOutcome, assessments: CriterionAssessment[], reason: string): ReviewIssue | null {
  for (const item of assessments) {
    const index = item.criterion_index;
    if (outcome === 'accepted' && item.verdict !== 'satisfied') return { field: `verdict-${index}`, message: '通过验收前须确认此项已满足。' };
    const evidence = item.evidence.filter(evidence => evidence.detail.trim());
    if (!evidence.length && (outcome === 'accepted' || item.verdict !== 'uncertain')) return { field: `evidence-${index}`, message: '请填写此项依据。' };
    if (evidence.some(evidence => tooLong(evidence.detail))) return { field: `evidence-${index}`, message: '单项依据最多 16384 字节，请缩短。' };
  }
  if (!reason.trim()) return { field: 'rationale', message: '请填写验收说明。' };
  if (tooLong(reason)) return { field: 'rationale', message: '验收说明最多 16384 字节，请缩短后提交。' };
  return null;
}

/** Unassessed criteria stay absent; a supplied verdict must still have evidence. */
export function reviewAssessments(assessments: CriterionAssessment[]): CriterionAssessment[] {
  return assessments.map(item => ({ ...item, evidence: item.evidence.filter(evidence => evidence.detail.trim()).map(evidence => ({ ...evidence, detail: evidence.detail.trim() })) }))
    .filter(item => item.verdict !== 'uncertain' || item.evidence.length > 0);
}
