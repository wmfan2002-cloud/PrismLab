import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { Submission, TaskReview } from './api';
import { task, requirements } from './test/fixtures';
import { instances } from './test/chatFixtures';
import { configuredRun } from './test/customizationFixtures';
import SubmissionHistory from './SubmissionHistory';

const first: Submission = { id: 's1', run_id: 'run-one', revision: 1, summary: '第一次提交的来源核对', artifacts: ['report.md'], checks: ['核对来源'], remaining_work: ['补充对照'] };
const second: Submission = { ...first, id: 's2', revision: 2, summary: '第二版补证结果', artifacts: [], checks: [], remaining_work: [] };
const review: TaskReview = { id: 'review-one', submission_id: first.id, revision: 1, actor: { kind: 'user', instance_id: null }, outcome: 'needs_evidence', rationale: '对照证据尚不完整', assessments: [{ criterion_index: 0, verdict: 'uncertain', evidence: [{ source: 'executor_report', detail: 'report.md 的自报核对' }] }] };
function history() {
  const original = task().current_revision; const current = { ...original, number: 2, requirements: { ...requirements, acceptance_criteria: ['新版验收标准'] } };
  return task({ current_revision: current, revisions: [original, current], runs: [configuredRun({ id: 'run-one' })], submissions: [first, second], reviews: [review], current_review_candidate_id: second.id });
}

describe('submission and review history', () => {
  it('keeps stable submission numbers, saved evidence and original requirements together', () => {
    render(<SubmissionHistory task={history()} runId="run-one" instances={instances}/>);
    const records = within(screen.getByRole('region', { name: '正式提交与验收' })).getAllByRole('article', { name: /^提交 / });
    expect(records.map(item => item.getAttribute('aria-label'))).toEqual(['提交 2 · r2', '提交 1 · r1']);
    const old = within(records[1]); expect(old.getByText('report.md')).toBeVisible(); expect(old.getByText('核对来源')).toBeVisible(); expect(old.getByText('补充对照')).toBeVisible();
    expect(old.getByText(review.rationale)).toBeVisible(); fireEvent.click(old.getByText('逐项验收依据 · 1 条'));
    expect(old.getByText('结论有来源：尚不确定')).toBeVisible(); expect(old.getByText('执行者报告：report.md 的自报核对')).toBeVisible(); expect(old.queryByText(/新版验收标准/)).not.toBeInTheDocument();
    fireEvent.click(old.getByText('提交时要求 · r1')); expect(old.getByText('阅读现有材料，不执行实验。')).toBeVisible();
    expect(within(records[0]).getByText('当前待验收')).toBeVisible(); expect(within(records[0]).getByText('未列出产物')).toBeVisible(); expect(within(records[0]).getByText('未报告检查')).toBeVisible();
  });
  it('marks current acceptance only by its saved identity and leaves reopened acceptance historical', () => {
    const accepted: TaskReview = { ...review, outcome: 'accepted', actor: { kind: 'coordinator', instance_id: 'codex-one' } };
    const current = { ...history(), reviews: [accepted], current_review_candidate_id: first.id, current_acceptance_id: accepted.id };
    const view = render(<SubmissionHistory task={current} instances={instances}/>);
    expect(screen.getByText('当前验收依据')).toBeVisible(); expect(screen.queryByText('当前待验收')).not.toBeInTheDocument(); expect(screen.getByText('主控验收 · 分析实例')).toBeVisible();
    view.rerender(<SubmissionHistory task={{ ...current, current_acceptance_id: null, current_review_candidate_id: null }}/>);
    expect(screen.queryByText('当前验收依据')).not.toBeInTheDocument(); expect(screen.getByText('历史结论')).toBeVisible(); expect(screen.getByText(review.rationale)).toBeVisible();
  });
  it('filters both submissions and reviews by exact Run while preserving all saved numbers', () => {
    const current = history(); current.submissions.push({ ...second, id: 's3', run_id: 'other-run', summary: '另一尝试结果' });
    current.reviews!.push({ ...review, id: 'other-review', submission_id: 's3', rationale: '另一尝试的结论' });
    render(<SubmissionHistory task={current} runId="other-run"/>);
    expect(screen.getByRole('article', { name: '提交 3 · r2' })).toBeVisible(); expect(screen.getByText('另一尝试的结论')).toBeVisible(); expect(screen.queryByText(first.summary)).not.toBeInTheDocument(); expect(screen.queryByText(review.rationale)).not.toBeInTheDocument();
  });
  it('does not replace missing requirement text with the current version or attribute unbound reviews to a Run', () => {
    const current = history(); current.revisions = [current.current_revision]; current.reviews!.push({ ...review, id: 'unbound', submission_id: 'absent', rationale: '缺少提交的历史结论', actor: { kind: 'coordinator', instance_id: null }, assessments: [{ criterion_index: 7, verdict: 'not_satisfied', evidence: [{ source: 'lab_observation', detail: '原始记录缺失' }, { source: 'user_confirmation', detail: '仍需核对' }] }] });
    const view = render(<SubmissionHistory task={current}/>); fireEvent.click(screen.getByText('提交时要求 · r1')); expect(screen.getByText('该提交对应的要求尚未载入，不能用当前要求替代。')).toBeVisible();
    expect(screen.getByText('待核对来源的验收记录')).toBeVisible(); const unbound = screen.getByText('缺少提交的历史结论').closest('article')!; fireEvent.click(within(unbound).getByText('逐项验收依据 · 1 条'));
    expect(within(unbound).getByText('标准 8（原文未载入）：未满足')).toBeVisible(); expect(within(unbound).getByText('Lab 观察：原始记录缺失')).toBeVisible(); expect(within(unbound).getByText('用户核实：仍需核对')).toBeVisible();
    view.rerender(<SubmissionHistory task={current} runId="run-one"/>); expect(screen.queryByText('缺少提交的历史结论')).not.toBeInTheDocument();
  });
  it('distinguishes an empty history from missing review metadata and exposes only the supplied action', () => {
    const view = render(<SubmissionHistory task={task()}/>); expect(screen.getByText('此任务尚无已保存的正式提交。')).toBeVisible();
    view.rerender(<SubmissionHistory task={task()} runId="missing"/>); expect(screen.getByText('此运行尚无已保存的正式提交。')).toBeVisible();
    view.rerender(<SubmissionHistory task={task({ submissions: [first] })} reviewAction={<button>实际验收入口</button>}/>);
    expect(screen.getByText('未提供验收记录。')).toBeVisible(); expect(screen.getByRole('button', { name: '实际验收入口' })).toBeVisible();
    view.rerender(<SubmissionHistory task={task({ submissions: [first], reviews: [] })}/>); expect(screen.getByText('尚无验收记录。')).toBeVisible(); expect(screen.queryByRole('button', { name: '实际验收入口' })).not.toBeInTheDocument();
  });
});
