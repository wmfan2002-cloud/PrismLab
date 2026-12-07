import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances } from '../test/chatFixtures';
import { fileMaterial, material } from '../test/materialFixtures';
import MaterialWorkspace from './MaterialWorkspace';
import type { MaterialCreate, MaterialUpdate, MaterialView, MaterialWrite } from './types';

beforeEach(() => {
  vi.stubGlobal('URL', class extends URL {
    static createObjectURL = vi.fn(() => 'blob:workspace-test');
    static revokeObjectURL = vi.fn();
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

function backend(initial: MaterialView[] = [material(), fileMaterial()]) {
  const api = new ApiClient('key');
  const records = new Map(initial.map(value => [`${value.material_id}:${value.version}`, value]));
  const latest = (id: string) => [...records.values()].filter(value => value.material_id === id).sort((a, b) => Number(BigInt(b.version) - BigInt(a.version)))[0];
  const current = () => [...new Set([...records.values()].map(value => value.material_id))].map(id => latest(id));
  const indexValue = (value: MaterialView) => ({ ...value, content: { ...value.content, text: null } });
  const readAll = vi.spyOn(api, 'materials').mockImplementation(async () => ({ items: current().map(indexValue), total: current().length, next_after: null }));
  const read = vi.spyOn(api, 'material').mockImplementation(async (_project, id, version) => {
    const value = version === undefined ? latest(id) : records.get(`${id}:${version}`);
    if (!value) throw new ApiError('not_found', '资料版本不存在。', 404);
    return { ...value, latest_version: latest(id).version };
  });
  vi.spyOn(api, 'materialVersions').mockImplementation(async (_project, id) => {
    const items = [...records.values()].filter(value => value.material_id === id).sort((a, b) => Number(BigInt(b.version) - BigInt(a.version))).map(value => indexValue({ ...value, latest_version: latest(id).version }));
    return { items, total: items.length, next_after: null };
  });
  vi.spyOn(api, 'materialComments').mockReturnValue({ list: vi.fn(async ref => ({ material: ref, latest_material_version: ref.version, items: [], total: 0, open: 0, next_after: null, max_text_bytes: 16000 })) } as unknown as ReturnType<ApiClient['materialComments']>);
  vi.spyOn(api, 'materialContent').mockImplementation(async () => new Response('method,score\nbase,0.4\nnew,0.6', { headers: { 'Content-Type': 'text/csv' } }).blob());
  function store(id: string, version: string, body: MaterialWrite) {
    const base = body.content.kind === 'workspace_file' ? fileMaterial() : material();
    const content: MaterialView['content'] = body.content.kind === 'markdown'
      ? { ...base.content, text: body.content.text, media_type: 'text/markdown', preview: 'text', source_path: null, external_url: null }
      : body.content.kind === 'workspace_file'
        ? { ...fileMaterial().content, source_path: body.content.path, file_name: body.content.path.split(/[\\/]/).at(-1) ?? 'file' }
        : { ...base.content, preview: 'link', text: null, external_url: body.content.url, source_path: null, file_name: null };
    const value = material({ ...base, material_id: id, version, latest_version: version, title: body.title, category: body.category, tags: body.tags, kind: body.content.kind, content, origin: body.origin, inputs: body.inputs, change_note: body.change_note, author: { role: 'user', instance_id: null } });
    records.set(`${id}:${version}`, value); return value;
  }
  const create = vi.spyOn(api, 'createMaterial').mockImplementation(async (_project, body: MaterialCreate) => store(body.material_id, '1', body));
  const update = vi.spyOn(api, 'updateMaterial').mockImplementation(async (_project, id, body: MaterialUpdate) => {
    if (latest(id)?.version !== body.expected_version) throw new ApiError('version_conflict', '资料已由其他人更新。', 409);
    return store(id, String(BigInt(body.expected_version) + 1n), body);
  });
  const dispatch = vi.spyOn(api, 'dispatchTask'); const authorize = vi.spyOn(api, 'authorize');
  const close = vi.fn(); const failure = vi.fn(); const openRun = vi.fn();
  const props = { api, projectId: 'p', projectName: '研究项目', connected: true, onClose: close, onFailure: failure, instances, onOpenRun: openRun };
  return { api, records, readAll, read, create, update, dispatch, authorize, close, failure, openRun, props, indexValue };
}

function writeField(name: string | RegExp, value: string) { fireEvent.change(screen.getByLabelText(name), { target: { value } }); }
function save() {
  const form = screen.getByLabelText('标题').closest('form')!;
  fireEvent.click(within(form).getByRole('button', { name: /^(保存记录|保存新版本|登记文件|保存链接)$/ }));
}
async function editCurrent() { fireEvent.click(await screen.findByRole('button', { name: /^(编辑记录|编辑资料|编辑)$/ })); }

describe('project materials workspace', () => {
  it('offers an optional experiment-record start and saves revisions through the existing material contract', async () => {
    const b = backend([]); render(<MaterialWorkspace {...b.props} initialCreate="markdown"/>);
    writeField('标题', '检索窗口对照'); fireEvent.click(screen.getByRole('button', { name: '使用实验记录起点' }));
    expect(screen.getByLabelText('类别')).toHaveValue('实验记录'); expect(screen.getByLabelText('标题')).toHaveValue('检索窗口对照'); expect((screen.getByLabelText('记录正文') as HTMLTextAreaElement).value).toContain('## 评估方法与数据');
    writeField('记录正文', '相同评估方法与数据，重复 3 次；窗口 8 的准确率为 0.61。'); save(); await screen.findByText('相同评估方法与数据，重复 3 次；窗口 8 的准确率为 0.61。');
    expect(b.create.mock.calls[0][1]).toMatchObject({ category: '实验记录', origin: null, inputs: [], content: { kind: 'markdown' } });
    const id = b.create.mock.calls[0][1].material_id; await editCurrent(); expect(screen.queryByRole('button', { name: '使用实验记录起点' })).not.toBeInTheDocument();
    writeField('记录正文', '相同评估方法下补充负结果；窗口 16 未超过窗口 8。'); save(); await screen.findByText('相同评估方法下补充负结果；窗口 16 未超过窗口 8。');
    expect(b.update.mock.calls[0][2]).toMatchObject({ category: '实验记录', expected_version: '1' }); expect(b.records.get(`${id}:1`)?.content.text).toBe('相同评估方法与数据，重复 3 次；窗口 8 的准确率为 0.61。');
    expect(b.dispatch).not.toHaveBeenCalled(); expect(b.authorize).not.toHaveBeenCalled();
  });
  it('creates a persistent project record with a custom category without authorizing or dispatching work', async () => {
    const b = backend([]); render(<MaterialWorkspace {...b.props}/>);
    fireEvent.click(await screen.findByRole('button', { name: '新建记录' }));
    writeField('标题', '需要持续核对的问题'); writeField('类别', '野外观测'); writeField('标签', '温度'); writeField('记录正文', '# 问题\n\n比较旱季和雨季的数据。');
    save(); await waitFor(() => expect(b.create).toHaveBeenCalledOnce());
    expect(b.create.mock.calls[0]).toEqual(['p', expect.objectContaining({ title: '需要持续核对的问题', category: '野外观测', tags: ['温度'], content: { kind: 'markdown', text: '# 问题\n\n比较旱季和雨季的数据。' }, origin: null, inputs: [] })]);
    expect(await screen.findByText('比较旱季和雨季的数据。')).toBeVisible(); expect(b.dispatch).not.toHaveBeenCalled(); expect(b.authorize).not.toHaveBeenCalled();
  });

  it('registers a workspace file with the supplied historical Task/Run origin, not the current revision', async () => {
    const b = backend(); const origin = { task_id: 'task-old', run_id: 'run-old', revision: 2 };
    render(<MaterialWorkspace {...b.props} initialCreate="workspace_file" defaultOrigin={origin}/>);
    writeField('标题', '旧运行的结果表'); writeField('类别', '结果'); writeField(/^文件相对路径/, 'results/old.csv'); writeField('变更说明', '补登记原运行产物'); save();
    await waitFor(() => expect(b.create).toHaveBeenCalledOnce()); expect(b.create.mock.calls[0][1]).toMatchObject({ content: { kind: 'workspace_file', path: 'results/old.csv' }, origin, change_note: '补登记原运行产物' });
  });

  it('stores an external source as a link and never asks the snapshot endpoint to fetch the website', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props}/>);
    fireEvent.click(await screen.findByRole('button', { name: '添加链接' })); writeField('标题', '原始论文'); writeField('来源链接', 'https://example.com/paper'); save();
    await waitFor(() => expect(b.create).toHaveBeenCalledOnce()); expect(b.create.mock.calls[0][1].content).toEqual({ kind: 'external_link', url: 'https://example.com/paper' });
    expect(await screen.findByRole('link', { name: '打开来源' })).toHaveAttribute('href', 'https://example.com/paper'); expect(b.api.materialContent).not.toHaveBeenCalled();
  });

  it('filters the existing list and distinguishes an empty search from an empty project', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props}/>);
    const search = await screen.findByRole('textbox', { name: /搜索资料/ });
    expect(await screen.findByRole('button', { name: /研究问题与验证计划/ })).toBeVisible();
    fireEvent.change(search, { target: { value: '对照实验' } }); expect(screen.getByRole('button', { name: /对照实验结果/ })).toBeVisible(); expect(screen.queryByRole('button', { name: /研究问题与验证计划/ })).not.toBeInTheDocument();
    fireEvent.change(search, { target: { value: '不存在的内容' } }); expect(await screen.findByText(/没有匹配/)).toBeVisible(); expect(b.readAll).toHaveBeenCalled();
  });

  it('keeps the opened exact version while filtering the library by type, and clears filters without navigation', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props} initial={{ material_id: 'material-plan', version: '1' }}/>);
    expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible();
    const types = screen.getByRole('group', { name: '按资料类型筛选' });
    const files = within(types).getByRole('button', { name: /^文件/ }); fireEvent.click(files);
    expect(files).toHaveAttribute('aria-pressed', 'true');
    expect(screen.queryByRole('button', { name: /研究问题与验证计划/ })).not.toBeInTheDocument();
    expect(screen.getByText('先核对基线，再做对照实验。')).toBeVisible();
    expect(screen.getByText('找到 1 份')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '清除筛选' }));
    expect(within(types).getByRole('button', { name: /^全部资料/ })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: /研究问题与验证计划/ })).toHaveAttribute('aria-current', 'true');
    expect(b.read).toHaveBeenCalledExactlyOnceWith('p', 'material-plan', '1');
  });

  it('opens the actual recent saved material from the library start without dispatching work', async () => {
    const b = backend([material()]); render(<MaterialWorkspace {...b.props}/>);
    fireEvent.click(await screen.findByRole('button', { name: '打开最近更新的资料' }));
    expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible();
    expect(b.read).toHaveBeenCalledWith('p', 'material-plan', '1'); expect(b.dispatch).not.toHaveBeenCalled();
  });

  it('searches the displayed category but retains the raw category when filtering and editing', async () => {
    const b = backend([material({ category: 'report' })]); render(<MaterialWorkspace {...b.props}/>);
    const search = await screen.findByRole('textbox', { name: /搜索资料/ });
    await screen.findByRole('button', { name: /研究问题与验证计划/ });
    fireEvent.change(search, { target: { value: '报告' } });
    expect(screen.getByRole('button', { name: /研究问题与验证计划/ })).toHaveTextContent('报告 · 过程记录');
    expect(screen.getByRole('option', { name: '报告' })).toHaveValue('report');
    fireEvent.change(screen.getByLabelText('按类别筛选'), { target: { value: 'report' } });
    fireEvent.click(screen.getByRole('button', { name: /研究问题与验证计划/ })); await editCurrent();
    expect(screen.getByLabelText('类别')).toHaveValue('report');
  });

  it('loads later material pages without losing the first page or pretending it was the whole project', async () => {
    const first = material(); const last = material({ material_id: 'material-later', title: '后续资料页的决定', category: '决定' }); const b = backend([first, last]);
    b.readAll.mockResolvedValueOnce({ items: [b.indexValue(first)], total: 2, next_after: 'page-next' }).mockResolvedValueOnce({ items: [b.indexValue(last)], total: 2, next_after: null });
    render(<MaterialWorkspace {...b.props}/>); expect(await screen.findByRole('button', { name: /研究问题与验证计划/ })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /加载更多资料/ })); expect(await screen.findByRole('button', { name: /后续资料页的决定/ })).toBeVisible(); expect(screen.getByRole('button', { name: /研究问题与验证计划/ })).toBeVisible(); expect(b.readAll.mock.calls[1]).toEqual(['p', 'page-next']);
  });

  it('refreshes every loaded page while keeping an explicitly opened historical version unchanged', async () => {
    const first = material({ material_id: 'a', title: '第一页资料' });
    const last = material({ material_id: 'z', title: '后页成果', content: { ...material().content, text: '旧版结果保持可查。' } });
    const b = backend([first, last]);
    b.readAll.mockImplementation(async (_project, after) => ({ items: [b.indexValue(after ? b.records.get('z:2') ?? last : first)], total: 2, next_after: after ? null : 'a' }));
    render(<MaterialWorkspace {...b.props} initial={{ material_id: 'z', version: '1' }}/>);
    expect(await screen.findByText('旧版结果保持可查。')).toBeVisible();
    fireEvent.click(await screen.findByRole('button', { name: '加载更多资料' }));
    expect(await screen.findByRole('button', { name: /后页成果/ })).toHaveAttribute('aria-current', 'true');
    b.records.set('z:2', { ...last, version: '2', latest_version: '2', title: '后页成果的新版本', content: { ...last.content, text: '新版结果需要明确选择。' } });
    fireEvent.click(within(screen.getByRole('complementary', { name: '项目资料列表' })).getByRole('button', { name: '刷新' }));
    expect(await screen.findByRole('button', { name: /后页成果的新版本/ })).toHaveTextContent('v2');
    expect(screen.getByRole('button', { name: /后页成果的新版本/ })).not.toHaveAttribute('aria-current');
    expect(screen.getByText('旧版结果保持可查。')).toBeVisible(); expect(screen.queryByText('新版结果需要明确选择。')).not.toBeInTheDocument();
    expect(b.readAll.mock.calls.slice(-2)).toEqual([['p', undefined], ['p', 'a']]);
    fireEvent.click(screen.getByRole('button', { name: '返回资料列表' }));
    expect(screen.getByRole('button', { name: /后页成果的新版本/ })).toHaveFocus();
  });

  it('returns focus to the search when the viewed material is filtered out', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props} initial={{ material_id: 'material-plan', version: '1' }}/>);
    await screen.findByRole('button', { name: '返回资料列表' });
    fireEvent.change(screen.getByRole('textbox', { name: /搜索资料/ }), { target: { value: '未匹配到的标题' } });
    fireEvent.click(screen.getByRole('button', { name: '返回资料列表' }));
    expect(screen.getByRole('textbox', { name: /搜索资料/ })).toHaveFocus();
  });

  it('moves focus into the explicitly opened material and back to its row, without relying on a hidden list', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props}/>);
    fireEvent.click(await screen.findByRole('button', { name: /研究问题与验证计划/ }));
    expect(screen.getByRole('button', { name: '返回资料列表' })).toHaveFocus();
    fireEvent.click(screen.getByRole('button', { name: '返回资料列表' }));
    expect(screen.getByRole('button', { name: /研究问题与验证计划/ })).toHaveFocus();
  });

  it('follows fresh cursors through inserted records rather than skipping a gap in previously loaded pages', async () => {
    const values = ['a', 'z'].map(id => material({ material_id: id, title: `资料 ${id}` })); const b = backend(values);
    let inserted = false;
    b.readAll.mockImplementation(async (_project, after) => {
      const ids = inserted ? ['0', 'a', 'm', 'z'] : ['a', 'z'];
      const remaining = ids.filter(id => after === undefined || id > after); const id = remaining[0];
      return { items: id ? [b.indexValue(material({ material_id: id, title: `资料 ${id}` }))] : [], total: ids.length, next_after: remaining.length > 1 ? id : null };
    });
    render(<MaterialWorkspace {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '加载更多资料' })); await screen.findByRole('button', { name: /资料 z/ });
    inserted = true; fireEvent.click(screen.getByRole('button', { name: '刷新' }));
    expect(await screen.findByRole('button', { name: /资料 0/ })).toBeVisible(); expect(screen.getByRole('button', { name: /资料 m/ })).toBeVisible();
    expect(screen.getByText('4 份资料')).toBeVisible(); expect(b.readAll.mock.calls.slice(-4)).toEqual([['p', undefined], ['p', '0'], ['p', 'a'], ['p', 'm']]);
  });

  it('keeps the complete previous list if a later refresh page fails and reports a stalled cursor', async () => {
    const first = material({ material_id: 'a', title: '原第一页' }); const last = material({ material_id: 'z', title: '原后页' }); const b = backend([first, last]);
    b.readAll.mockResolvedValueOnce({ items: [first], total: 2, next_after: 'a' }).mockResolvedValueOnce({ items: [last], total: 2, next_after: null });
    render(<MaterialWorkspace {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '加载更多资料' })); await screen.findByRole('button', { name: /原后页/ });
    b.readAll.mockResolvedValueOnce({ items: [{ ...first, version: '2', title: '尚未完整读取的新标题' }], total: 2, next_after: 'a' }).mockRejectedValueOnce(new ApiError('unavailable', '后页读取失败', 503));
    fireEvent.click(screen.getByRole('button', { name: '刷新' })); expect(await screen.findByRole('alert')).toHaveTextContent('后页读取失败');
    expect(screen.getByRole('button', { name: /原第一页/ })).toBeVisible(); expect(screen.getByRole('button', { name: /原后页/ })).toBeVisible();
    expect(screen.queryByText('尚未完整读取的新标题')).not.toBeInTheDocument();
    b.readAll.mockResolvedValue({ items: [first], total: 2, next_after: 'a' });
    fireEvent.click(screen.getByRole('button', { name: '重新读取资料' })); await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('资料分页未向后推进'));
  });

  it('marks an insertion behind the cursor as incomplete until a refresh fills the missing row', async () => {
    const a = material({ material_id: 'a' }); const z = material({ material_id: 'z', title: '最后一页' }); const b = backend([a, z]);
    b.readAll.mockResolvedValueOnce({ items: [a], total: 2, next_after: 'a' }).mockResolvedValueOnce({ items: [z], total: 3, next_after: null });
    render(<MaterialWorkspace {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '加载更多资料' })); await screen.findByRole('button', { name: /最后一页/ });
    expect(screen.getByText('已载入 2 / 3')).toBeVisible(); expect(screen.getByText('资料有更新，可刷新列表补齐')).toBeVisible();
    expect(screen.queryByRole('button', { name: '加载更多资料' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '刷新' })).toBeEnabled();
  });

  it('opens the exact old version and requires visiting the latest content before editing it', async () => {
    const old = material({ version: '1', latest_version: '2', content: { ...material().content, text: '# 原计划\n\n先核对数据来源。' } });
    const latest = material({ version: '2', latest_version: '2', content: { ...material().content, text: '# 新计划\n\n新增独立测试集。' } });
    const b = backend([old, latest]); render(<MaterialWorkspace {...b.props} initial={{ material_id: old.material_id, version: '1' }}/>);
    expect(await screen.findByText('先核对数据来源。')).toBeVisible(); expect(screen.queryByText('新增独立测试集。')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /查看最新版本/ })); expect(await screen.findByText('新增独立测试集。')).toBeVisible();
    await editCurrent(); writeField('记录正文', '# 新计划\n\n补充测试验收条件。'); save(); await waitFor(() => expect(b.update).toHaveBeenCalledOnce()); expect(b.update.mock.calls[0][2].expected_version).toBe('2');
  });

  it('keeps user edits through a version conflict and rebases only after explicit review', async () => {
    const b = backend([material()]); render(<MaterialWorkspace {...b.props} initial={{ material_id: 'material-plan', version: '1' }}/>); await editCurrent();
    writeField('记录正文', '我的未保存分析。');
    b.records.set('material-plan:2', material({ version: '2', latest_version: '2', content: { ...material().content, text: '另一位作者补充的结果。' } }));
    save(); expect(await screen.findByRole('alert')).toHaveTextContent('资料已由其他人更新。'); expect(screen.getByLabelText('记录正文')).toHaveValue('我的未保存分析。'); expect(screen.getByRole('button', { name: '保存新版本' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); expect(await screen.findByText('另一位作者补充的结果。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByLabelText('记录正文')).toHaveValue('我的未保存分析。'); save();
    await waitFor(() => expect(b.update).toHaveBeenCalledTimes(2)); expect(b.update.mock.calls[1][2]).toMatchObject({ expected_version: '2', content: { kind: 'markdown', text: '我的未保存分析。' } });
  });

  it('retries the identical creation command after an uncertain result and prevents closing the pending form', async () => {
    const b = backend([]); b.create.mockRejectedValueOnce(new ApiError('network_error', '保存结果尚未确认。'));
    render(<MaterialWorkspace {...b.props} initialCreate="markdown"/>); writeField('标题', '留住这次决定'); writeField('记录正文', '保留当前方案，等待新证据。'); save();
    await screen.findByRole('alert'); const first = b.create.mock.calls[0]; expect(screen.getByLabelText('记录正文')).toBeDisabled(); expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.create).toHaveBeenCalledTimes(2)); expect(b.create.mock.calls[1]).toEqual(first); expect(await screen.findByText('保留当前方案，等待新证据。')).toBeVisible(); expect(b.close).not.toHaveBeenCalled();
  });

  it('asks before discarding a changed draft and keeps it when the user continues editing', async () => {
    const b = backend([]); render(<MaterialWorkspace {...b.props} initialCreate="markdown"/>); writeField('标题', '尚未保存的想法'); writeField('记录正文', '不能因为关闭面板而丢失。');
    fireEvent.click(screen.getByRole('button', { name: '关闭对话框' })); expect(b.close).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: /继续编辑/ })); expect(screen.getByLabelText('记录正文')).toHaveValue('不能因为关闭面板而丢失。');
  });

  it('opens a referenced input version instead of substituting a newer record', async () => {
    const first = material({ version: '1', latest_version: '2', content: { ...material().content, text: '实际使用的第一版计划。' } });
    const newest = material({ version: '2', latest_version: '2', title: '已经改写的计划', content: { ...material().content, text: '后来改写的新计划。' } }); const output = fileMaterial();
    const b = backend([first, newest, output]); render(<MaterialWorkspace {...b.props} initial={{ material_id: output.material_id, version: '1' }}/>);
    fireEvent.click(await screen.findByRole('tab', { name: '版本与来源' }));
    expect(await screen.findByText('使用 v1 · 当前 v2')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '查看使用的 v1' })); expect(await screen.findByText('实际使用的第一版计划。')).toBeVisible(); expect(screen.queryByText('后来改写的新计划。')).not.toBeInTheDocument(); expect(b.read).toHaveBeenCalledWith('p', 'material-plan', '1');
  });

  it('opens the exact checked new input version even when that input is outside the library page', async () => {
    const old = material(); const latest = material({ version: '2', latest_version: '2', content: { ...material().content, text: '后来保存的输入第二版。' } }); const output = fileMaterial();
    const b = backend([old, latest, output]); b.readAll.mockResolvedValue({ items: [b.indexValue(output)], total: 2, next_after: output.material_id });
    render(<MaterialWorkspace {...b.props} initial={{ material_id: output.material_id, version: '1' }}/>);
    fireEvent.click(await screen.findByRole('tab', { name: '版本与来源' }));
    expect(await screen.findByText('使用 v1 · 当前 v2')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '查看当前 v2' }));
    expect(await screen.findByText('后来保存的输入第二版。')).toBeVisible(); expect(b.read).toHaveBeenCalledWith('p', old.material_id, '2');
    expect(b.records.get(`${output.material_id}:1`)?.inputs).toEqual([{ material_id: old.material_id, version: '1' }]); expect(b.update).not.toHaveBeenCalled();
  });

  it('navigates from an output to its exact source Run', async () => {
    const source = material({ content: { ...material().content, text: '实际使用的第一版计划。' } }); const output = fileMaterial();
    const b = backend([source, output]); render(<MaterialWorkspace {...b.props} initial={{ material_id: output.material_id, version: '1' }}/>);
    fireEvent.click(await screen.findByRole('tab', { name: '版本与来源' }));
    fireEvent.click(await screen.findByRole('button', { name: /查看来源运行/ })); expect(b.openRun).toHaveBeenCalledWith('task-one', 'run-one');
  });

  it('puts the saved content before a long version note and reveals the complete note on demand', async () => {
    const note = '这次成果补充了实验条件、图表来源和对旧版的更正。'.repeat(40);
    const output = fileMaterial({ change_note: note }); const b = backend([output]);
    render(<MaterialWorkspace {...b.props} initial={{ material_id: output.material_id, version: '1' }}/>);
    const content = await screen.findByRole('region', { name: '版本内容' });
    fireEvent.click(screen.getByRole('tab', { name: '版本与来源' }));
    const summary = screen.getByText('版本说明'); const disclosure = summary.closest('details')!;
    expect(disclosure).not.toHaveAttribute('open');
    expect(within(disclosure).getByText(note)).not.toBeVisible();
    expect(content.compareDocumentPosition(disclosure) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(summary); expect(within(disclosure).getByText(note)).toBeVisible();
    expect(screen.getByRole('button', { name: '下载此版本' })).toBeVisible();
  });

  it('does not add an empty version-note disclosure to a record without a note', async () => {
    const value = material({ change_note: '' }); const b = backend([value]);
    render(<MaterialWorkspace {...b.props} initial={{ material_id: value.material_id, version: '1' }}/>);
    expect(await screen.findByRole('region', { name: '版本内容' })).toBeVisible();
    expect(screen.queryByText('版本说明')).not.toBeInTheDocument();
  });

  it('shows material-list failures without claiming the project has no records', async () => {
    const b = backend(); b.readAll.mockRejectedValueOnce(new ApiError('storage', '资料目录暂时不可读。', 503)); render(<MaterialWorkspace {...b.props}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('资料目录暂时不可读。'); expect(screen.queryByText(/还没有资料/)).not.toBeInTheDocument(); expect(b.failure).toHaveBeenCalled();
  });
});
