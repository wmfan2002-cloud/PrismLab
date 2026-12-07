import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances } from '../test/chatFixtures';
import { fileMaterial, material, materialIndex, runMaterials, taskMaterials } from '../test/materialFixtures';
import TaskMaterialsSection from './TaskMaterials';
import type { MaterialCreate, MaterialRef, RunMaterials, TaskMaterials } from './types';

beforeEach(() => {
  vi.stubGlobal('URL', class extends URL { static createObjectURL = vi.fn(() => 'blob:task-material-test'); static revokeObjectURL = vi.fn(); });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

function backend(initial: TaskMaterials = taskMaterials(), runs: RunMaterials[] = [runMaterials()]) {
  const api = new ApiClient('key'); const state = { task: initial };
  const older = material({ version: '1', latest_version: '3' });
  const newest = material({ version: '3', latest_version: '3', title: '当前研究计划', content: { ...material().content, text: '最新版计划正文。' } });
  const records = [older, newest, fileMaterial()];
  const read = vi.spyOn(api, 'taskMaterials').mockImplementation(async () => state.task);
  const runRead = vi.spyOn(api, 'runMaterials').mockImplementation(async (_project, _task, id) => { const value = runs.find(run => run.run_id === id); if (!value) throw new ApiError('not_found', '尚未读到这个运行的材料记录。', 404); return value; });
  const indexValue = (value: typeof newest) => ({ ...value, content: { ...value.content, text: null } });
  vi.spyOn(api, 'materials').mockResolvedValue({ items: [newest, fileMaterial()].map(indexValue), total: 2, next_after: null });
  vi.spyOn(api, 'materialVersions').mockImplementation(async (_project, id) => {
    const items = records.filter(value => value.material_id === id).slice().reverse().map(indexValue); return { items, total: items.length, next_after: null };
  });
  vi.spyOn(api, 'materialComments').mockReturnValue({ list: vi.fn(async ref => ({ material: ref, latest_material_version: ref.version, items: [], total: 0, open: 0, next_after: null, max_text_bytes: 16000 })) } as unknown as ReturnType<ApiClient['materialComments']>);
  vi.spyOn(api, 'material').mockImplementation(async (_project, id, version) => {
    const value = records.find(value => value.material_id === id && (!version || value.version === version));
    if (!value) throw new ApiError('not_found', '资料版本不存在。', 404); return value;
  });
  vi.spyOn(api, 'materialContent').mockImplementation(async () => new Response('method,score\nbase,0.4', { headers: { 'Content-Type': 'text/csv' } }).blob());
  const setInputs = vi.spyOn(api, 'setTaskMaterials').mockImplementation(async (_project, _task, body) => {
    if (body.expected_version !== state.task.version || body.expected_task_version !== state.task.task_version) throw new ApiError('version_conflict', '任务材料选择已改变。', 409);
    state.task = { ...state.task, version: String(BigInt(state.task.version) + 1n), inputs: body.inputs.map(ref => materialIndex(records.find(value => value.material_id === ref.material_id && value.version === ref.version)!)) };
    return state.task;
  });
  const create = vi.spyOn(api, 'createMaterial').mockImplementation(async (_project, body: MaterialCreate) => {
    const value = fileMaterial({ material_id: body.material_id, title: body.title, category: body.category, origin: body.origin, inputs: body.inputs, content: { ...fileMaterial().content, source_path: body.content.kind === 'workspace_file' ? body.content.path : null } }); records.push(value); return value;
  });
  const dispatch = vi.spyOn(api, 'dispatchTask'); const failure = vi.fn(); const openRun = vi.fn();
  const props = { api, projectId: 'p', taskId: 'task-one', runId: 'run-one', connected: true, onFailure: failure, instances, onOpenRun: openRun };
  return { api, state, records, read, runRead, setInputs, create, dispatch, failure, openRun, props };
}

function input(ref: MaterialRef, title: string, delivered: string | null = null, adopted: string | null = null) {
  return { ...ref, title, kind: 'markdown' as const, delivered_turn_id: delivered, adopted_turn_id: adopted };
}
async function chooseInputs() { fireEvent.click(await screen.findByRole('button', { name: '选择任务输入' })); }
async function choosePlan(version = '1') {
  const box = await screen.findByRole('checkbox', { name: /当前研究计划/ }); if (!(box as HTMLInputElement).checked) fireEvent.click(box);
  const selection = await screen.findByRole('combobox', { name: /版本/ });
  await waitFor(() => expect(within(selection).getByRole('option', { name: new RegExp(`^v${version}(?: |$)`) })).toBeInTheDocument());
  fireEvent.change(selection, { target: { value: version } });
}
function saveInputs() { fireEvent.click(screen.getByRole('button', { name: /保存.*输入/ })); }

describe('Task and Run material bindings', () => {
  it('renders only the selected Run’s frozen inputs and outputs, with distinct delivery and adoption facts', async () => {
    const oldOutput = fileMaterial({ material_id: 'old-output', title: '旧运行输出' }); const newOutput = fileMaterial({ material_id: 'new-output', title: '新运行独有输出', origin: { task_id: 'task-one', run_id: 'run-new', revision: 2 } });
    const b = backend(taskMaterials({ revision: 2, inputs: [] }), [
      runMaterials({ run_id: 'run-old', input_groups: [{ revision: 1, selection_version: '1', delivered_turn_id: 'turn-old', revision_adopted: true, inputs: [input({ material_id: 'a', version: '1' }, '尚未送达资料'), input({ material_id: 'b', version: '2' }, '已送达资料', 'turn-old'), input({ material_id: 'c', version: '3' }, '已采用资料', 'turn-old', 'turn-old')] }], outputs: [materialIndex(oldOutput)] }),
      runMaterials({ run_id: 'run-new', revision: 2, adopted_revision: 2, input_groups: [], input_groups_total: 0, outputs: [materialIndex(newOutput)] }),
    ]);
    const view = render(<TaskMaterialsSection {...b.props} runId="run-old"/>);
    expect(await screen.findByText('等待送达')).toBeVisible(); expect(screen.getByText('已送达')).toBeVisible(); expect(screen.getByText('已明确采用')).toBeVisible();
    expect(screen.getByRole('button', { name: /旧运行输出/ })).toBeVisible(); expect(screen.queryByRole('button', { name: /新运行独有输出/ })).not.toBeInTheDocument();
    view.rerender(<TaskMaterialsSection {...b.props} runId="run-new"/>); expect(await screen.findByRole('button', { name: /新运行独有输出/ })).toBeVisible(); expect(screen.queryByRole('button', { name: /旧运行输出/ })).not.toBeInTheDocument();
  });

  it('does not substitute the latest Run when the requested Run has no material facts', async () => {
    const b = backend(); render(<TaskMaterialsSection {...b.props} runId="missing-run"/>);
    expect(await screen.findByText('本运行材料读取失败，请重试。')).toBeVisible();
    fireEvent.click(screen.getByText('详情'));
    expect(screen.getByText(/尚未读到这个运行的材料记录/)).toBeVisible();
    expect(screen.queryByRole('button', { name: /对照实验结果/ })).not.toBeInTheDocument();
  });

  it('shows the actual edit blocker and does not let active Run inputs be replaced', async () => {
    const b = backend(); render(<TaskMaterialsSection {...b.props}/>);
    expect(await screen.findByText('当前运行已冻结输入。')).toBeVisible(); const edit = screen.queryByRole('button', { name: '选择任务输入' }); if (edit) expect(edit).toBeDisabled(); expect(b.setInputs).not.toHaveBeenCalled();
  });

  it('selects a concrete historical material version for the next dispatch without dispatching work', async () => {
    const b = backend(taskMaterials({ task_version: '7', revision: 2, version: '0', inputs: [], editable: true, edit_blocker: null, runs: [] })); render(<TaskMaterialsSection {...b.props} runId={null}/>);
    await chooseInputs(); await choosePlan('1');
    fireEvent.change(screen.getByRole('textbox', { name: '查找可用资料' }), { target: { value: '研究问题' } });
    fireEvent.click(screen.getByRole('button', { name: '预览研究问题与验证计划 v1' }));
    expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible(); expect(b.setInputs).not.toHaveBeenCalled(); expect(b.create).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回资料选择' }));
    expect(screen.getByRole('textbox', { name: '查找可用资料' })).toHaveValue('研究问题'); expect(screen.getByRole('combobox')).toHaveValue('1'); saveInputs();
    await waitFor(() => expect(b.setInputs).toHaveBeenCalledOnce()); expect(b.setInputs.mock.calls[0]).toEqual(['p', 'task-one', expect.objectContaining({ expected_task_version: '7', expected_version: '0', inputs: [{ material_id: 'material-plan', version: '1' }] })]); expect(b.dispatch).not.toHaveBeenCalled();
  });

  it('keeps input choices at a conflict and uses the newly reviewed selection/task versions', async () => {
    const b = backend(taskMaterials({ task_version: '7', revision: 2, version: '0', inputs: [], editable: true, edit_blocker: null, runs: [] })); render(<TaskMaterialsSection {...b.props} runId={null}/>);
    await chooseInputs(); await choosePlan('1'); b.state.task = { ...b.state.task, task_version: '8', version: '3', inputs: [materialIndex(fileMaterial())] }; saveInputs();
    expect(await screen.findByRole('alert')).toHaveTextContent('任务材料选择已改变。'); fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' }));
    fireEvent.click(await screen.findByRole('button', { name: '保留当前选择' })); saveInputs();
    await waitFor(() => expect(b.setInputs).toHaveBeenCalledTimes(2)); expect(b.setInputs.mock.calls[1][2]).toMatchObject({ expected_task_version: '8', expected_version: '3', inputs: [{ material_id: 'material-plan', version: '1' }] });
  });

  it('retries an uncertain input write with the same frozen command and references', async () => {
    const b = backend(taskMaterials({ inputs: [], editable: true, edit_blocker: null, runs: [] })); b.setInputs.mockRejectedValueOnce(new ApiError('network_error', '输入保存结果尚未确认。')); render(<TaskMaterialsSection {...b.props} runId={null}/>);
    await chooseInputs(); await choosePlan('1'); saveInputs(); await screen.findByRole('alert'); const first = b.setInputs.mock.calls[0];
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.setInputs).toHaveBeenCalledTimes(2)); expect(b.setInputs.mock.calls[1]).toEqual(first);
  });

  it('registers an output against the selected old Run’s revision even after task requirements changed', async () => {
    const b = backend(taskMaterials({ revision: 3 }), [runMaterials({ run_id: 'run-old', outputs: [], outputs_total: 0 })]); render(<TaskMaterialsSection {...b.props} runId="run-old"/>);
    fireEvent.click(await screen.findByRole('button', { name: '登记本轮成果' }));
    fireEvent.change(screen.getByLabelText('标题'), { target: { value: '旧实验结果' } }); fireEvent.change(screen.getByLabelText(/^文件相对路径/), { target: { value: 'results/old.csv' } });
    fireEvent.click(within(screen.getByLabelText('标题').closest('form')!).getByRole('button', { name: '登记文件' }));
    await waitFor(() => expect(b.create).toHaveBeenCalledOnce()); expect(b.create.mock.calls[0][1].origin).toEqual({ task_id: 'task-one', run_id: 'run-old', revision: 1 });
  });

  it('opens the exact output revision and returns to its originating Run', async () => {
    const b = backend(); render(<TaskMaterialsSection {...b.props}/>);
    fireEvent.click(await screen.findByRole('button', { name: /对照实验结果/ }));
    const dialog = await screen.findByRole('dialog', { name: /资料与成果/ });
    fireEvent.click(await within(dialog).findByRole('tab', { name: '版本与来源' }));
    fireEvent.click(await within(dialog).findByRole('button', { name: /查看来源运行/ })); expect(b.openRun).toHaveBeenCalledWith('task-one', 'run-one');
  });

  it('shows a failed materials read instead of inventing empty input/output history', async () => {
    const b = backend(); b.read.mockRejectedValue(new ApiError('storage', '运行材料暂不可读。', 503)); render(<TaskMaterialsSection {...b.props}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('运行材料暂不可读。'); expect(screen.queryByText(/本轮没有绑定资料/)).not.toBeInTheDocument();
  });
});
