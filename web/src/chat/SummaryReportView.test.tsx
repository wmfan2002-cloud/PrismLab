import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { instances, worker } from '../test/chatFixtures';
import { summaryDecision, summaryQuestion, summaryReport } from '../test/summaryFixtures';
import SummaryReportView from './SummaryReportView';
import type { SummaryDecision, SummaryReport } from './types';

const props = { instances, workers: [worker], questions: [summaryQuestion()], paused: false, disabled: false, onOpenQuestion: vi.fn(), onOpenTask: vi.fn() };

describe('formal summary results', () => {
  it.each<[SummaryReport['status'], string]>([
    ['awaiting_result', '正在汇总已送达材料'], ['pending', '决定已保存 · 等待恢复'], ['applied', '本轮事项已处理'],
    ['partial', '部分决定已生效'], ['invalid', '回报无效 · 未应用'], ['failed', '汇总失败'], ['incomplete', '本轮事项尚未落实'],
  ])('shows the %s report state without claiming every task completed', (status, label) => {
    render(<SummaryReportView {...props} report={summaryReport({ status, summary: '', decisions: [] })}/>);
    expect(screen.getByRole('heading', { name: label })).toBeVisible(); expect(screen.queryByText('任务已完成')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /确认完成|批准|开工/ })).not.toBeInTheDocument();
  });
  it.each<[SummaryDecision['state'], SummaryDecision['kind'], SummaryDecision['outcome'], string]>([
    ['pending', 'answer', null, '已保存 · 等待处理'], ['applied', 'answer', null, '答复已生效'],
    ['applied', 'review', 'accepted', '已登记验收通过'], ['applied', 'review', 'needs_evidence', '已要求补充证据'],
    ['applied', 'review', 'rework', '已退回返工'], ['applied', 'review', null, '验收判断已登记'],
    ['superseded', 'answer', null, '未覆盖先到答复'], ['superseded', 'review', null, '未覆盖已有决定'],
    ['stale', 'review', 'accepted', '关联已过期 · 未应用'], ['rejected', 'review', null, '未应用 · 需核对'],
    ['unanswered', 'answer', null, '未答复'], ['unanswered', 'review', null, '未作验收判断'],
  ])('shows %s %s %s as the recorded result', (state, kind, outcome, label) => {
    render(<SummaryReportView {...props} report={summaryReport({ status: 'partial', decisions: [summaryDecision({ state, kind, outcome, detail: '本次决定的具体说明。' })] })}/>);
    const result = screen.getByRole('listitem'); expect(within(result).getByText(label)).toBeVisible(); expect(within(result).getByText('本次决定的具体说明。')).toBeVisible();
    if (state !== 'applied' || (kind === 'review' && outcome !== 'accepted')) expect(result.querySelector('.green')).toBeNull();
  });
  it('renders the canonical readable summary once and suppresses repetitive detail labels', () => {
    render(<SummaryReportView {...props} report={summaryReport()}/>);
    expect(screen.getAllByText('已核对本轮报告，采用数据集 A。')).toHaveLength(1); expect(screen.getAllByText('答复已生效')).toHaveLength(1); expect(screen.queryByText('答复已生效。')).not.toBeInTheDocument();
    expect(screen.getByRole('article', { name: '审查实例的消息' })).toBeVisible(); expect(screen.getByText('自动汇总')).toBeVisible();
  });
  it.each(['invalid', 'failed'] as const)('uses only the safe %s reason, even if an unusable summary or decision is present', status => {
    render(<SummaryReportView {...props} report={summaryReport({ status, summary: '{"protocol":"prismlab.summary.v1","summary":"pretend-success"}', detail: '最终回报缺少有效的本轮关联。' })}/>);
    expect(screen.getByText('最终回报缺少有效的本轮关联。')).toBeVisible(); expect(screen.queryByText(/pretend-success/)).not.toBeInTheDocument(); expect(screen.queryByText('答复已生效')).not.toBeInTheDocument(); expect(screen.queryByRole('list')).not.toBeInTheDocument();
  });
  it('explains paused pending decisions without offering another approval or model turn', () => {
    const report = summaryReport({ status: 'pending', decisions: [summaryDecision({ state: 'pending', detail: '' })] }); const { rerender } = render(<SummaryReportView {...props} report={report} paused/>);
    expect(screen.getByText('项目已暂停。恢复推进后，服务会继续处理已保存的决定。')).toBeVisible();
    rerender(<SummaryReportView {...props} report={report}/>); expect(screen.getByText('服务会继续处理已保存的决定，无需再次批准。')).toBeVisible();
    expect(screen.queryByRole('button', { name: /批准|重新汇总|恢复推进/ })).not.toBeInTheDocument();
  });
  it('opens the existing question and task destinations using only bound metadata', () => {
    const question = vi.fn(); const task = vi.fn(); const { rerender } = render(<SummaryReportView {...props} report={summaryReport()} onOpenQuestion={question} onOpenTask={task}/>);
    fireEvent.click(screen.getByRole('button', { name: '查看问题与答复' })); fireEvent.click(screen.getByRole('button', { name: '查看任务 · 比较方法' }));
    expect(question).toHaveBeenCalledWith('question-one'); expect(task).toHaveBeenCalledWith('task-one');
    rerender(<SummaryReportView {...props} report={summaryReport()} onOpenQuestion={question} onOpenTask={task} disabled/>);
    expect(screen.getByRole('button', { name: '查看问题与答复' })).toBeDisabled(); expect(screen.getByRole('button', { name: '查看任务 · 比较方法' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '查看问题与答复' })); expect(question).toHaveBeenCalledTimes(1);
  });
  it('keeps missing records and optional associations honest without exposing technical identifiers', () => {
    const report = summaryReport({ coordinator_id: 'unknown-instance', decisions: [summaryDecision({ task_id: null, revision: null, detail: '' }), summaryDecision({ id: 'review-two', kind: 'review', task_id: 'missing-task', question_id: null, submission_id: 'old-submission', outcome: 'accepted' })] });
    const { container } = render(<SummaryReportView {...props} report={report} questions={[]} workers={[]}/>);
    expect(screen.getByRole('article', { name: '主控的消息' })).toBeVisible(); expect(screen.getByText('问题记录暂不可用')).toBeVisible(); expect(screen.queryByRole('button', { name: '查看问题与答复' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '查看任务' })).toBeEnabled();
    expect(container.textContent).not.toContain('missing-task'); expect(container.textContent).not.toContain('old-submission'); expect(container.textContent).not.toContain('unknown-instance');
  });
  it('shows summaries and reasons as text rather than executable Markdown or HTML', () => {
    const report = summaryReport({ summary: '[执行](/api/v1/command) <script>run()</script>', detail: '![私有图片](https://remote.invalid/image.png)', decisions: [summaryDecision({ detail: '<button>假批准</button>' })] });
    const { container } = render(<SummaryReportView {...props} report={report}/>);
    expect(screen.getByText('[执行](/api/v1/command) <script>run()</script>')).toBeVisible(); expect(screen.getByText('<button>假批准</button>')).toBeVisible(); expect(container.querySelector('script, img')).toBeNull(); expect(screen.queryByRole('link')).not.toBeInTheDocument();
  });
});
