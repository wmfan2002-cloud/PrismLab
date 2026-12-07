import { describe, expect, it } from 'vitest';
import type { CriterionAssessment } from '../api';
import { reviewAssessments, reviewIssue } from './reviewFields';
const assessment = (verdict: CriterionAssessment['verdict'], detail: string, criterion_index = 0): CriterionAssessment => ({ criterion_index, verdict, evidence: [{ source: 'user_confirmation', detail }] });
describe('review form contract', () => {
  it('keeps unassessed criteria absent, trims evidence and preserves actual verdict/source/index', () => {
    expect(reviewAssessments([assessment('uncertain', '  '), assessment('uncertain', ' 需要核实单位 ', 1), assessment('not_satisfied', ' 缺少基线 ', 2)])).toEqual([assessment('uncertain', '需要核实单位', 1), assessment('not_satisfied', '缺少基线', 2)]);
  });
  it('requires satisfied conclusions and evidence for acceptance', () => {
    expect(reviewIssue('accepted', [assessment('uncertain', '有检查报告')], '说明')?.field).toBe('verdict-0');
    expect(reviewIssue('accepted', [assessment('not_satisfied', '尚缺检查')], '说明')?.field).toBe('verdict-0');
    expect(reviewIssue('accepted', [assessment('satisfied', '  ')], '说明')?.field).toBe('evidence-0');
    expect(reviewIssue('accepted', [assessment('satisfied', '核对报告')], '说明')).toBeNull();
  });
  it.each(['needs_evidence', 'rework'] as const)('permits %s rationale alone and never drops an explicit unsupported verdict', outcome => {
    expect(reviewIssue(outcome, [assessment('uncertain', '')], '补充单位')).toBeNull();
    expect(reviewIssue(outcome, [assessment('not_satisfied', '')], '补充单位')?.field).toBe('evidence-0');
    expect(reviewAssessments([assessment('not_satisfied', '')])).toEqual([assessment('not_satisfied', '')].map(item => ({ ...item, evidence: [] })));
    expect(reviewIssue(outcome, [assessment('not_satisfied', '结果表缺少计时单位')], '补充单位')).toBeNull();
  });
  it('locates rationale and respects actual UTF-8 limits for both fields', () => {
    expect(reviewIssue('needs_evidence', [], ' \n ')?.field).toBe('rationale');
    expect(reviewIssue('needs_evidence', [], 'a'.repeat(16384))).toBeNull();
    expect(reviewIssue('needs_evidence', [], '中'.repeat(5462))?.field).toBe('rationale');
    expect(reviewIssue('accepted', [assessment('satisfied', 'a'.repeat(16384))], '说明')).toBeNull();
    expect(reviewIssue('accepted', [assessment('satisfied', '中'.repeat(5462))], '说明')?.field).toBe('evidence-0');
  });
});
