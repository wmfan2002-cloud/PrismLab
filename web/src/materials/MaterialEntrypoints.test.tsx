import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import TaskDetailPanel from '../TaskDetailPanel';
import WorkerDetail from '../chat/WorkerDetail';
import { ApiClient, saveToken } from '../api';
import { task } from '../test/fixtures';
import { chatBackend, instances, project, worker } from '../test/chatFixtures';
import { configuredRun } from '../test/customizationFixtures';
import { material, materialIndex, runMaterialIndex, runMaterials, taskMaterials } from '../test/materialFixtures';
import { clickChatTool } from '../test/navigation';

afterEach(() => { vi.unstubAllGlobals(); window.localStorage.clear(); });

function materialReads(api: ApiClient, value = material()) {
  vi.spyOn(api, 'materials').mockResolvedValue({ items: [{ ...value, content: { ...value.content, text: null } }], total: 1, next_after: null });
  vi.spyOn(api, 'material').mockResolvedValue(value);
  vi.spyOn(api, 'materialVersions').mockResolvedValue({ items: [{ ...value, content: { ...value.content, text: null } }], total: 1, next_after: null });
}

describe('materials in the existing workbench entry points', () => {
  it('opens the project material workspace from the main chat while preserving its unsent message', async () => {
    const { transport } = chatBackend(); const value = material();
    vi.spyOn(ApiClient.prototype, 'materials').mockResolvedValue({ items: [{ ...value, content: { ...value.content, text: null } }], total: 1, next_after: null });
    vi.spyOn(ApiClient.prototype, 'material').mockResolvedValue(value);
    vi.spyOn(ApiClient.prototype, 'materialVersions').mockResolvedValue({ items: [], total: 1, next_after: null });
    saveToken('key'); render(<App/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '等待看过材料再发送' } }); clickChatTool('资料与成果');
    const dialog = await screen.findByRole('dialog', { name: '资料与成果' }); fireEvent.click(await within(dialog).findByRole('button', { name: /研究问题与验证计划/ })); expect(await within(dialog).findByText('先核对基线，再做对照实验。')).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '关闭对话框' })); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('等待看过材料再发送');
    expect(transport.mock.calls.filter(([path, init]) => init?.method !== 'GET' && !String(path).startsWith('/api/v1/app/update/')).map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
  });

  it.each([false, true])('returns from a material to its exact Run without moving a different Run’s unsent input (draft: %s)', async draft => {
    const api = new ApiClient('key'); const child = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(child);
    const old = configuredRun({ id: 'run-old', dispatched_revision: 1, adopted_revisions: [1], exit: 'succeeded' });
    const latest = configuredRun({ id: 'run-one', dispatched_revision: 2, adopted_revisions: [2] }); const original = task().current_revision;
    vi.spyOn(child, 'task').mockResolvedValue(task({ current_revision: { ...original, number: 2 }, revisions: [original, { ...original, number: 2 }], runs: [old, latest] }));
    vi.spyOn(api, 'feed').mockResolvedValue({ rev: '0', more: false, messages: [], activities: [], turns: [], runs: [] });
    const evidence = material({ material_id: 'old-evidence', title: '旧运行的证据', origin: { task_id: 'task-one', run_id: 'run-old', revision: 1 } }); materialReads(api, evidence);
    const runs = [
      runMaterials({ run_id: 'run-old', input_groups: [], input_groups_total: 0, outputs: [materialIndex(evidence)] }),
      runMaterials({ revision: 2, adopted_revision: 2, input_groups: [{ revision: 2, selection_version: '1', delivered_turn_id: 'turn-new', revision_adopted: true, inputs: [{ material_id: evidence.material_id, version: '1', title: evidence.title, kind: 'markdown', delivered_turn_id: 'turn-new', adopted_turn_id: null }] }], outputs: [], outputs_total: 0 }),
    ];
    vi.spyOn(api, 'taskMaterials').mockResolvedValue(taskMaterials({ revision: 2, inputs: [], runs: runs.map(runMaterialIndex), runs_total: 2 }));
    vi.spyOn(api, 'runMaterials').mockImplementation(async (_p, _t, id) => runs.find(run => run.run_id === id)!);
    const otherTask = vi.fn(); render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={{ ...worker, current_revision: 2 }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()} onOpenRun={otherTask}/>);
    await screen.findByLabelText(/^查看运行/); if (draft) fireEvent.change(screen.getByLabelText('给执行者补充信息'), { target: { value: '这条消息只属于新运行' } });
    fireEvent.click(screen.getByRole('tab', { name: '产物' })); fireEvent.click(await screen.findByRole('button', { name: /旧运行的证据/ }));
    const dialog = await screen.findByRole('dialog', { name: '资料与成果' });
    fireEvent.click(await within(dialog).findByRole('tab', { name: '版本与来源' }));
    fireEvent.click(await within(dialog).findByRole('button', { name: '查看来源运行' }));
    expect(screen.getByLabelText(/^查看运行/)).toHaveValue('run-old'); expect(otherTask).not.toHaveBeenCalled();
    if (draft) {
      fireEvent.click(screen.getByRole('tab', { name: '运行记录' }));
      expect(screen.queryByDisplayValue('这条消息只属于新运行')).not.toBeInTheDocument();
      fireEvent.change(screen.getByLabelText(/^查看运行/), { target: { value: 'run-one' } });
      expect(screen.getByLabelText('给执行者补充信息')).toHaveValue('这条消息只属于新运行');
    }
  });

  it('shows registered Run outputs without claiming none exist when its formal submission has no string references', async () => {
    const api = new ApiClient('key'); const child = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(child);
    vi.spyOn(child, 'task').mockResolvedValue(task({ runs: [configuredRun({ id: worker.run_id! })], submissions: [{ id: 'submission-one', run_id: worker.run_id!, revision: 1, summary: '已登记实验结论', artifacts: [], checks: [], remaining_work: [] }] }));
    vi.spyOn(api, 'feed').mockResolvedValue({ rev: '0', more: false, messages: [], activities: [], turns: [], runs: [] });
    const output = material({ title: '已登记的实验结论', origin: { task_id: worker.task_id, run_id: worker.run_id!, revision: 1 } });
    vi.spyOn(api, 'taskMaterials').mockResolvedValue(taskMaterials());
    vi.spyOn(api, 'runMaterials').mockResolvedValue(runMaterials({ outputs: [materialIndex(output)] }));
    render(<WorkerDetail api={api} projectId="p" connected worker={{ ...worker, artifacts: [] }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('tab', { name: '产物' }));
    expect(await screen.findByRole('button', { name: /已登记的实验结论/ })).toBeVisible();
    expect(screen.getByRole('region', { name: '正式提交与验收' })).toBeVisible(); expect(screen.getByText('未列出产物')).toBeVisible(); expect(screen.queryByText('尚未登记产物。')).not.toBeInTheDocument();
  });

  it('adds material selection only to project-backed task details and keeps the current-input view selectable', async () => {
    const api = new ApiClient('key'); const read = vi.spyOn(api, 'taskMaterials').mockResolvedValue(taskMaterials({ editable: true, edit_blocker: null }));
    vi.spyOn(api, 'runMaterials').mockResolvedValue(runMaterials());
    const props = { api, task: task({ runs: [configuredRun()] }), connected: true, onClose: vi.fn(), onAction: vi.fn(), onFailure: vi.fn() };
    const view = render(<TaskDetailPanel {...props}/>); fireEvent.click(screen.getByRole('tab', { name: '交付' })); expect(screen.queryByRole('button', { name: '资料与成果' })).not.toBeInTheDocument(); expect(read).not.toHaveBeenCalled();
    view.rerender(<TaskDetailPanel {...props} projectId="p"/>); fireEvent.click(screen.getByRole('button', { name: '资料与成果' })); expect(await screen.findByRole('button', { name: '选择任务输入' })).toBeVisible();
    fireEvent.change(screen.getByLabelText('查看材料所属运行'), { target: { value: '' } }); await waitFor(() => expect(screen.getByLabelText('查看材料所属运行')).toHaveValue(''));
    expect(screen.queryByText(/本运行冻结输入/)).not.toBeInTheDocument(); expect(screen.getByText(/当前要求的输入/)).toBeVisible();
  });

  it('maps exact material-run targets to delivery and remembers its subview when returning from another group', async () => {
    const api = new ApiClient('key'); const runs = ['run-old', 'run-new'].map(id => configuredRun({ id }));
    const materialRuns = runs.map(run => runMaterials({ run_id: run.id, outputs: [], outputs_total: 0 }));
    vi.spyOn(api, 'taskMaterials').mockResolvedValue(taskMaterials({ runs: materialRuns.map(runMaterialIndex), runs_total: 2 }));
    const read = vi.spyOn(api, 'runMaterials').mockImplementation(async (_project, _task, id) => materialRuns.find(run => run.run_id === id)!);
    const props = { api, projectId: 'p', task: task({ runs }), connected: true, onClose: vi.fn(), onAction: vi.fn(), onFailure: vi.fn() };
    const view = render(<TaskDetailPanel {...props} initialMaterialRunId="run-old"/>);
    expect(screen.getByRole('tab', { name: '交付' })).toHaveAttribute('aria-selected', 'true');
    expect(await screen.findByLabelText('查看材料所属运行')).toHaveValue('run-old'); expect(read).toHaveBeenCalledWith('p', 'task-one', 'run-old');
    const body = screen.getByRole('tabpanel'); body.scrollTop = 120;
    fireEvent.click(screen.getByRole('button', { name: '提交与验收' })); expect(body.scrollTop).toBe(0);
    fireEvent.click(screen.getByRole('button', { name: '资料与成果' })); expect(body.scrollTop).toBe(120);
    fireEvent.click(screen.getByRole('tab', { name: '任务' })); fireEvent.click(screen.getByRole('tab', { name: '交付' }));
    expect(screen.getByRole('button', { name: '资料与成果' })).toHaveAttribute('aria-pressed', 'true'); expect(await screen.findByLabelText('查看材料所属运行')).toHaveValue('run-old');
    fireEvent.click(screen.getByRole('tab', { name: '运行' })); view.rerender(<TaskDetailPanel {...props} initialMaterialRunId="run-new"/>);
    expect(screen.getByRole('tab', { name: '交付' })).toHaveAttribute('aria-selected', 'true'); expect(await screen.findByLabelText('查看材料所属运行')).toHaveValue('run-new'); expect(read).toHaveBeenCalledWith('p', 'task-one', 'run-new');
    expect(body).toHaveAttribute('aria-labelledby', screen.getByRole('tab', { name: '交付' }).id);
  });
});
