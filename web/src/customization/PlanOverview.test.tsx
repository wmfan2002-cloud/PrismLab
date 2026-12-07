import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import { instances } from '../test/chatFixtures';
import { customization, plan } from '../test/customizationFixtures';
import { task } from '../test/fixtures';
import PlanOverview from './PlanOverview';
import { runMaterials } from '../test/materialFixtures';

const value = plan({ state: 'materialized', tasks: [{ step_id: 'collect', task_id: 'task-collect' }, { step_id: 'compare', task_id: 'task-compare' }] });
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });
function backend() {
  const api = new ApiClient('key'); const read = vi.spyOn(ApiClient.prototype, 'task').mockImplementation(async id => task({ id, project_id: 'p', status: id === 'task-collect' ? 'completed' : 'awaiting_review', customization: customization({ dependencies: id === 'task-collect' ? [] : customization().dependencies }) }));
  const open = vi.fn(); const failure = vi.fn(); const close = vi.fn();
  const props = { api, projectId: 'p', plan: value, instances, connected: true, onClose: close, onOpenTask: open, onFailure: failure };
  return { api, read, open, failure, close, props };
}
describe('materialized plan task consumer', () => {
  it('opens the latest persisted run outputs without leaving the plan details', async () => {
    const b = backend(); const baseRun = { instance_id: 'codex-one', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: 'succeeded' as const, review_closed: true };
    b.read.mockImplementation(async id => task({ id, project_id: 'p', runs: [{ ...baseRun, id: 'old-run' }, { ...baseRun, id: 'run-two' }] }));
    const read = vi.spyOn(b.api, 'runMaterials').mockResolvedValue(runMaterials({ task_id: 'task-collect', run_id: 'run-two' }));
    render(<PlanOverview {...b.props}/>); const opener = (await screen.findAllByRole('button', { name: /^查看最近运行成果：/ }))[0]; opener.focus(); fireEvent.click(opener);
    await screen.findByRole('button', { name: /对照实验结果/ }); expect(read).toHaveBeenCalledWith('p', 'task-collect', 'run-two', expect.any(Object));
    fireEvent.click(screen.getByRole('button', { name: '返回计划详情' })); expect(opener).toHaveFocus(); expect(b.open).not.toHaveBeenCalled(); expect(b.close).not.toHaveBeenCalled();
  });
  it('refreshes visible task progress without collapsing open details and stops reading while hidden or disconnected', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const b = backend(); const view = render(<PlanOverview {...b.props}/>); await screen.findByText('待验收');
    const details = screen.getAllByText('创建时的要求与配置', { selector: 'summary' })[0]; fireEvent.click(details);
    b.read.mockImplementation(async id => task({ id, project_id: 'p', status: 'completed', version: '2' }));
    await act(async () => vi.advanceTimersByTimeAsync(5000));
    expect(screen.getByLabelText('计划任务概况')).toHaveTextContent('2 已完成'); expect(details.closest('details')).toHaveAttribute('open');
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden'); const count = b.read.mock.calls.length;
    await act(async () => vi.advanceTimersByTimeAsync(5000)); expect(b.read).toHaveBeenCalledTimes(count);
    visibility.mockReturnValue('visible'); await act(async () => document.dispatchEvent(new Event('visibilitychange'))); expect(b.read).toHaveBeenCalledTimes(count + 2);
    view.rerender(<PlanOverview {...b.props} connected={false}/>); await act(async () => vi.advanceTimersByTimeAsync(5000)); expect(b.read).toHaveBeenCalledTimes(count + 2);
  });
  it('does not overlap reads or adopt an in-flight result after disconnecting', async () => {
    const b = backend(); const finishes: Array<() => void> = [];
    b.read.mockImplementation(id => new Promise(resolve => finishes.push(() => resolve(task({ id, project_id: 'p', status: 'completed' })))));
    const view = render(<PlanOverview {...b.props}/>);
    fireEvent.focus(window); expect(b.read).toHaveBeenCalledTimes(2);
    view.rerender(<PlanOverview {...b.props} connected={false}/>); await act(async () => finishes.forEach(finish => finish()));
    expect(screen.getByLabelText('计划任务概况')).toHaveTextContent('2 尚未读到');
    expect(screen.queryByText('已完成', { selector: '.status-badge' })).not.toBeInTheDocument();
  });
  it('reads current task state and dependencies without turning submissions into completion', async () => {
    const b = backend(); render(<PlanOverview {...b.props}/>);
    await screen.findByText('待验收'); expect(screen.getByText('已完成', { selector: '.status-badge' })).toBeVisible();
    expect(screen.getByText(/新工作等待验收：整理材料 r2/)).toBeVisible();
    const summary = screen.getByLabelText('计划任务概况'); expect(summary).toHaveTextContent('1 未完成'); expect(summary).toHaveTextContent('1 已完成'); expect(summary).toHaveTextContent('1 待验收'); expect(summary).not.toHaveTextContent('尚未读到');
    const links = screen.getAllByRole('button', { name: /^打开任务 · / }); fireEvent.click(links[1]); expect(b.open).toHaveBeenCalledWith('task-compare');
    fireEvent.click(screen.getAllByText('创建时的要求与配置', { selector: 'summary' })[1]); expect(screen.getByText('比较方法与局限')).toBeVisible();
  });
  it('preserves readable state after a partial refresh failure and retains the exact task entry', async () => {
    const b = backend(); render(<PlanOverview {...b.props}/>); await screen.findByText('待验收');
    b.read.mockImplementation(async id => { if (id === 'task-compare') throw new ApiError('offline', '读取中断'); return task({ id, project_id: 'p', status: 'completed', version: '2' }); });
    fireEvent.click(screen.getByRole('button', { name: '刷新任务进展' })); expect(await screen.findByText(/任务状态未刷新/)).toBeVisible(); expect(screen.getByText('待验收', { selector: '.status-badge' })).toBeVisible(); expect(screen.getByText('部分状态尚未刷新')).toBeVisible();
    b.read.mockImplementation(async id => task({ id, project_id: 'p', status: 'completed', version: '3' })); fireEvent.click(screen.getByRole('button', { name: '刷新任务进展' }));
    await waitFor(() => expect(screen.queryByText(/任务状态未刷新/)).not.toBeInTheDocument()); expect(screen.getByLabelText('计划任务概况')).toHaveTextContent('2 已完成');
  });
  it('does not show another project task as this plan result', async () => {
    const b = backend(); b.read.mockResolvedValue(task({ id: 'wrong', project_id: 'other' })); render(<PlanOverview {...b.props}/>);
    await screen.findAllByText(/不属于此计划的项目/); expect(screen.getByLabelText('计划任务概况')).toHaveTextContent('2 尚未读到'); expect(screen.queryByText('已完成', { selector: '.status-badge' })).not.toBeInTheDocument();
  });
  it('shows the saved plan offline without reading or disabling its task links', () => {
    const b = backend(); render(<PlanOverview {...b.props} connected={false}/>);
    expect(b.read).not.toHaveBeenCalled(); expect(screen.getByRole('button', { name: '刷新任务进展' })).toBeDisabled(); expect(screen.getAllByRole('button', { name: /^打开任务 · / })[0]).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: '返回计划列表' })); expect(b.close).toHaveBeenCalled();
  });
  it('ignores a response from a replaced client while keeping the current task data', async () => {
    const b = backend(); let resolve!: (value: TaskDetail) => void;
    b.read.mockReturnValue(new Promise<TaskDetail>(done => { resolve = done; })); const { rerender } = render(<PlanOverview {...b.props}/>);
    b.read.mockImplementation(async id => task({ id, project_id: 'p', status: 'awaiting_review', version: '2' })); rerender(<PlanOverview {...b.props} api={new ApiClient('renewed')}/>); await screen.findAllByText('待验收');
    await act(async () => resolve(task({ id: 'task-compare', project_id: 'p', status: 'completed', version: '100' })));
    expect(screen.getAllByText('待验收', { selector: '.status-badge' })).toHaveLength(2);
  });
});
