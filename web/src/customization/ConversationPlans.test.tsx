import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, worker } from '../test/chatFixtures';
import { plan } from '../test/customizationFixtures';
import { task } from '../test/fixtures';
import type { Approval, WorkerCard } from '../chat/types';
import ConversationPlans from './ConversationPlans';
import type { PlanView } from './types';
import { runMaterials } from '../test/materialFixtures';

function setup(values: PlanView[] = [plan({ created_by: 'codex-one' })]) {
  const api = new ApiClient('key').forConversation('p', 'one'); const read = vi.spyOn(api, 'plans').mockResolvedValue({ items: values });
  const props = { api, projectId: 'p', instances, workers: [] as WorkerCard[], approvals: [] as Approval[], active: true, connected: true, locked: false, onTask: vi.fn(), onApproval: vi.fn(), onFailure: vi.fn() };
  return { api, read, props };
}

describe('recorded plans beside the conversation', () => {
  it('opens the counted run outputs beside the full plan, retaining the selected plan on return', async () => {
    const recorded = plan({ state: 'materialized', tasks: [{ step_id: 'collect', task_id: worker.task_id }] });
    const b = setup([recorded]); const read = vi.spyOn(b.api, 'runMaterials').mockResolvedValue(runMaterials());
    const view = render(<ConversationPlans {...b.props} workers={[{ ...worker, material_count: 1 }]}/>);
    const opener = await screen.findByRole('button', { name: /^查看最近运行成果：/ }); opener.focus(); fireEvent.click(opener);
    expect(await screen.findByRole('button', { name: /对照实验结果/ })).toBeVisible(); expect(read).toHaveBeenCalledWith('p', worker.task_id, worker.run_id, expect.any(Object));
    fireEvent.click(screen.getByRole('button', { name: '返回工作计划' })); expect(opener).toHaveFocus(); expect(b.props.onTask).not.toHaveBeenCalled();
    expect(screen.getByRole('list', { name: '完整计划步骤' })).toBeVisible();
    view.rerender(<ConversationPlans {...b.props} workers={[{ ...worker, material_count: 0, artifacts: ['only-a-string.md'] }]}/>);
    expect(screen.getByRole('button', { name: /^查看最近运行成果：/ })).toBeVisible();
    view.rerender(<ConversationPlans {...b.props} workers={[{ ...worker, material_count: 0, artifacts: [] }]}/>);
    expect(screen.queryByRole('button', { name: /^查看最近运行成果：/ })).not.toBeInTheDocument();
  });
  it('opens the recorded definition without creating tasks and returns focus to its row', async () => {
    const b = setup(); render(<ConversationPlans {...b.props}/>);
    const row = await screen.findByRole('button', { name: '查看计划：证据比较' }); row.focus(); fireEvent.click(row);
    const dialog = screen.getByRole('dialog', { name: '工作计划' });
    expect(within(dialog).getByText('2 项任务', { exact: false })).toBeVisible();
    fireEvent.click(within(dialog).getAllByText('完整要求与配置', { selector: 'summary' })[1]);
    expect(within(dialog).getByText('Read')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回对话' })); expect(row).toHaveFocus();
    expect(b.props.onApproval).not.toHaveBeenCalled(); expect(b.props.onTask).not.toHaveBeenCalled();
  });
  it('opens the exact pending plan approval instead of granting or materializing from its row', async () => {
    const b = setup(); const request: Approval = { id: 'plan-approval', task_id: null, instance_id: 'codex-one', kind: 'plan', summary: '确认计划', proposed_plan: plan() };
    render(<ConversationPlans {...b.props} approvals={[request]}/>);
    fireEvent.click(await screen.findByRole('button', { name: '查看计划：证据比较' })); fireEvent.click(screen.getByRole('button', { name: '核对并确认计划' }));
    expect(b.props.onApproval).toHaveBeenCalledWith(request); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('retains the opened version across refresh and explicitly switches to newly generated tasks', async () => {
    const b = setup(); const readTask = vi.spyOn(ApiClient.prototype, 'task').mockResolvedValue(task({ id: 'task-a', project_id: 'p' }));
    render(<ConversationPlans {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '查看计划：证据比较' }));
    const newer = plan({ version: '2', state: 'materialized', tasks: [{ step_id: 'collect', task_id: 'task-a' }] });
    b.read.mockResolvedValue({ items: [newer] }); fireEvent.focus(window);
    await screen.findByText('已有新版本 v2。'); expect(readTask).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '查看新版本' }));
    await waitFor(() => expect(readTask).toHaveBeenCalledWith('task-a'));
    fireEvent.click(screen.getByRole('button', { name: /^打开任务 · / })); expect(b.props.onTask).toHaveBeenCalledWith('task-a');
  });
  it('retains known plans on read failure and retries without presenting an empty collection', async () => {
    const b = setup(); render(<ConversationPlans {...b.props}/>); await screen.findByRole('button', { name: '查看计划：证据比较' });
    b.read.mockRejectedValueOnce(new ApiError('network_error', '读取中断')); fireEvent.click(screen.getByRole('button', { name: '刷新工作计划' }));
    await screen.findByText('计划未更新，请重试。'); expect(screen.getByRole('button', { name: '查看计划：证据比较' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '刷新工作计划' })); await waitFor(() => expect(screen.queryByText('计划未更新，请重试。')).not.toBeInTheDocument());
  });
  it('ignores the old conversation response and loads only when the panel is active', async () => {
    const b = setup(); let finish!: (value: { items: PlanView[] }) => void;
    b.read.mockReturnValue(new Promise(resolve => { finish = resolve; }));
    const view = render(<ConversationPlans {...b.props} active={false}/>); expect(b.read).not.toHaveBeenCalled();
    view.rerender(<ConversationPlans {...b.props}/>); await waitFor(() => expect(b.read).toHaveBeenCalledOnce());
    const other = new ApiClient('key').forConversation('p', 'two'); vi.spyOn(other, 'plans').mockResolvedValue({ items: [] });
    view.rerender(<ConversationPlans {...b.props} api={other}/>); await act(async () => finish({ items: [plan()] }));
    expect(screen.queryByLabelText('已记录的工作计划')).not.toBeInTheDocument();
  });
  it('keeps every plan selectable and shows its complete steps without truncating to recent tasks', async () => {
    const b = setup(Array.from({ length: 5 }, (_, i) => plan({ plan_id: `plan-${i}`, definition: { ...plan().definition, name: `安排 ${i}` } })));
    render(<ConversationPlans {...b.props}/>); const picker = await screen.findByRole('combobox', { name: '显示的工作计划' });
    expect(within(picker).getAllByRole('option')).toHaveLength(5);
    fireEvent.change(picker, { target: { value: 'plan-4' } }); expect(screen.getByRole('button', { name: '查看计划：安排 4' })).toBeVisible();
    expect(within(screen.getByRole('list', { name: '完整计划步骤' })).getAllByRole('listitem')).toHaveLength(2);
  });
  it('shows progress from current task facts, keeps unknown states explicit, and opens the exact planned task', async () => {
    const definition = plan().definition;
    const steps = Array.from({ length: 4 }, (_, i) => ({ ...definition.steps[0], step_id: `step-${i}`, title: `工作 ${i}`, depends_on: i ? ['step-0'] : [] }));
    const recorded = plan({ state: 'materialized', definition: { ...definition, steps }, tasks: steps.map((step, i) => ({ step_id: step.step_id, task_id: `task-${i}` })) });
    const b = setup([recorded]); const workers = [{ ...worker, task_id: 'task-0', status: 'completed', current_goal: '已核对证据' }, { ...worker, task_id: 'task-1', status: 'awaiting_review', submitted: true, current_goal: '等待验收的比较', current_revision: 2 }];
    const view = render(<ConversationPlans {...b.props} workers={workers}/>);
    const progress = await screen.findByRole('progressbar', { name: '计划完成进度' }); expect(progress).toHaveAttribute('value', '1'); expect(progress).toHaveAttribute('max', '4');
    expect(screen.getByText('1 / 4 项已完成 · 2 项状态待读取')).toBeVisible();
    const outline = within(screen.getByRole('list', { name: '完整计划步骤' })); expect(outline.getAllByRole('listitem')).toHaveLength(4); expect(outline.getByText('待验收')).toBeVisible();
    expect(outline.getAllByText('前置：工作 0')).toHaveLength(3);
    expect(outline.getByRole('button', { name: '查看任务：工作 0' })).toBeVisible();
    expect(outline.getByRole('button', { name: '查看任务：等待验收的比较' })).toBeVisible();
    fireEvent.click(outline.getByRole('button', { name: '查看任务：工作 3' })); expect(b.props.onTask).toHaveBeenCalledWith('task-3');
    view.rerender(<ConversationPlans {...b.props} workers={[{ ...workers[0], current_revision: 2 }, { ...workers[1], status: 'completed' }]}/>);
    expect(outline.getAllByText('前置：已核对证据')).toHaveLength(3);
    expect(progress).toHaveAttribute('value', '2'); expect(b.read).toHaveBeenCalledOnce();
  });
});
