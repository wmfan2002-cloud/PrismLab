import { useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, worker } from '../test/chatFixtures';
import { fileMaterial, material, taskMaterials } from '../test/materialFixtures';
import MaterialSelection from './MaterialSelection';
import MaterialWorkspace from './MaterialWorkspace';
import TaskMaterialsSection from './TaskMaterials';
import type { MaterialCreate, MaterialRef, MaterialView } from './types';

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
const indexValue = (value: MaterialView): MaterialView => ({ ...value, content: { ...value.content, text: null } });
const page = (items: MaterialView[], next_after: string | null = null, total = items.length) => ({ items: items.map(indexValue), total, next_after });

function backend(values = [material()]) {
  const api = new ApiClient('key'); const failure = vi.fn(); const close = vi.fn();
  const library = vi.spyOn(api, 'materials').mockResolvedValue(page(values));
  const history = vi.spyOn(api, 'materialVersions').mockImplementation(async (_p, id) => page(values.filter(value => value.material_id === id)));
  vi.spyOn(api, 'materialComments').mockReturnValue({ list: vi.fn(async ref => ({ material: ref, latest_material_version: ref.version, items: [], total: 0, open: 0, next_after: null, max_text_bytes: 16000 })) } as unknown as ReturnType<ApiClient['materialComments']>);
  const read = vi.spyOn(api, 'material').mockImplementation(async (_p, id, version) => {
    const value = values.find(item => item.material_id === id && (version === undefined || item.version === version));
    if (!value) throw new ApiError('not_found', '没有这个版本。', 404); return value;
  });
  const create = vi.spyOn(api, 'createMaterial').mockImplementation(async (_p, body: MaterialCreate) => {
    const next = material({ material_id: body.material_id, title: body.title, category: body.category, tags: body.tags, change_note: body.change_note, origin: body.origin, inputs: body.inputs, content: { ...material().content, text: body.content.kind === 'markdown' ? body.content.text : null } }); values.push(next); return next;
  });
  return { api, failure, close, library, history, read, create, props: { api, projectId: 'p', connected: true, onClose: close, onFailure: failure, instances } };
}

