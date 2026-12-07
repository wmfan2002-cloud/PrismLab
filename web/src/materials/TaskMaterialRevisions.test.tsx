import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { fileMaterial, material, materialIndex, runMaterialIndex, runMaterials, taskMaterials } from '../test/materialFixtures';
import RunMaterialsSection from './RunMaterials';
import TaskMaterialsSection from './TaskMaterials';
import type { MaterialInputGroup, RunMaterials } from './types';

function group(revision: number, overrides: Partial<MaterialInputGroup> = {}): MaterialInputGroup {
  return { revision, selection_version: '1', delivered_turn_id: `turn-r${revision}`, revision_adopted: true,
    inputs: [{ material_id: `input-r${revision}`, version: '1', title: `r${revision} 的资料`, kind: 'markdown', delivered_turn_id: `turn-r${revision}`, adopted_turn_id: null }], ...overrides };
}
function output(version: string) { return materialIndex(fileMaterial({ version, latest_version: '3', title: `实验结果版本 ${version}` })); }
function setup(initial = runMaterials()) {
  const api = new ApiClient('key'); const failure = vi.fn(); const open = vi.fn(); const register = vi.fn();
  const read = vi.spyOn(api, 'runMaterials').mockResolvedValue(initial);
  const index = vi.spyOn(api, 'taskMaterials').mockResolvedValue(taskMaterials());
  return { api, read, index, failure, open, register, props: { api, projectId: 'p', taskId: 'task-one', runId: initial.run_id, connected: true, onFailure: failure, onOpen: open, onRegister: register } };
}
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe('paged Run materials and ongoing revision inputs', () => {
  it('reads an exact old Run even when it is outside the Task index first page', async () => {
    const old = runMaterials({ run_id: 'run-old', outputs: [output('1')] }); const b = setup(old);
    b.index.mockResolvedValue(taskMaterials({ runs: [runMaterialIndex()], runs_total: 40, runs_next_after: 'run-one' }));
    render(<TaskMaterialsSection {...b.props}/>);
    expect(await screen.findByRole('button', { name: /实验结果版本 1/ })).toBeVisible(); expect(b.read).toHaveBeenCalledWith('p', 'task-one', 'run-old');
    expect(b.index.mock.calls.every(call => call[2] === undefined)).toBe(true); expect(screen.queryByText(/尚未读到这个运行/)).not.toBeInTheDocument();
  });

  it('keeps each requirement input group separate and uses actual adopted_revision for output provenance', async () => {
    const pending = group(3, { delivered_turn_id: 'turn-r3', revision_adopted: false });
    const adopted = group(2, { inputs: [{ ...group(2).inputs[0], adopted_turn_id: 'turn-r2' }] });
    const b = setup(runMaterials({ revision: 1, adopted_revision: 2, input_groups: [pending, adopted], input_groups_total: 2 }));
    render(<RunMaterialsSection {...b.props}/>);
    const third = await screen.findByRole('region', { name: '要求 r3 的冻结输入' }); const second = screen.getByRole('region', { name: '要求 r2 的冻结输入' });
    expect(within(third).getByText('输入组已送达')).toBeVisible(); expect(within(third).getByText('要求采用待确认')).toBeVisible(); expect(within(third).queryByText('已明确采用')).not.toBeInTheDocument();
    expect(within(second).getByText('已采用此要求')).toBeVisible(); expect(within(second).getByText('已明确采用')).toBeVisible();
    fireEvent.click(within(second).getByRole('button', { name: /r2 的资料/ })); expect(b.open).toHaveBeenCalledWith({ material_id: 'input-r2', version: '1' });
    fireEvent.click(screen.getByRole('button', { name: '登记本轮成果' })); expect(b.register).toHaveBeenCalledWith({ task_id: 'task-one', run_id: 'run-one', revision: 2 });
  });

  it('follows both cursors to the end even when pages are smaller than the nominal limit', async () => {
    const base = runMaterials({ input_groups: [group(3)], input_groups_total: 3, input_groups_next_before: 3, outputs: [output('3')], outputs_total: 3, outputs_next_after: 'output-3' });
    const b = setup(base);
    b.read.mockImplementation(async (_p, _t, _r, query) => {
      if (query?.input_before === 3) return { ...base, input_groups: [group(2)], input_groups_next_before: 2 };
      if (query?.input_before === 2) return { ...base, input_groups: [group(1)], input_groups_next_before: null };
      if (query?.outputs_after === 'output-3') return { ...base, outputs: [output('2')], outputs_next_after: 'output-2' };
      if (query?.outputs_after === 'output-2') return { ...base, outputs: [output('1')], outputs_next_after: null };
      return base;
    });
    render(<RunMaterialsSection {...b.props}/>);
    fireEvent.click(await screen.findByRole('button', { name: '加载更早输入组' })); await screen.findByRole('region', { name: '要求 r2 的冻结输入' });
    fireEvent.click(screen.getByRole('button', { name: '加载更早输入组' })); await screen.findByRole('region', { name: '要求 r1 的冻结输入' });
    fireEvent.click(screen.getByRole('button', { name: '加载更多本轮成果' })); await screen.findByRole('button', { name: /实验结果版本 2/ });
    fireEvent.click(screen.getByRole('button', { name: '加载更多本轮成果' })); await screen.findByRole('button', { name: /实验结果版本 1/ });
    expect(screen.getByText('已载入 3 / 3 组')).toBeVisible(); expect(screen.getByText('已载入 3 / 3 个成果版本')).toBeVisible();
    expect(screen.queryByRole('button', { name: '加载更早输入组' })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '加载更多本轮成果' })).not.toBeInTheDocument();
    expect(b.read).toHaveBeenCalledWith('p', 'task-one', 'run-one', { input_before: 2 }); expect(b.read).toHaveBeenCalledWith('p', 'task-one', 'run-one', { outputs_after: 'output-2' });
  });

  it('keeps already loaded versions when a page fails, retries its same cursor, and retains all pages after refresh', async () => {
    const base = runMaterials({ outputs: [output('3')], outputs_total: 2, outputs_next_after: 'older' }); const b = setup(base); let fail = true;
    b.read.mockImplementation(async (_p, _t, _r, query) => { if (query?.outputs_after) { if (fail) { fail = false; throw new ApiError('storage', '更早成果暂不可读。', 503); } return { ...base, outputs: [output('2')], outputs_next_after: null }; } return base; });
    const view = render(<RunMaterialsSection {...b.props}/>);
    fireEvent.click(await screen.findByRole('button', { name: '加载更多本轮成果' })); expect(await screen.findByRole('alert')).toHaveTextContent('更早成果暂不可读。'); expect(screen.getByRole('button', { name: /实验结果版本 3/ })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '加载更多本轮成果' })); await screen.findByRole('button', { name: /实验结果版本 2/ }); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    view.rerender(<RunMaterialsSection {...b.props} connected={false}/>); view.rerender(<RunMaterialsSection {...b.props}/>);
    await waitFor(() => expect(b.read.mock.calls.filter(call => call[3] === undefined).length).toBeGreaterThan(1));
    expect(screen.getByRole('button', { name: /实验结果版本 2/ })).toBeVisible(); expect(screen.getByText('已载入 2 / 2 个成果版本')).toBeVisible(); expect(screen.queryByRole('button', { name: '加载更多本轮成果' })).not.toBeInTheDocument();
  });

  it('recovers initial and input-group read errors without inventing empty history', async () => {
    const base = runMaterials({ input_groups: [group(2, { delivered_turn_id: null, revision_adopted: false, inputs: [] })], input_groups_total: 2, input_groups_next_before: 2 });
    const b = setup(base); b.read.mockRejectedValueOnce(new ApiError('storage', '本运行材料暂不可读。', 503));
    let fail = true; b.read.mockImplementation(async (_p, _t, _r, query) => { if (query?.input_before) { if (fail) { fail = false; throw new ApiError('storage', '旧输入组暂不可读。', 503); } return { ...base, input_groups: [group(1)], input_groups_next_before: null }; } return base; });
    render(<RunMaterialsSection {...b.props}/>); expect(await screen.findByRole('alert')).toHaveTextContent('本运行材料暂不可读。'); expect(screen.queryByText('本运行尚无已冻结的输入组。')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); expect(await screen.findByText('输入组待送达')).toBeVisible(); expect(screen.getByText('这个要求修订没有绑定输入资料。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '加载更早输入组' })); expect(await screen.findByRole('alert')).toHaveTextContent('旧输入组暂不可读。');
    fireEvent.click(screen.getByRole('button', { name: '加载更早输入组' })); await screen.findByRole('region', { name: '要求 r1 的冻结输入' }); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('pages the Run selector and opens a chosen older Run directly, without changing the selected input revision', async () => {
    const third = runMaterials({ run_id: 'run-3', revision: 3 }); const second = runMaterials({ run_id: 'run-2', revision: 2 }); const first = runMaterials({ run_id: 'run-1' }); const b = setup(first);
    const initial = taskMaterials({ runs: [runMaterialIndex(third), runMaterialIndex(second)], runs_total: 3, runs_next_after: 'run-2' });
    b.index.mockImplementation(async (_p, _t, after) => after ? { ...initial, runs: [runMaterialIndex(first)], runs_next_after: null } : initial);
    function Picker() { const [runId, setRunId] = useState<string | null>(null); return <TaskMaterialsSection {...b.props} runId={runId} onRunChange={setRunId}/>; }
    render(<Picker/>); expect(await screen.findByLabelText('查看材料所属运行')).toHaveValue(''); expect(b.read).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '加载更早运行' })); await waitFor(() => expect(screen.getByLabelText('查看材料所属运行').querySelector('option[value="run-1"]')).toBeInTheDocument()); expect(screen.getByLabelText('查看材料所属运行')).not.toHaveTextContent('run-1');
    expect(screen.getByText('已载入 3 / 3 个运行')).toBeVisible(); expect(screen.queryByRole('button', { name: '加载更早运行' })).not.toBeInTheDocument(); expect(b.index).toHaveBeenCalledWith('p', 'task-one', 'run-2');
    fireEvent.change(screen.getByLabelText('查看材料所属运行'), { target: { value: 'run-1' } }); await screen.findByRole('region', { name: '要求 r1 的冻结输入' }); expect(b.read).toHaveBeenCalledWith('p', 'task-one', 'run-1');
    fireEvent.change(screen.getByLabelText('查看材料所属运行'), { target: { value: '' } }); expect(screen.getByText('当前要求的输入 · 要求 r1')).toBeVisible(); expect(screen.queryByRole('region', { name: '本运行材料' })).not.toBeInTheDocument();
  });

  it('does not publish a late old-Run response into a newly selected Run', async () => {
    const old = deferred<RunMaterials>(); const b = setup(runMaterials({ run_id: 'run-new', outputs: [output('3')] })); b.read.mockImplementation(async (_p, _t, runId) => runId === 'run-old' ? old.promise : runMaterials({ run_id: 'run-new', outputs: [output('3')] }));
    const view = render(<TaskMaterialsSection {...b.props} runId="run-old"/>); await waitFor(() => expect(b.read).toHaveBeenCalledWith('p', 'task-one', 'run-old'));
    view.rerender(<TaskMaterialsSection {...b.props} runId="run-new"/>); await screen.findByRole('button', { name: /实验结果版本 3/ });
    await act(async () => old.resolve(runMaterials({ run_id: 'run-old', outputs: [output('1')] })));
    expect(screen.queryByRole('button', { name: /实验结果版本 1/ })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: /实验结果版本 3/ })).toBeVisible();
  });

  it('edits r2 inputs on the same Run without rewriting its r1 frozen inputs or dispatching new work', async () => {
    const original = material(); const revised = material({ version: '2', latest_version: '2', title: '扩展验证计划' });
    const b = setup(); b.index.mockResolvedValue(taskMaterials({ revision: 2, inputs: [], version: '0', editable: true, edit_blocker: null }));
    vi.spyOn(b.api, 'materials').mockResolvedValue({ items: [revised], total: 1, next_after: null }); vi.spyOn(b.api, 'materialVersions').mockResolvedValue({ items: [revised, original], total: 2, next_after: null });
    const write = vi.spyOn(b.api, 'setTaskMaterials').mockResolvedValue(taskMaterials({ revision: 2, inputs: [materialIndex(revised)], version: '1', editable: true, edit_blocker: null })); const dispatch = vi.spyOn(b.api, 'dispatchTask');
    render(<TaskMaterialsSection {...b.props}/>); await screen.findByRole('region', { name: '要求 r1 的冻结输入' });
    fireEvent.click(screen.getByRole('button', { name: '选择任务输入' })); fireEvent.click(await screen.findByRole('checkbox', { name: /扩展验证计划/ })); fireEvent.click(screen.getByRole('button', { name: '保存任务输入' }));
    await waitFor(() => expect(write).toHaveBeenCalledWith('p', 'task-one', expect.objectContaining({ expected_version: '0', inputs: [{ material_id: revised.material_id, version: '2' }] })));
    expect(await screen.findByText('要求 r2 的任务输入已保存')).toBeVisible(); expect(within(screen.getByRole('region', { name: '要求 r1 的冻结输入' })).getByText('v1')).toBeVisible();
    expect(screen.queryByRole('region', { name: '要求 r2 的冻结输入' })).not.toBeInTheDocument(); expect(dispatch).not.toHaveBeenCalled();
  });

  it('retries an input-picker library failure while retaining the exact lightweight input selection', async () => {
    const b = setup(); b.index.mockResolvedValue(taskMaterials({ editable: true, edit_blocker: null }));
    const library = vi.spyOn(b.api, 'materials').mockRejectedValueOnce(new ApiError('storage', '资料列表暂不可读。', 503)).mockResolvedValue({ items: [material({ version: '2', latest_version: '2' })], total: 1, next_after: null });
    vi.spyOn(b.api, 'materialVersions').mockResolvedValue({ items: [material(), material({ version: '2', latest_version: '2' })], total: 2, next_after: null });
    render(<TaskMaterialsSection {...b.props} runId={null}/>); fireEvent.click(await screen.findByRole('button', { name: '选择任务输入' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('资料列表暂不可读。'); expect(screen.getByRole('combobox', { name: /研究问题与验证计划的版本/ })).toHaveValue('1');
    fireEvent.click(screen.getByRole('button', { name: '重试读取资料' })); await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument()); expect(library).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('combobox', { name: /研究问题与验证计划的版本/ })).toHaveValue('1'); expect(screen.getByRole('checkbox', { name: /研究问题与验证计划/ })).toBeChecked();
  });
});
