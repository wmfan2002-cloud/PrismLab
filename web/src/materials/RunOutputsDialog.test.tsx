import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { fileMaterial, material, materialIndex, runMaterials } from '../test/materialFixtures';
import RunOutputsDialog from './RunOutputsDialog';
import type { RunMaterials } from './types';

const target = { taskId: 'task-one', runId: 'run-one', label: '核对测量结果' };
const first = material({ title: '核对证据', latest_version: '3', origin: fileMaterial().origin });
const second = material({ material_id: 'recommendation', title: '选择依据', origin: fileMaterial().origin });
const page = (items = [first], after: string | null = null) => runMaterials({ outputs: items.map(materialIndex), outputs_total: after ? 2 : items.length, outputs_next_after: after });
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(done => { resolve = done; }); return { promise, resolve }; }
function backend() {
  const api = new ApiClient('key').forConversation('p', 'one');
  const list = vi.spyOn(api, 'runMaterials').mockResolvedValue(page());
  const detail = vi.spyOn(api, 'material').mockResolvedValue(first);
  const failure = vi.fn(); const close = vi.fn();
  const props = { api, projectId: 'p', target, connected: true, onClose: close, onFailure: failure };
  return { api, list, detail, props, failure, close };
}

describe('saved outputs reached from a specific run', () => {
  it('opens the exact registered version and returns to the same list position and trigger', async () => {
    const b = backend(); render(<RunOutputsDialog {...b.props}/>);
    const row = await screen.findByRole('button', { name: /核对证据/ });
    expect(b.list).toHaveBeenCalledWith('p', 'task-one', 'run-one', { input_limit: 1, outputs_limit: 30 });
    expect(b.detail).not.toHaveBeenCalled(); const viewport = row.closest('.modal-body')!; viewport.scrollTop = 133;
    row.focus(); fireEvent.click(row);
    expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible(); expect(row).not.toBeVisible();
    expect(b.detail).toHaveBeenCalledWith('p', first.material_id, '1');
    expect(screen.getByText('计划 · 当前最新 v3')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回成果列表' })); expect(row).toHaveFocus(); expect(viewport.scrollTop).toBe(133);
    expect(b.list).toHaveBeenCalledOnce(); expect(b.detail).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '返回对话' })); expect(b.close).toHaveBeenCalledOnce();
  });
  it('restores the originating plan button after closing the reader', async () => {
    const b = backend(); function Host() { const [open, setOpen] = useState(false); return <><button onClick={() => setOpen(true)}>查看这一步成果</button>{open && <RunOutputsDialog {...b.props} onClose={() => setOpen(false)}/>}</>; }
    render(<Host/>); const opener = screen.getByRole('button', { name: '查看这一步成果' }); opener.focus(); fireEvent.click(opener);
    await screen.findByRole('button', { name: /核对证据/ }); fireEvent.click(screen.getByRole('button', { name: '返回对话' })); expect(opener).toHaveFocus();
  });
  it('keeps multiple exact versions, deduplicates a repeated page and retries the same cursor', async () => {
    const b = backend(); b.list.mockResolvedValueOnce(page([first], 'next')).mockRejectedValueOnce(new ApiError('storage', '下一页暂不可读')).mockResolvedValue(page([first, { ...first, version: '2' }]));
    render(<RunOutputsDialog {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '加载更多成果' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('下一页暂不可读'); expect(screen.getByRole('button', { name: /核对证据/ })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重试读取成果' })); await waitFor(() => expect(screen.getAllByRole('button', { name: /核对证据/ })).toHaveLength(2));
    expect(screen.getByText('已载入 2 / 2 个成果版本')).toBeVisible(); expect(b.list.mock.calls[1]).toEqual(b.list.mock.calls[2]); expect(b.list.mock.calls[2][3]?.outputs_after).toBe('next');
  });
  it('retains prior results on refresh failure and replaces them after an explicit refresh', async () => {
    const b = backend(); render(<RunOutputsDialog {...b.props}/>); await screen.findByRole('button', { name: /核对证据/ });
    b.list.mockRejectedValueOnce(new ApiError('storage', '列表读取失败')).mockResolvedValue(page([second]));
    fireEvent.click(screen.getByRole('button', { name: '刷新成果' })); await screen.findByRole('alert');
    expect(screen.getByRole('button', { name: /核对证据/ })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重试读取成果' })); await screen.findByRole('button', { name: /选择依据/ }); expect(screen.queryByRole('button', { name: /核对证据/ })).not.toBeInTheDocument();
  });
  it('does not interpret a failed read as an empty result', async () => {
    const b = backend(); b.list.mockRejectedValueOnce(new ApiError('storage', '成果暂不可读')).mockResolvedValue(page([]));
    render(<RunOutputsDialog {...b.props}/>); expect(await screen.findByRole('alert')).toHaveTextContent('成果暂不可读'); expect(screen.queryByText(/还没有登记/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试读取成果' })); expect(await screen.findByText(/这次运行还没有登记成果版本/)).toBeVisible();
    expect(b.detail).not.toHaveBeenCalled(); expect(screen.queryByRole('link')).not.toBeInTheDocument();
  });
  it('rejects a relation page for another run, then retries the same run', async () => {
    const b = backend(); b.list.mockResolvedValueOnce({ ...page(), run_id: 'other-run' }).mockResolvedValue(page());
    render(<RunOutputsDialog {...b.props}/>); expect(await screen.findByRole('alert')).toHaveTextContent('不属于所选运行');
    expect(screen.queryByRole('button', { name: /核对证据/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试读取成果' })); await screen.findByRole('button', { name: /核对证据/ }); expect(b.list.mock.calls[0]).toEqual(b.list.mock.calls[1]);
  });
  it.each([null, { task_id: 'other-task', run_id: 'run-one', revision: 1 }, { task_id: 'task-one', run_id: 'other-run', revision: 1 }])('rejects a version with wrong run ownership: %j', async origin => {
    const b = backend(); b.detail.mockResolvedValueOnce({ ...first, origin }).mockResolvedValue(first);
    render(<RunOutputsDialog {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: /核对证据/ }));
    expect(await screen.findByRole('alert')).toHaveTextContent('返回的成果不属于所选运行'); expect(screen.queryByText('先核对基线，再做对照实验。')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试读取此版本' })); expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible(); expect(b.detail.mock.calls[0]).toEqual(b.detail.mock.calls[1]);
  });
  it('ignores a disconnected in-flight response and reads again on reconnect', async () => {
    const b = backend(); const late = deferred<RunMaterials>(); b.list.mockReturnValueOnce(late.promise).mockResolvedValue(page());
    const view = render(<RunOutputsDialog {...b.props}/>); view.rerender(<RunOutputsDialog {...b.props} connected={false}/>);
    await act(async () => late.resolve(page())); expect(screen.queryByRole('button', { name: /核对证据/ })).not.toBeInTheDocument(); expect(screen.getByText(/连接中断/)).toBeVisible();
    view.rerender(<RunOutputsDialog {...b.props}/>); expect(await screen.findByRole('button', { name: /核对证据/ })).toBeVisible();
  });
  it.each(['project', 'conversation', 'run', 'client'] as const)('ignores an obsolete page after changing %s', async kind => {
    const b = backend(); const late = deferred<RunMaterials>(); b.list.mockResolvedValueOnce(page([first], 'next')).mockReturnValue(late.promise);
    const view = render(<RunOutputsDialog {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '加载更多成果' }));
    const projectId = kind === 'project' ? 'q' : 'p'; const api = new ApiClient('renewed').forConversation(projectId, kind === 'conversation' ? 'two' : 'one');
    const nextTarget = kind === 'run' ? { ...target, runId: 'run-two' } : target;
    vi.spyOn(api, 'runMaterials').mockResolvedValue({ ...page([second]), run_id: nextTarget.runId });
    view.rerender(<RunOutputsDialog {...b.props} api={api} projectId={projectId} target={nextTarget}/>);
    await screen.findByRole('button', { name: /选择依据/ }); await act(async () => late.resolve(page([{ ...first, title: '迟到的旧资料' }])));
    expect(screen.queryByRole('button', { name: /迟到的旧资料/ })).not.toBeInTheDocument();
    expect(within(screen.getByRole('dialog')).getByText('已载入 1 / 1 个成果版本')).toBeVisible();
  });
});
