import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { material } from '../test/materialFixtures';
import MaterialReferences from './MaterialReferences';
import type { MaterialRef, MaterialView } from './types';

function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
function props(api = new ApiClient('test'), values: MaterialRef[] = [{ material_id: 'input', version: '1' }]) {
  return { api, projectId: 'p', values, materials: [] as MaterialView[], connected: true, disabled: false, onOpen: vi.fn(), onFailure: vi.fn() };
}

describe('saved output input version checks', () => {
  it('checks every exact reference outside the loaded page and opens either the used or precise newer version', async () => {
    const values = Array.from({ length: 7 }, (_, i) => ({ material_id: `input-${i}`, version: i ? '1' : '9007199254740993' })); const p = props(undefined, values);
    const read = vi.spyOn(p.api, 'material').mockImplementation(async (_project, id, version) => material({ material_id: id, version, latest_version: id === 'input-0' ? '9007199254740994' : '1', title: `准确标题 ${id}` }));
    const list = vi.spyOn(p.api, 'materials');
    render(<MaterialReferences {...p} materials={[material({ material_id: 'unrelated', latest_version: '999' })]}/>);
    expect(await screen.findByText('1 份输入有新版本')).toBeVisible(); await waitFor(() => expect(read).toHaveBeenCalledTimes(7));
    for (const ref of values) expect(read).toHaveBeenCalledWith('p', ref.material_id, ref.version);
    expect(list).not.toHaveBeenCalled(); expect(await screen.findAllByText('使用 v1 · 仍是当前版本')).toHaveLength(6);
    const row = within(screen.getByText('准确标题 input-0').closest('li')!);
    expect(row.getByText('使用 v9007199254740993 · 当前 v9007199254740994')).toBeVisible();
    fireEvent.click(row.getByRole('button', { name: '查看使用的 v9007199254740993' })); expect(p.onOpen).toHaveBeenLastCalledWith(values[0]);
    fireEvent.click(row.getByRole('button', { name: '查看当前 v9007199254740994' })); expect(p.onOpen).toHaveBeenLastCalledWith({ material_id: 'input-0', version: '9007199254740994' });
    expect(values[0].version).toBe('9007199254740993');
  });

  it('keeps partial failures explicit instead of inferring currency from cached metadata, and retries exact references', async () => {
    const p = props(undefined, [{ material_id: 'changed', version: '1' }, { material_id: 'missing', version: '1' }]);
    const read = vi.spyOn(p.api, 'material').mockImplementation(async (_project, id, version) => {
      if (id === 'missing') throw new ApiError('not_found', '资料暂不可读', 404);
      return material({ material_id: id, version, latest_version: '2', title: id });
    });
    render(<MaterialReferences {...p} materials={[material({ material_id: 'missing', latest_version: '1', title: '缓存标题' })]}/>);
    expect(await screen.findByText('使用 v1 · 无法核对当前版本')).toBeVisible(); expect(screen.getByText('1 份输入有新版本')).toBeVisible();
    const unavailable = within(screen.getByText('缓存标题').closest('li')!); fireEvent.click(unavailable.getByRole('button', { name: '查看使用的 v1' })); expect(p.onOpen).toHaveBeenLastCalledWith(p.values[1]);
    expect(unavailable.queryByRole('button', { name: /查看当前/ })).not.toBeInTheDocument(); expect(p.onFailure).toHaveBeenCalledOnce();
    read.mockImplementation(async (_project, id, version) => material({ material_id: id, version, latest_version: '1' }));
    fireEvent.click(screen.getByRole('button', { name: '重新核对输入版本' })); await waitFor(() => expect(screen.getAllByText('使用 v1 · 仍是当前版本')).toHaveLength(2));
    expect(read).toHaveBeenCalledTimes(4); expect(screen.queryByText('1 份输入有新版本')).not.toBeInTheDocument();
  });

  it.each([
    { material_id: 'another-input' }, { version: '2' }, { latest_version: '0' }, { latest_version: 'unknown' },
  ])('does not report a mismatched or malformed read as current: %j', async invalid => {
    const p = props(); vi.spyOn(p.api, 'material').mockResolvedValue(material({ material_id: 'input', ...invalid }));
    render(<MaterialReferences {...p}/>); expect(await screen.findByText('使用 v1 · 无法核对当前版本')).toBeVisible();
    expect(p.onFailure).toHaveBeenCalledWith(expect.objectContaining({ code: 'material_version_mismatch' })); expect(screen.queryByText(/仍是当前版本/)).not.toBeInTheDocument();
  });

  it('ignores an old output reference read after another output is selected', async () => {
    const p = props(); const old = deferred<MaterialView>();
    vi.spyOn(p.api, 'material').mockImplementation(async (_project, id) => id === 'input' ? old.promise : material({ material_id: id, title: '第二份成果的输入' }));
    const view = render(<MaterialReferences {...p}/>);
    view.rerender(<MaterialReferences {...p} values={[{ material_id: 'second-input', version: '1' }]}/>);
    await screen.findByText('第二份成果的输入'); await act(async () => old.resolve(material({ material_id: 'input', title: '不再查看的第一份输入', latest_version: '7' })));
    expect(screen.queryByText('不再查看的第一份输入')).not.toBeInTheDocument(); expect(screen.queryByText(/有新版本/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看使用的 v1' })); expect(p.onOpen).toHaveBeenLastCalledWith({ material_id: 'second-input', version: '1' });
  });

  it('does not reuse a same-ID result or late response in another conversation', async () => {
    const oldApi = new ApiClient('test').forConversation('p', 'first'); const nextApi = new ApiClient('test').forConversation('p', 'second'); const pending = deferred<MaterialView>(); const p = props(oldApi);
    vi.spyOn(oldApi, 'material').mockReturnValue(pending.promise); vi.spyOn(nextApi, 'material').mockResolvedValue(material({ material_id: 'input', title: '本对话的输入' }));
    const view = render(<MaterialReferences {...p}/>); view.rerender(<MaterialReferences {...p} api={nextApi}/>);
    await screen.findByText('本对话的输入'); await act(async () => pending.resolve(material({ material_id: 'input', title: '其他对话的标题', latest_version: '9' })));
    expect(screen.queryByText('其他对话的标题')).not.toBeInTheDocument(); expect(screen.getByText('使用 v1 · 仍是当前版本')).toBeVisible();
  });

  it('keeps the exact reference while disconnected, discards late reads, and checks again after reconnecting', async () => {
    const p = props(); const pending = deferred<MaterialView>(); const read = vi.spyOn(p.api, 'material').mockReturnValueOnce(pending.promise).mockResolvedValue(material({ material_id: 'input', title: '重连后的输入', latest_version: '3' }));
    const view = render(<MaterialReferences {...p}/>); view.rerender(<MaterialReferences {...p} connected={false}/>);
    await act(async () => pending.resolve(material({ material_id: 'input', title: '过期响应', latest_version: '2' })));
    expect(screen.getByText('使用 v1 · 无法核对当前版本')).toBeVisible(); expect(screen.queryByText('过期响应')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '重新核对输入版本' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '查看使用的 v1' })); expect(p.onOpen).toHaveBeenCalledWith({ material_id: 'input', version: '1' });
    view.rerender(<MaterialReferences {...p}/>); expect(await screen.findByText('使用 v1 · 当前 v3')).toBeVisible(); expect(read).toHaveBeenCalledTimes(2);
  });

  it('checks imported inputs only as local copies and never follows their private source', async () => {
    const api = new ApiClient('test').forConversation('p', 'receiver'); const p = props(api, [{ material_id: 'local-copy', version: '1' }]);
    const scope = vi.spyOn(api, 'forConversation'); const read = vi.spyOn(api, 'material').mockResolvedValue(material({ material_id: 'local-copy', latest_version: '2', shared_source: { publication_id: 'published', project_id: 'p', conversation_id: 'private-source', conversation_name: '原始团队', material_id: 'source', version: '7', origin: null } }));
    render(<MaterialReferences {...p}/>); expect(await screen.findByText('使用 v1 · 当前 v2')).toBeVisible(); expect(screen.getByText(/源版本 v7.*按本对话副本核对/)).toBeVisible();
    expect(read.mock.calls).toEqual([['p', 'local-copy', '1']]); expect(scope).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '查看当前 v2' })); expect(p.onOpen).toHaveBeenCalledWith({ material_id: 'local-copy', version: '2' });
  });

  it('refreshes the complete saved references when returning to the window without rewriting them', async () => {
    const p = props(); const read = vi.spyOn(p.api, 'material').mockResolvedValueOnce(material({ material_id: 'input' })).mockResolvedValueOnce(material({ material_id: 'input', latest_version: '3' }));
    render(<MaterialReferences {...p}/>); await screen.findByText('使用 v1 · 仍是当前版本'); fireEvent(window, new Event('focus'));
    expect(await screen.findByText('使用 v1 · 当前 v3')).toBeVisible(); expect(read.mock.calls).toEqual([['p', 'input', '1'], ['p', 'input', '1']]); expect(p.values).toEqual([{ material_id: 'input', version: '1' }]);
  });

  it('rechecks exact inputs when library polling discovers a newer version without rereading for unrelated changes', async () => {
    const p = props(); const read = vi.spyOn(p.api, 'material').mockResolvedValueOnce(material({ material_id: 'input' })).mockResolvedValueOnce(material({ material_id: 'input', latest_version: '2' }));
    const view = render(<MaterialReferences {...p} materials={[material({ material_id: 'input' })]}/>);
    await screen.findByText('使用 v1 · 仍是当前版本');
    view.rerender(<MaterialReferences {...p} materials={[material({ material_id: 'input' }), material({ material_id: 'other', latest_version: '3' })]}/>);
    expect(read).toHaveBeenCalledTimes(1);
    view.rerender(<MaterialReferences {...p} materials={[material({ material_id: 'input', version: '2', latest_version: '2' })]}/>);
    expect(await screen.findByText('使用 v1 · 当前 v2')).toBeVisible();
    expect(read.mock.calls).toEqual([['p', 'input', '1'], ['p', 'input', '1']]);
    expect(p.values).toEqual([{ material_id: 'input', version: '1' }]);
  });
});
