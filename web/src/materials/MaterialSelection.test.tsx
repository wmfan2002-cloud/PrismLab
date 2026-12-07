import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { material, materialIndex } from '../test/materialFixtures';
import MaterialSelection, { type MaterialOption } from './MaterialSelection';
import MaterialSelectionPreview from './MaterialVersionPreview';
import { materialRef } from './presentation';
import type { MaterialPage, MaterialRef, MaterialView } from './types';

const original = material({ title: '最初取样方案', version: '1', latest_version: '3', tags: ['基线'], content: { ...material().content, text: '# 初版\n\n仅使用初始样本。' } });
const current = material({ title: '扩展后的方案', version: '3', latest_version: '3', tags: ['扩展'], content: { ...material().content, text: '# 新版\n\n增加第二组样本。' } });
const other = material({ material_id: 'paper', title: '参考论文', category: '文献', tags: ['对照'] });
const page = (items: MaterialView[], after: string | null = null): MaterialPage => ({ items, total: items.length, next_after: after });
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(done => { resolve = done; }); return { promise, resolve }; }
function backend() {
  const api = new ApiClient('key').forConversation('p', 'one');
  const versions = vi.spyOn(api, 'materialVersions').mockResolvedValue(page([current, original]));
  const detail = vi.spyOn(api, 'material').mockImplementation(async (_project, id, version) => [current, original, other].find(item => item.material_id === id && item.version === version)!);
  const changed = vi.fn(); const failure = vi.fn();
  return { api, versions, detail, changed, failure };
}
function Selection({ api, items = [current, other], initial = [materialRef(original)], connected = true, disabled = false, changed = vi.fn(), failure = vi.fn() }: {
  api: ApiClient; items?: MaterialOption[]; initial?: MaterialRef[]; connected?: boolean; disabled?: boolean; changed?: (value: MaterialRef[]) => void; failure?: (error: ApiError) => void;
}) {
  const [selected, setSelected] = useState(initial);
  return <MaterialSelection api={api} projectId="p" items={items} selected={selected} onChange={next => { setSelected(next); changed(next); }} connected={connected} disabled={disabled} onFailure={failure}/>;
}