describe('material workflow boundaries and continued paging', () => {
  it('continues version history paging and opens the selected old content without replacing the current revision', async () => {
    const latest = material({ version: '5', latest_version: '5', change_note: '最新修改', content: { ...material().content, text: '当前版本正文' } });
    const older = material({ version: '4', latest_version: '5', change_note: '更早的修改', content: { ...material().content, text: '历史版本正文' } });
    const b = backend([latest, older]); b.library.mockResolvedValue(page([latest])); b.history.mockResolvedValueOnce(page([latest], 'older', 2)).mockResolvedValueOnce(page([older], null, 2)).mockResolvedValue(page([latest, older]));
    render(<MaterialWorkspace {...b.props} initial={{ material_id: latest.material_id, version: '5' }}/>);
    await screen.findByText('当前版本正文'); fireEvent.click(screen.getByRole('tab', { name: '版本与来源' }));
    expect(screen.getByText('版本历史 · 2', { selector: 'summary' }).closest('details')).toHaveAttribute('open'); fireEvent.click(screen.getByRole('button', { name: '加载更早版本' }));
    const olderButton = await screen.findByRole('button', { name: /v4.*更早的修改/ }); expect(b.history.mock.calls[1]).toEqual(['p', latest.material_id, 'older']); fireEvent.click(olderButton);
    expect(await screen.findByText('历史版本正文')).toBeVisible(); expect(screen.queryByText('当前版本正文')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看最新版本 v5' })); expect(await screen.findByText('当前版本正文')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回资料列表' })); expect(screen.queryByText('当前版本正文')).not.toBeInTheDocument();
  });

  it('loads older selectable versions after a failed page without changing an existing choice', async () => {
    const latest = material({ version: '5', latest_version: '5' }); const older = material({ version: '2', latest_version: '5', title: '原始取样方案' }); const b = backend([latest, older]);
    b.history.mockResolvedValueOnce(page([latest], 'older', 2)).mockRejectedValueOnce(new ApiError('storage', '读取失败', 503)).mockResolvedValueOnce(page([older], null, 2));
    let chosen: MaterialRef[] = [];
    function Selection() { const [refs, setRefs] = useState<MaterialRef[]>([{ material_id: latest.material_id, version: '5' }]); chosen = refs; return <MaterialSelection api={b.api} projectId="p" connected items={[latest]} selected={refs} onChange={setRefs} onFailure={b.failure}/>; }
    render(<Selection/>); fireEvent.click(await screen.findByRole('button', { name: '加载更早版本' })); expect(await screen.findByText(/部分版本暂未读到/)).toBeVisible(); expect(chosen[0].version).toBe('5');
    fireEvent.click(screen.getByRole('button', { name: '加载更早版本' })); const selection = screen.getByRole('combobox'); await within(selection).findByRole('option', { name: /^v2/ }); fireEvent.change(selection, { target: { value: '2' } });
    expect(chosen).toEqual([{ material_id: latest.material_id, version: '2' }]); expect(await screen.findByRole('checkbox', { name: /原始取样方案/ })).toBeChecked(); expect(screen.queryByText(/部分版本暂未读到/)).not.toBeInTheDocument();
  });

  it('edits provenance using the selected Run revision and keeps Markdown preview as a view, not a save', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props} workers={[{ ...worker, current_revision: 3, revision: 2 }]}/>);
    fireEvent.click(screen.getByRole('button', { name: '新建记录' })); fireEvent.click(screen.getByRole('button', { name: '使用实验记录起点' })); fireEvent.change(screen.getByLabelText('标题'), { target: { value: '新的分析结论' } }); fireEvent.change(screen.getByLabelText('记录正文'), { target: { value: '# 结论\n\n保留失败的对照。' } });
    fireEvent.click(screen.getByRole('button', { name: '预览正文' })); expect(screen.getByRole('heading', { name: '结论' })).toBeVisible(); expect(b.create).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '继续编辑' }));
    fireEvent.click(screen.getByText('任务归属与使用的资料', { selector: 'summary' })); fireEvent.change(screen.getByLabelText('关联任务'), { target: { value: worker.task_id } });
    expect(screen.getByText('任务要求 r3')).toBeVisible(); fireEvent.change(screen.getByLabelText('所属运行'), { target: { value: worker.run_id } });
    expect(screen.getByText('任务要求 r2')).toBeVisible();
    const checkbox = await screen.findByRole('checkbox', { name: /研究问题与验证计划/ }); fireEvent.click(checkbox);
    fireEvent.click(screen.getByRole('button', { name: '预览研究问题与验证计划 v1' }));
    expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible(); expect(b.create).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回资料选择' }));
    expect(checkbox).toBeChecked(); expect(screen.getByLabelText('标题')).toHaveValue('新的分析结论'); expect(screen.getByLabelText('记录正文')).toHaveValue('# 结论\n\n保留失败的对照。');
    fireEvent.change(screen.getByLabelText('变更说明'), { target: { value: '解释失败对照' } }); fireEvent.click(screen.getByRole('button', { name: '保存记录' }));
    await waitFor(() => expect(b.create).toHaveBeenCalledOnce()); expect(b.create.mock.calls[0][1]).toMatchObject({ category: '实验记录', origin: { task_id: worker.task_id, run_id: worker.run_id, revision: 2 }, inputs: [{ material_id: 'material-plan', version: '1' }] });
  });

  it('keeps same-named task choices separate, preserving the selected task, run and material version', async () => {
    const first = { ...worker, task_id: 'opaque-task-a', run_id: 'opaque-run-a', label: '证据核查', current_revision: 3, revision: 1 };
    const second = { ...worker, task_id: 'opaque-task-b', run_id: 'opaque-run-b', label: '方法复核', current_revision: 4, revision: 2 };
    const b = backend(); render(<MaterialWorkspace {...b.props} workers={[first, second]}/>);
    fireEvent.click(screen.getByRole('button', { name: '新建记录' })); fireEvent.change(screen.getByLabelText('标题'), { target: { value: '同名任务的证据' } }); fireEvent.change(screen.getByLabelText('记录正文'), { target: { value: '主控 task-raw 与执行者 run-raw 原话不重写' } });
    fireEvent.click(screen.getByText('任务归属与使用的资料', { selector: 'summary' }));
    const choice = screen.getByLabelText('关联任务'); expect(within(choice).getByRole('option', { name: '比较方法 · 证据核查 · 要求 r3' })).toHaveValue(first.task_id); expect(within(choice).getByRole('option', { name: '比较方法 · 方法复核 · 要求 r4' })).toHaveValue(second.task_id); expect(choice).not.toHaveTextContent('opaque-task');
    fireEvent.change(choice, { target: { value: second.task_id } }); expect(screen.getByLabelText('所属运行')).toHaveValue(''); fireEvent.change(screen.getByLabelText('所属运行'), { target: { value: second.run_id } });
    fireEvent.click(await screen.findByRole('checkbox', { name: /研究问题与验证计划/ })); fireEvent.click(screen.getByRole('button', { name: '保存记录' }));
    await waitFor(() => expect(b.create).toHaveBeenCalledOnce()); expect(b.create.mock.calls[0][1]).toMatchObject({ origin: { task_id: second.task_id, run_id: second.run_id, revision: 2 }, inputs: [{ material_id: 'material-plan', version: '1' }], content: { text: '主控 task-raw 与执行者 run-raw 原话不重写' } });
  });

  it('does not reuse a discarded new-record draft and applies the real library type/category filters', async () => {
    const b = backend([material(), fileMaterial()]); render(<MaterialWorkspace {...b.props}/>); await screen.findByRole('button', { name: /对照实验结果/ });
    fireEvent.click(within(screen.getByRole('group', { name: '按资料类型筛选' })).getByRole('button', { name: /^文件/ })); expect(screen.queryByRole('button', { name: /研究问题与验证计划/ })).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('按类别筛选'), { target: { value: '计划' } }); expect(screen.getByText('没有匹配的资料')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '清除筛选' }));
    fireEvent.click(screen.getByRole('button', { name: '新建记录' })); fireEvent.change(screen.getByLabelText('标题'), { target: { value: '将被放弃的标题' } }); fireEvent.click(screen.getByRole('button', { name: '新建记录' }));
    fireEvent.click(screen.getByRole('button', { name: '放弃编辑' })); expect(screen.getByLabelText('标题')).toHaveValue(''); fireEvent.click(screen.getByRole('button', { name: '取消编辑' })); expect(screen.queryByLabelText('标题')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '刷新' })); await waitFor(() => expect(b.library.mock.calls.length).toBeGreaterThan(1));
  });

  it('continues the input picker library page and explicitly cancels unsaved version choices', async () => {
    const second = material({ material_id: 'later-material', title: '另一页的资料' }); const b = backend([material(), second]);
    b.library.mockResolvedValueOnce(page([material()], 'later', 2)).mockResolvedValueOnce(page([second], null, 2));
    vi.spyOn(b.api, 'taskMaterials').mockResolvedValue(taskMaterials({ inputs: [], runs: [], version: '0', editable: true, edit_blocker: null })); const write = vi.spyOn(b.api, 'setTaskMaterials');
    render(<TaskMaterialsSection api={b.api} projectId="p" taskId="task-one" runId={null} connected onFailure={b.failure}/>); fireEvent.click(await screen.findByRole('button', { name: '选择任务输入' }));
    fireEvent.click(await screen.findByRole('button', { name: '加载更多资料' })); const box = await screen.findByRole('checkbox', { name: /另一页的资料/ }); fireEvent.click(box); expect(b.library.mock.calls[1]).toEqual(['p', 'later']);
    fireEvent.click(screen.getByRole('button', { name: '取消' })); fireEvent.click(screen.getByRole('button', { name: '继续选择' })); expect(box).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: '取消' })); fireEvent.click(screen.getByRole('button', { name: '放弃选择' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(write).not.toHaveBeenCalled();
  });

  it('stops an already-open input editor from changing materials once a fresh Task snapshot is dispatched', async () => {
    const b = backend(); let current = taskMaterials({ inputs: [], version: '0', runs: [], editable: true, edit_blocker: null });
    vi.spyOn(b.api, 'taskMaterials').mockImplementation(async () => current); const write = vi.spyOn(b.api, 'setTaskMaterials');
    render(<TaskMaterialsSection api={b.api} projectId="p" taskId="task-one" runId={null} connected onFailure={b.failure}/>); fireEvent.click(await screen.findByRole('button', { name: '选择任务输入' }));
    const choice = await screen.findByRole('checkbox', { name: /研究问题与验证计划/ }); fireEvent.click(choice);
    current = { ...current, editable: false, edit_blocker: '主控已派发，输入现在被冻结。' };
    await waitFor(() => expect(screen.getByRole('button', { name: '保存任务输入' })).toBeDisabled(), { timeout: 4000 });
    expect(choice).toBeChecked(); expect(choice).toBeDisabled(); expect(write).not.toHaveBeenCalled();
    expect(within(screen.getByRole('dialog')).getByText('主控已派发，输入现在被冻结。')).toBeVisible();
  });

  it('does not publish a stale history edit if the latest record cannot be read', async () => {
    const old = material({ version: '1', latest_version: '2' }); const b = backend([old]);
    b.read.mockImplementation(async (_p, _id, version) => { if (version === undefined) throw new ApiError('storage', '最新版本读取失败', 503); return old; });
    render(<MaterialWorkspace {...b.props} initial={{ material_id: old.material_id, version: '1' }}/>); fireEvent.click(await screen.findByRole('button', { name: '编辑最新版本' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('最新版本读取失败'); expect(screen.queryByLabelText('记录正文')).not.toBeInTheDocument(); expect(b.create).not.toHaveBeenCalled();
  });
});
