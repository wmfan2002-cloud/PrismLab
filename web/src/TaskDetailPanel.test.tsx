import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from './api';
import TaskDetailPanel from './TaskDetailPanel';
import { audit, requirements, task } from './test/fixtures';

function setup(current = task()) {
  const api = new ApiClient('k'); const readAudit = vi.spyOn(api, 'audit').mockResolvedValue({ items: [audit], next_after: null });
  const props = { task: current, api, connected: true, onClose: vi.fn(), onAction: vi.fn(), onFailure: vi.fn() };
  return { ...render(<TaskDetailPanel {...props}/>), props, readAudit };
}
function openActivity() { fireEvent.click(screen.getByRole('tab', { name: '历史' })); fireEvent.click(screen.getByRole('button', { name: '任务活动' })); }
describe('task evidence details', () => {
  it('shows a single run directly and preserves its exact identity in the disclosed facts', () => {
    setup(task({ runs: [{ id: 'exact-single-run', instance_id: 'reader', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: 'succeeded', review_closed: false }] }));
    fireEvent.click(screen.getByRole('tab', { name: '运行' }));
    expect(screen.queryByLabelText('查看运行')).not.toBeInTheDocument();
    expect(screen.getByText('正常退出')).toBeVisible();
    expect(screen.getByText('exact-single-run')).not.toBeVisible();
    fireEvent.click(screen.getByText('修订与运行标识'));
    expect(screen.getByText('exact-single-run')).toBeVisible();
    expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent(/^r1$/);
  });
  it('filters reviews by the selected run through submission identity, even when both attempts used the same revision', () => {
    const runs = ['run-a', 'run-b'].map(id => ({ id, instance_id: 'reader', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: 'succeeded' as const, review_closed: true }));
    const submissions = runs.map((run, index) => ({ id: `submission-${index}`, run_id: run.id, revision: 1, summary: `尝试 ${index + 1} 的结果`, artifacts: [], checks: [], remaining_work: [] }));
    const reviews = submissions.map((submission, index) => ({ id: `review-${index}`, submission_id: submission.id, revision: 1, actor: { kind: 'user' as const, instance_id: null }, outcome: 'rework' as const, rationale: `只属于尝试 ${index + 1} 的结论`, assessments: [] }));
    render(<TaskDetailPanel task={task({ runs, submissions, reviews })} api={new ApiClient('k')} connected initialRunId="run-a" onClose={vi.fn()} onAction={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText('只属于尝试 1 的结论')).toBeVisible(); expect(screen.queryByText('只属于尝试 2 的结论')).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('查看运行'), { target: { value: 'run-b' } });
    expect(screen.getByText('只属于尝试 2 的结论')).toBeVisible(); expect(screen.queryByText('只属于尝试 1 的结论')).not.toBeInTheDocument();
  });
  it('renders current requirements and original revision history with explicit reasons', () => {
    const previous = task(); const current = task({ coordinator_id: 'chief', current_revision: { number: 2, requirements: { ...requirements, goal: '更细致的目标' }, reason: '发现新材料' }, revisions: [previous.current_revision, { number: 2, requirements: { ...requirements, goal: '更细致的目标' }, reason: '发现新材料' }] });
    const { props } = setup(current);
    expect(screen.getByText('主控 助手名称未记录')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '修订要求' })); expect(props.onAction).toHaveBeenCalledWith('revise');
    fireEvent.click(screen.getByRole('tab', { name: '历史' })); expect(screen.getByText('发现新材料')).toBeVisible(); expect(screen.getByText('首次记录任务要求')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看当前完整要求' })); expect(screen.getByRole('tab', { name: '任务' })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByText('完整要求 · r2')).toHaveFocus(); expect(screen.getByText(requirements.work_scope)).toBeVisible();
    fireEvent.click(screen.getByLabelText('关闭任务详情')); expect(props.onClose).toHaveBeenCalled();
  });
  it('moves focus to the detail controls and supports Escape', () => {
    const { props } = setup();
    expect(screen.getByLabelText('关闭任务详情')).toHaveFocus();
    fireEvent.keyDown(screen.getByRole('complementary'), { key: 'Escape' }); expect(props.onClose).toHaveBeenCalled();
  });
  it('keeps keyboard focus inside the narrow detail overlay and restores the selected row on close', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    const opener = document.createElement('button'); opener.textContent = '打开任务'; document.body.appendChild(opener); opener.focus();
    const { unmount } = setup(); const close = screen.getByRole('button', { name: '关闭任务详情' }); const panel = screen.getByRole('complementary', { name: '任务详情' });
    expect(close).toHaveFocus(); const first = screen.getByRole('button', { name: '修订要求' }); first.focus(); fireEvent.keyDown(first, { key: 'Tab', shiftKey: true });
    expect(panel.contains(document.activeElement)).toBe(true); expect(first).not.toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: 'Tab' }); expect(first).toHaveFocus();
    unmount(); expect(opener).toHaveFocus(); opener.remove();
  });
  it('returns to the exact task row when the creating form has already closed', () => {
    const row = document.createElement('button'); row.dataset.taskId = 'task-one'; row.textContent = '新任务'; document.body.appendChild(row);
    const formButton = document.createElement('button'); document.body.appendChild(formButton); formButton.focus();
    const { unmount } = setup(); formButton.remove(); unmount();
    expect(row).toHaveFocus(); row.remove();
  });
  it('shows saved native facts separately from submissions and unconfirmed exits', () => {
    const current = task({ run_count: 3, submission_count: 2,
      runs: [
        { id: 'r1', instance_id: 'reader', dispatched_revision: 1, adopted_revisions: [1, 2], delivered: true, started: true, exit: 'succeeded', review_closed: true },
        { id: 'r2', instance_id: 'writer', dispatched_revision: 2, adopted_revisions: [], delivered: false, started: false, exit: null, review_closed: false },
        { id: 'r3', instance_id: 'tester', dispatched_revision: 2, adopted_revisions: [2], delivered: true, started: true, exit: 'interrupted', review_closed: false },
      ], submissions: [
        { id: 's1', run_id: 'r1', revision: 1, summary: '得到初步证据', artifacts: ['reports/result.md'], checks: ['核对原文'], remaining_work: ['扩大样本'] },
        { id: 's2', run_id: 'r1', revision: 2, summary: '补充材料', artifacts: [], checks: [], remaining_work: [] },
      ] });
    setup(current); fireEvent.click(screen.getByRole('tab', { name: '运行' }));
    expect(screen.getByText('未确认退出')).toBeVisible(); expect(screen.getByText('正常退出')).toBeVisible(); expect(screen.getByText('执行中断')).toBeVisible();
    expect(screen.getByText('reports/result.md')).toBeVisible(); expect(screen.getByText('核对原文')).toBeVisible(); expect(screen.getByText('扩大样本')).toBeVisible(); expect(screen.getByText('未报告检查')).toBeVisible();
  });
  it('shows an honest empty execution state and accessible keyboard tabs', () => {
    setup(); const taskTab = screen.getByRole('tab', { name: '任务' }); taskTab.focus();
    expect(screen.getAllByRole('tab').map(tab => tab.textContent)).toEqual(['任务', '运行', '交付', '历史']);
    fireEvent.keyDown(taskTab, { key: 'ArrowRight' }); expect(screen.getByRole('tab', { name: '运行' })).toHaveFocus(); expect(screen.getByText('还没有运行记录')).toBeVisible();
    fireEvent.keyDown(screen.getByRole('tab', { name: '运行' }), { key: 'ArrowRight' }); expect(screen.getByRole('tab', { name: '交付' })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole('tab', { name: '交付' }), { key: 'ArrowLeft' }); expect(screen.getByRole('tab', { name: '运行' })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole('tab', { name: '运行' }), { key: 'Home' }); expect(taskTab).toHaveFocus();
    fireEvent.keyDown(taskTab, { key: 'End' }); expect(screen.getByRole('tab', { name: '历史' })).toHaveFocus();
  });
  it('opens the requested historical run and never silently replaces a missing run', () => {
    const current = task({ runs: [{ id: 'known-run', instance_id: 'reader', dispatched_revision: 1, adopted_revisions: [], delivered: true, started: true, exit: 'succeeded', review_closed: true }] });
    render(<TaskDetailPanel task={current} api={new ApiClient('k')} connected initialRunId="missing-run" onClose={vi.fn()} onAction={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText('未找到来源运行，未切换到其他运行。')).toBeVisible();
    fireEvent.change(screen.getByLabelText('查看运行'), { target: { value: 'known-run' } });
    expect(screen.queryByText('未找到来源运行，未切换到其他运行。')).not.toBeInTheDocument();
    expect(screen.getByText('正常退出')).toBeVisible();
  });
  it('follows a new exact run target within the same mounted task', () => {
    const runs = ['run-a', 'run-b'].map(id => ({ id, instance_id: 'reader', dispatched_revision: 1, adopted_revisions: [], delivered: true, started: true, exit: 'succeeded' as const, review_closed: false }));
    const current = task({ runs }); const props = { task: current, api: new ApiClient('k'), connected: true, onClose: vi.fn(), onAction: vi.fn(), onFailure: vi.fn() };
    const view = render(<TaskDetailPanel {...props} initialRunId="run-a"/>); expect(screen.getByLabelText('查看运行')).toHaveValue('run-a');
    fireEvent.click(screen.getByRole('tab', { name: '任务' })); view.rerender(<TaskDetailPanel {...props} initialRunId="run-b"/>);
    expect(screen.getByRole('tab', { name: '运行' })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByLabelText('查看运行')).toHaveValue('run-b');
  });
  it('shows review conclusions against their original revision and preserves evidence provenance', () => {
    setup(task({ reviews: [{ id: 'review-one', submission_id: 'submission-one', revision: 1, actor: { kind: 'user', instance_id: null }, outcome: 'needs_evidence', rationale: '还需要补充对照', assessments: [{ criterion_index: 0, verdict: 'uncertain', evidence: [{ source: 'executor_report', detail: 'report.md 的自报结论' }] }] }] }));
    fireEvent.click(screen.getByRole('tab', { name: '运行' })); expect(screen.getByText('r1 · 需要补充证据')).toBeVisible(); fireEvent.click(screen.getByText('逐项验收依据 · 1 条')); expect(screen.getByText('执行者报告：report.md 的自报结论')).toBeVisible(); expect(screen.getByText('结论有来源：尚不确定')).toBeVisible();
  });
  it('loads bounded activity pages and retains stable operation details', async () => {
    const { readAudit } = setup(); readAudit.mockResolvedValueOnce({ items: [audit], next_after: '1' }).mockResolvedValueOnce({ items: [{ sequence: '2', command_id: 'c2', operation: 'future_operation', version: '2' }], next_after: null });
    openActivity(); expect(await screen.findByText('创建任务')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /加载更多活动/ })); expect(await screen.findByText('future_operation')).toBeVisible(); expect(readAudit).toHaveBeenLastCalledWith('task-one', '1');
  });
  it('reports empty and failed activity reads without declaring success', async () => {
    const { props, readAudit, rerender } = setup(); readAudit.mockResolvedValueOnce({ items: [], next_after: null });
    openActivity(); expect(await screen.findByText('暂无活动记录')).toBeVisible();
    readAudit.mockRejectedValueOnce(new ApiError('network_error', '网络中断')); rerender(<TaskDetailPanel {...props} task={task({ version: '2' })}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('网络中断'); expect(props.onFailure).toHaveBeenCalled();
  });
  it('keeps existing activity when a later page fails and blocks offline actions', async () => {
    const { props, readAudit, rerender } = setup(); readAudit.mockResolvedValueOnce({ items: [audit], next_after: '1' }).mockRejectedValueOnce(new ApiError('busy', '繁忙', 503));
    openActivity(); fireEvent.click(await screen.findByRole('button', { name: /加载更多活动/ }));
    expect(await screen.findByRole('alert')).toHaveTextContent('繁忙'); expect(screen.getByText('创建任务')).toBeVisible();
    rerender(<TaskDetailPanel {...props} connected={false}/>); expect(screen.getByRole('button', { name: '修订要求' })).toBeDisabled();
    await waitFor(() => expect(readAudit).toHaveBeenCalledTimes(2));
  });
  it('starts with the actual review candidate and keeps its revision distinct from the newest requirements', () => {
    const first = task().current_revision; const second = { ...first, number: 2, requirements: { ...requirements, goal: '更新后的要求' } };
    const run = { id: 'run-old', instance_id: 'reader', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: 'succeeded' as const, review_closed: false };
    setup(task({ status: 'awaiting_review', current_revision: second, revisions: [first, second], runs: [run], current_review_candidate_id: 'candidate', submissions: [{ id: 'candidate', run_id: run.id, revision: 1, summary: '按第一版要求提交的结果', artifacts: ['report.md'], checks: ['核对来源'], remaining_work: ['尚需新增对照'] }] }));
    expect(screen.getByRole('tab', { name: '任务' })).toHaveAttribute('aria-selected', 'true');
    const candidate = screen.getByRole('region', { name: '当前待验收提交' }); expect(candidate).toHaveTextContent('提交 r1'); expect(candidate).toHaveTextContent('尚需新增对照');
    fireEvent.click(within(candidate).getByRole('button', { name: /查看提交与验收依据/ }));
    expect(screen.getByRole('tab', { name: '交付' })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByText('按第一版要求提交的结果')).toBeVisible(); expect(screen.getByText('提交时要求 · r1')).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '任务' })); fireEvent.click(screen.getByRole('button', { name: /助手名称未记录 派发 r1/ }));
    expect(screen.getByLabelText('查看运行')).toHaveValue(run.id); expect(screen.getByRole('tab', { name: '运行' })).toHaveAttribute('aria-selected', 'true');
  });
  it('shows accepted evidence rather than a pending review when the same submission has been accepted', () => {
    setup(task({ status: 'completed', current_review_candidate_id: 'accepted', current_acceptance_id: 'acceptance', submissions: [{ id: 'accepted', run_id: 'run', revision: 1, summary: '已验收结果', artifacts: [], checks: [], remaining_work: [] }], reviews: [{ id: 'acceptance', submission_id: 'accepted', revision: 1, actor: { kind: 'user', instance_id: null }, outcome: 'accepted', rationale: '全部标准已有证据', assessments: [] }] }));
    expect(screen.queryByRole('region', { name: '当前待验收提交' })).not.toBeInTheDocument(); expect(screen.getByText('全部标准已有证据')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /查看正式提交与验收/ })); expect(screen.getByRole('tab', { name: '交付' })).toHaveAttribute('aria-selected', 'true');
  });
  it('keeps complete requirements in one disclosure and preserves reading across task and history views', () => {
    setup(); const body = screen.getByRole('tabpanel'); body.scrollTop = 175;
    expect(screen.getByText(requirements.work_scope)).not.toBeVisible(); fireEvent.click(screen.getByText('完整要求 · r1')); expect(screen.getByText(requirements.work_scope)).toBeVisible(); expect(screen.getAllByText(requirements.work_scope)).toHaveLength(1);
    fireEvent.click(screen.getByRole('tab', { name: '历史' })); expect(body.scrollTop).toBe(0); body.scrollTop = 92; expect(screen.queryByText(requirements.work_scope)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('tab', { name: '任务' })); expect(body.scrollTop).toBe(175); expect(screen.getByText(requirements.work_scope)).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '历史' })); expect(body.scrollTop).toBe(92);
  });
});