describe('material version selection and inline verification', () => {
  it('filters selected rows honestly and can reveal hidden selections without changing their versions', async () => {
    const b = backend(); render(<Selection {...b}/>);
    expect(await screen.findByRole('checkbox', { name: /最初取样方案/ })).toBeChecked();
    fireEvent.change(screen.getByRole('textbox', { name: '查找可用资料' }), { target: { value: '文献 对照' } });
    expect(screen.queryByRole('checkbox', { name: /最初取样方案/ })).not.toBeInTheDocument();
    expect(screen.getByRole('checkbox', { name: /参考论文/ })).not.toBeChecked();
    expect(screen.getByRole('status')).toHaveTextContent('已选 1 份 · 显示 1 份');
    fireEvent.click(screen.getByRole('button', { name: '查看未显示的 1 份已选资料' }));
    expect(screen.getByRole('textbox', { name: '查找可用资料' })).toHaveValue('');
    expect(screen.getByRole('checkbox', { name: '只看已选 1' })).toBeChecked();
    expect(screen.getByRole('combobox', { name: '最初取样方案的版本' })).toHaveValue('1');
    expect(screen.queryByRole('checkbox', { name: /参考论文/ })).not.toBeInTheDocument(); expect(b.changed).not.toHaveBeenCalled();
  });

  it('clears an empty search in place and never submits the parent form on Enter', async () => {
    const b = backend(); const saved = vi.fn(); const user = userEvent.setup();
    render(<form onSubmit={event => { event.preventDefault(); saved(); }}><Selection {...b}/><button type="submit">保存</button></form>);
    await screen.findByRole('checkbox', { name: /最初取样方案/ }); const search = screen.getByRole('textbox', { name: '查找可用资料' });
    await user.type(search, '无匹配内容{Enter}'); expect(saved).not.toHaveBeenCalled();
    expect(screen.getByText('没有匹配的资料，已有选择保持。')).toBeVisible();
    await user.click(screen.getByRole('button', { name: '清空资料搜索' })); expect(search).toHaveFocus();
    expect(screen.getByRole('checkbox', { name: /最初取样方案/ })).toBeChecked(); expect(b.changed).not.toHaveBeenCalled();
  });

  it('previews the exact historical version and returns to the same filter, selection and opener', async () => {
    const b = backend(); render(<Selection {...b}/>); await screen.findByRole('checkbox', { name: /最初取样方案/ });
    const search = screen.getByRole('textbox', { name: '查找可用资料' }); fireEvent.change(search, { target: { value: '基线' } });
    const opener = screen.getByRole('button', { name: '预览最初取样方案 v1' }); fireEvent.click(opener);
    expect(await screen.findByText('仅使用初始样本。')).toBeVisible();
    expect(screen.getByRole('heading', { name: '最初取样方案' })).toHaveFocus(); expect(search).not.toBeVisible();
    expect(screen.queryByText('增加第二组样本。')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '引用原文片段' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Agent 取证记录' })).not.toBeInTheDocument();
    expect(b.detail).toHaveBeenCalledWith('p', original.material_id, '1'); expect(b.changed).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '返回资料选择' }));
    expect(search).toHaveValue('基线'); expect(opener).toHaveFocus(); expect(screen.getByRole('combobox')).toHaveValue('1');
  });

  it('allows an unselected candidate to be checked without selecting it or fetching its history', async () => {
    const b = backend(); render(<Selection {...b} initial={[]}/>);
    fireEvent.click(screen.getByRole('button', { name: '预览扩展后的方案 v3' }));
    expect(await screen.findByText('增加第二组样本。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回资料选择' }));
    expect(screen.getByRole('checkbox', { name: /扩展后的方案/ })).not.toBeChecked();
    expect(b.changed).not.toHaveBeenCalled(); expect(b.versions).not.toHaveBeenCalled();
  });

  it('loads missing historical metadata explicitly instead of labeling the old version with the latest title', async () => {
    const b = backend(); const pending = deferred<MaterialView>(); b.versions.mockResolvedValue(page([current], 'older')); b.detail.mockReturnValue(pending.promise);
    render(<Selection {...b} items={[materialIndex(current)]}/>);
    await waitFor(() => expect(b.detail).toHaveBeenCalledWith('p', original.material_id, '1'));
    expect(screen.getByRole('checkbox', { name: /资料名称待读取/ })).toBeChecked();
    expect(screen.queryByRole('checkbox', { name: /扩展后的方案/ })).not.toBeInTheDocument();
    await act(async () => pending.resolve(original));
    expect(screen.getByRole('checkbox', { name: /最初取样方案/ })).toBeChecked();
    expect(screen.getByRole('combobox')).toHaveValue('1'); expect(screen.getByRole('button', { name: '加载更早版本' })).toBeVisible();
  });

  it('retries a failed first history read without dropping or upgrading the saved reference', async () => {
    const b = backend(); b.versions.mockRejectedValueOnce(new ApiError('storage', '版本列表暂不可读', 503));
    render(<Selection {...b}/>); expect(await screen.findByText(/部分版本暂未读到，已选 v1 保留/)).toBeVisible();
    fireEvent.click(screen.getByText('详情')); expect(screen.getByText(/版本列表暂不可读/)).toBeVisible();
    expect(screen.getByRole('combobox')).toHaveValue('1');
    fireEvent.click(screen.getByRole('button', { name: '重试读取版本' }));
    expect(await screen.findByRole('checkbox', { name: /最初取样方案/ })).toBeChecked();
    expect(b.versions).toHaveBeenCalledTimes(2); expect(b.changed).not.toHaveBeenCalled(); expect(b.failure).toHaveBeenCalledOnce();
  });

  it('retries an older page at the same cursor and removes duplicate versions', async () => {
    const b = backend(); b.versions.mockResolvedValueOnce(page([current], 'older')).mockRejectedValueOnce(new ApiError('storage', '旧版本分页暂不可读', 503)).mockResolvedValue(page([current, original]));
    render(<Selection {...b} initial={[materialRef(current)]}/>);
    fireEvent.click(await screen.findByRole('button', { name: '加载更早版本' }));
    expect(await screen.findByText(/部分版本暂未读到，已选 v3 保留/)).toBeVisible();
    fireEvent.click(screen.getByText('详情')); expect(screen.getByText(/旧版本分页暂不可读/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重试读取版本' }));
    expect(await screen.findByRole('option', { name: /^v1 / })).toBeInTheDocument();
    expect(screen.getAllByRole('option', { name: /^v3 / })).toHaveLength(1);
    expect(b.versions.mock.calls.slice(1)).toEqual([['p', current.material_id, 'older'], ['p', current.material_id, 'older']]);
    expect(b.changed).not.toHaveBeenCalled();
  });

  it('refuses mismatched historical detail and retries the exact reference', async () => {
    const b = backend(); b.versions.mockResolvedValue(page([current])); b.detail.mockResolvedValueOnce(other).mockResolvedValue(original);
    render(<Selection {...b}/>); expect(await screen.findByText(/部分版本暂未读到，已选 v1 保留/)).toBeVisible();
    fireEvent.click(screen.getByText('详情')); expect(screen.getByText(/返回的资料与所选版本不一致/)).toBeVisible();
    expect(screen.getByRole('combobox')).toHaveValue('1'); expect(screen.queryByRole('checkbox', { name: /最初取样方案/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试读取版本' }));
    expect(await screen.findByRole('checkbox', { name: /最初取样方案/ })).toBeChecked();
    expect(b.detail.mock.calls).toEqual([['p', original.material_id, '1'], ['p', original.material_id, '1']]);
  });

  it('refreshes version options after a new library revision without changing the chosen version', async () => {
    const b = backend(); const view = render(<Selection {...b}/>); await screen.findByRole('checkbox', { name: /最初取样方案/ });
    const newer = material({ title: '另一轮更新', version: '4', latest_version: '4' }); b.versions.mockResolvedValue(page([newer, { ...original, latest_version: '4' }]));
    view.rerender(<Selection {...b} items={[newer, other]}/>);
    expect(await screen.findByRole('option', { name: /^v4 · 最新/ })).toBeInTheDocument();
    expect(screen.getByRole('combobox')).toHaveValue('1'); expect(b.changed).not.toHaveBeenCalled(); expect(b.versions).toHaveBeenCalledTimes(2);
  });

  it.each(['project', 'conversation', 'client'] as const)('ignores an obsolete older page after the %s changes', async kind => {
    const b = backend(); const late = deferred<MaterialPage>(); b.versions.mockResolvedValueOnce(page([current], 'older')).mockReturnValue(late.promise);
    const props = { api: b.api, projectId: 'p', items: [current], selected: [materialRef(current)], onChange: b.changed, connected: true, onFailure: b.failure };
    const view = render(<MaterialSelection {...props}/>); fireEvent.click(await screen.findByRole('button', { name: '加载更早版本' }));
    const nextApi = new ApiClient('new-key').forConversation(kind === 'project' ? 'q' : 'p', kind === 'conversation' ? 'two' : 'one');
    vi.spyOn(nextApi, 'materialVersions').mockResolvedValue(page([current]));
    view.rerender(<MaterialSelection {...props} api={nextApi} projectId={kind === 'project' ? 'q' : 'p'}/>);
    await act(async () => late.resolve(page([original])));
    expect(screen.queryByRole('option', { name: /^v1 / })).not.toBeInTheDocument();
    expect(screen.getByRole('combobox')).toHaveValue('3'); expect(b.changed).not.toHaveBeenCalled();
  });

  it('keeps local choices usable while offline and respects a disabled editor', async () => {
    const b = backend(); const view = render(<Selection {...b} initial={[]} connected={false}/>);
    fireEvent.click(screen.getByRole('checkbox', { name: /扩展后的方案/ })); expect(b.changed).toHaveBeenLastCalledWith([materialRef(current)]);
    expect(screen.getByRole('button', { name: '预览扩展后的方案 v3' })).toBeDisabled(); expect(b.versions).not.toHaveBeenCalled();
    view.rerender(<Selection {...b} connected={false} disabled/>);
    expect(screen.getByRole('checkbox', { name: /扩展后的方案/ })).toBeDisabled(); expect(screen.getByRole('textbox')).toBeDisabled();
  });
});

describe('exact version preview recovery', () => {
  it('rejects a wrong version response and retries without replacing the requested version', async () => {
    const b = backend(); b.detail.mockResolvedValueOnce(current).mockResolvedValue(original);
    render(<MaterialSelectionPreview api={b.api} projectId="p" target={materialRef(original)} connected onFailure={b.failure} onBack={vi.fn()}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('返回的资料与所选版本不一致');
    expect(screen.queryByText('增加第二组样本。')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试读取此版本' }));
    expect(await screen.findByText('仅使用初始样本。')).toBeVisible();
    expect(b.detail.mock.calls).toEqual([['p', original.material_id, '1'], ['p', original.material_id, '1']]);
  });

  it('discards a disconnected pending read and retries that version on reconnect', async () => {
    const b = backend(); const late = deferred<MaterialView>(); b.detail.mockReturnValueOnce(late.promise).mockResolvedValue(original);
    const props = { api: b.api, projectId: 'p', target: materialRef(original), connected: true, onFailure: b.failure, onBack: vi.fn() };
    const view = render(<MaterialSelectionPreview {...props}/>); expect(await screen.findByText('正在读取 v1…')).toBeVisible();
    view.rerender(<MaterialSelectionPreview {...props} connected={false}/>);
    expect(screen.queryByText('正在读取 v1…')).not.toBeInTheDocument(); expect(screen.getByText(/连接中断/)).toBeVisible();
    await act(async () => late.resolve(original)); expect(screen.queryByText('仅使用初始样本。')).not.toBeInTheDocument();
    view.rerender(<MaterialSelectionPreview {...props}/>); expect(await screen.findByText('仅使用初始样本。')).toBeVisible(); expect(b.detail).toHaveBeenCalledTimes(2);
  });

  it('never shows a previous conversation response inside a newer preview', async () => {
    const b = backend(); const late = deferred<MaterialView>(); b.detail.mockReturnValue(late.promise);
    const nextApi = new ApiClient('key').forConversation('p', 'two'); vi.spyOn(nextApi, 'material').mockResolvedValue(current);
    const props = { projectId: 'p', connected: true, onFailure: b.failure, onBack: vi.fn() };
    const view = render(<MaterialSelectionPreview {...props} api={b.api} target={materialRef(original)}/>);
    view.rerender(<MaterialSelectionPreview {...props} api={nextApi} target={materialRef(current)}/>);
    expect(await screen.findByText('增加第二组样本。')).toBeVisible(); await act(async () => late.resolve(original));
    expect(screen.queryByText('仅使用初始样本。')).not.toBeInTheDocument();
    expect(within(screen.getByRole('region', { name: '核对资料版本' })).getByText('v3', { exact: true })).toBeVisible();
  });
});
