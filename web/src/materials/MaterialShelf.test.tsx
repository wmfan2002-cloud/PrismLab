import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { material } from '../test/materialFixtures';
import MaterialShelf from './MaterialShelf';
import type { MaterialPage } from './types';

const page = (version = '1'): MaterialPage => ({ items: [material({ version, latest_version: version })], total: 1, next_after: null });
const props = (api = new ApiClient('test')) => ({ api, projectId: 'p', connected: true, active: true, onOpen: vi.fn(), onManage: vi.fn(), onShared: vi.fn(), onFailure: vi.fn() });
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe('chat-adjacent material shelf', () => {
  it('uses the host heading when embedded and keeps its standalone title and actions', async () => {
    const state = props(); vi.spyOn(state.api, 'materials').mockResolvedValue(page()); const view = render(<MaterialShelf {...state} embedded/>);
    await screen.findByText('研究问题与验证计划'); expect(screen.queryByRole('heading', { name: '资料与成果' })).not.toBeInTheDocument();
    expect(screen.getByRole('searchbox', { name: '搜索成果' })).toBeVisible(); expect(screen.getByRole('button', { name: '刷新成果列表' })).toBeEnabled(); expect(screen.getByText('1 份资料')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '管理资料' })); fireEvent.click(screen.getByRole('button', { name: '共享成果' })); expect(state.onManage).toHaveBeenCalledOnce(); expect(state.onShared).toHaveBeenCalledOnce();
    view.rerender(<MaterialShelf {...state}/>); expect(screen.getByRole('heading', { name: '资料与成果' })).toBeVisible(); expect(screen.getAllByRole('button', { name: '刷新成果列表' })).toHaveLength(1);
  });
  it('reads only when visible, searches the loaded page and pins the displayed version', async () => {
    const state = props(); const read = vi.spyOn(state.api, 'materials').mockResolvedValue(page());
    const { rerender } = render(<MaterialShelf {...state} active={false}/>); expect(read).not.toHaveBeenCalled();
    rerender(<MaterialShelf {...state}/>); await screen.findByText('研究问题与验证计划');
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索成果' }), { target: { value: '找不到' } }); expect(screen.getByText('没有匹配的成果')).toBeVisible();
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索成果' }), { target: { value: '检索' } });
    fireEvent.click(screen.getByRole('button', { name: /研究问题与验证计划/ })); expect(state.onOpen).toHaveBeenLastCalledWith({ material_id: 'material-plan', version: '1' });
    fireEvent.click(screen.getByRole('button', { name: '管理资料' })); expect(state.onManage).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '共享成果' })); expect(state.onShared).toHaveBeenCalledOnce();
    rerender(<MaterialShelf {...state} active={false}/>); fireEvent(window, new Event('focus')); expect(read).toHaveBeenCalledOnce();
  });
  it('does not silently upgrade a selected old version on refresh', async () => {
    const state = props(); const read = vi.spyOn(state.api, 'materials').mockResolvedValue(page());
    render(<MaterialShelf {...state} selected={{ material_id: 'material-plan', version: '1' }}/>);
    expect(await screen.findByRole('button', { name: /研究问题与验证计划/ })).toHaveAttribute('aria-current', 'true');
    read.mockResolvedValue(page('2')); fireEvent.click(screen.getByRole('button', { name: '刷新成果列表' }));
    await waitFor(() => expect(screen.getByRole('button', { name: /研究问题与验证计划/ })).toHaveTextContent('v2'));
    expect(screen.getByRole('button', { name: /研究问题与验证计划/ })).not.toHaveAttribute('aria-current'); expect(state.onOpen).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /研究问题与验证计划/ })); expect(state.onOpen).toHaveBeenCalledWith({ material_id: 'material-plan', version: '2' });
  });
  it('keeps a partial list honest and leaves the complete library reachable', async () => {
    const state = props(); const pending = deferred<MaterialPage>();
    vi.spyOn(state.api, 'materials').mockResolvedValueOnce({ ...page(), total: 80, next_after: 'cursor' }).mockReturnValue(pending.promise);
    render(<MaterialShelf {...state}/>);
    expect(await screen.findByText('已载入 1 / 80 份')).toBeVisible(); expect(screen.getByRole('searchbox', { name: '搜索成果' })).toBeVisible();
    expect(screen.getByRole('button', { name: '加载更多资料' })).toBeVisible();
    expect(screen.queryByRole('button', { name: '打开资料库' })).not.toBeInTheDocument(); expect(screen.getAllByRole('button', { name: '管理资料' })).toHaveLength(1);
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索成果' }), { target: { value: '未载入的报告' } }); expect(screen.getByText('已载入成果中没有匹配项')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '管理资料' })); expect(state.onManage).toHaveBeenCalledOnce();
  });
  it('retains loaded content and offers a retry after a failed refresh', async () => {
    const state = props(); const read = vi.spyOn(state.api, 'materials').mockResolvedValue(page());
    const { rerender } = render(<MaterialShelf {...state}/>); await screen.findByText('研究问题与验证计划');
    read.mockRejectedValueOnce(new ApiError('unavailable', '暂时不可读', 503)); fireEvent.click(screen.getByRole('button', { name: '刷新成果列表' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('暂时不可读'); expect(screen.getByText('研究问题与验证计划')).toBeVisible();
    expect(state.onFailure).toHaveBeenCalledOnce(); fireEvent.click(screen.getByRole('button', { name: '刷新成果列表' })); await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
    rerender(<MaterialShelf {...state} connected={false}/>); expect(screen.getByText('研究问题与验证计划')).toBeVisible(); expect(screen.getByRole('button', { name: '管理资料' })).toBeDisabled();
  });
  it('does not call a still-unloaded library empty when its first page has no items', async () => {
    const state = props(); vi.spyOn(state.api, 'materials').mockResolvedValue({ items: [], total: 80, next_after: 'cursor' }); render(<MaterialShelf {...state}/>);
    expect(await screen.findByText('尚未载入成果')).toBeVisible(); expect(screen.queryByText('还没有资料')).not.toBeInTheDocument();
    expect(screen.getByText('继续加载即可查看。')).toBeVisible(); expect(screen.getByRole('button', { name: '加载更多资料' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '管理资料' })); expect(state.onManage).toHaveBeenCalledOnce();
  });
  it('rejects late content from another conversation without showing it in the new shelf', async () => {
    const first = props(new ApiClient('test').forConversation('p', 'first')); const late = deferred<MaterialPage>(); vi.spyOn(first.api, 'materials').mockReturnValue(late.promise);
    const second = props(new ApiClient('test').forConversation('p', 'second')); vi.spyOn(second.api, 'materials').mockResolvedValue({ items: [], total: 0, next_after: null });
    const { rerender } = render(<MaterialShelf {...first}/>); rerender(<MaterialShelf {...second}/>);
    await screen.findByText('还没有资料'); await act(async () => { late.resolve(page()); });
    expect(screen.queryByText('研究问题与验证计划')).not.toBeInTheDocument(); expect(screen.getByText('0 份资料')).toBeVisible();
  });
});
