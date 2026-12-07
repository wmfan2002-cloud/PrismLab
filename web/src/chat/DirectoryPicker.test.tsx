import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, saveToken, type DirectoryPickerResult } from '../api';
import App from '../App';
import { chatBackend, project } from '../test/chatFixtures';
import ProjectEntry from './ProjectEntry';
import { useDirectoryPicker, type DirectoryPickerApi } from './useDirectoryPicker';

function operation(state: DirectoryPickerResult['state'] = 'pending', requestId = 'directory-test', directory: string | null = null): DirectoryPickerResult {
  return { request_id: requestId, state, directory, message: null };
}
function pickerApi() {
  return {
    directoryPickerSupport: vi.fn().mockResolvedValue({ supported: true }),
    startDirectoryPicker: vi.fn().mockImplementation(async ({ request_id }) => operation('pending', request_id)),
    directoryPicker: vi.fn().mockImplementation(async requestId => operation('selected', requestId, 'D:\\research\\已存在目录')),
  } satisfies DirectoryPickerApi;
}
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

describe('system directory selection', () => {
  it('shows the app navigation lock while a dialog waits and restores controls after cancellation', async () => {
    const { state } = chatBackend(); state.projects = []; const api = pickerApi();
    api.directoryPicker.mockImplementation(async requestId => operation('pending', requestId));
    vi.spyOn(ApiClient.prototype, 'directoryPickerSupport').mockImplementation(api.directoryPickerSupport);
    vi.spyOn(ApiClient.prototype, 'startDirectoryPicker').mockImplementation(api.startDirectoryPicker);
    vi.spyOn(ApiClient.prototype, 'directoryPicker').mockImplementation(api.directoryPicker);
    const register = vi.spyOn(ApiClient.prototype, 'registerProject');
    saveToken('key'); render(<App/>);
    const entry = await screen.findByRole('region', { name: '选择项目' });
    const choose = within(entry).getByRole('button', { name: '打开文件夹' });
    await waitFor(() => expect(choose).toBeEnabled()); fireEvent.click(choose);
    const nav = screen.getByRole('complementary', { name: '主导航' });
    const home = within(nav).getByRole('button', { name: '返回项目入口' });
    await waitFor(() => expect(home).toBeDisabled());
    expect(within(nav).getByRole('button', { name: '设置' })).toBeDisabled();
    expect(within(nav).getByRole('button', { name: '资源库' })).toBeDisabled();
    expect(within(nav).getByRole('button', { name: '新对话' })).toBeDisabled();
    const openFolderButtons = within(nav).getAllByRole('button', { name: '打开文件夹' });
    expect(openFolderButtons.length).toBeGreaterThanOrEqual(1);
    for (const button of openFolderButtons) expect(button).toBeDisabled();
    const requestId = api.startDirectoryPicker.mock.calls[0][0].request_id;
    api.directoryPicker.mockResolvedValue(operation('cancelled', requestId));
    await waitFor(() => expect(home).toBeEnabled());
    expect(within(nav).getByRole('button', { name: '设置' })).toBeEnabled();
    expect(register).not.toHaveBeenCalled();
  });
  it('keeps the original directory request when X is blocked and then cancelled', async () => {
    const { state } = chatBackend(); state.projects = []; const api = pickerApi(); api.directoryPicker.mockImplementation(async requestId => operation('pending', requestId));
    vi.spyOn(ApiClient.prototype, 'directoryPickerSupport').mockImplementation(api.directoryPickerSupport);
    vi.spyOn(ApiClient.prototype, 'startDirectoryPicker').mockImplementation(api.startDirectoryPicker);
    vi.spyOn(ApiClient.prototype, 'directoryPicker').mockImplementation(api.directoryPicker);
    vi.spyOn(ApiClient.prototype, 'service').mockResolvedValue({ service_id: 'boot-directory', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    const stop = vi.spyOn(ApiClient.prototype, 'shutdown'); const register = vi.spyOn(ApiClient.prototype, 'registerProject');
    saveToken('key'); render(<App/>); const entry = await screen.findByRole('region', { name: '选择项目' });
    const choose = within(entry).getByRole('button', { name: '打开文件夹' });
    await waitFor(() => expect(choose).toBeEnabled()); fireEvent.click(choose);
    await waitFor(() => expect(screen.getByRole('button', { name: '设置' })).toBeDisabled());
    const original = api.startDirectoryPicker.mock.calls[0][0].request_id; const requestId = 'd'.repeat(32); const bridge = window.__PRISMLAB_DESKTOP_EXIT__!;
    await act(async () => { bridge.request({ version: 1, requestId, serviceId: 'boot-directory', ownership: 'owned', serviceEnded: false }); });
    expect(screen.getByRole('button', { name: '确认关闭' })).toBeEnabled(); expect(bridge.status(requestId).disposition).toBe('presented');
    fireEvent.keyDown(document, { key: 'Escape' }); expect(bridge.status(requestId).disposition).toBe('cancelled');
    expect(screen.getByRole('button', { name: '设置' })).toBeDisabled(); expect(api.startDirectoryPicker).toHaveBeenCalledOnce();
    api.directoryPicker.mockResolvedValue(operation('cancelled', original));
    await waitFor(() => expect(screen.getByRole('button', { name: '设置' })).toBeEnabled());
    expect(api.directoryPicker.mock.calls.every(([id]) => id === original)).toBe(true); expect(stop).not.toHaveBeenCalled(); expect(register).not.toHaveBeenCalled();
  });
  it('locks conversation creation and quick switching while the sidebar system picker waits', async () => {
    chatBackend(project({ conversation_id: 'default', default_conversation_id: 'default', conversation_name: '主要对话' }));
    vi.spyOn(ApiClient.prototype, 'conversations').mockResolvedValue({ items: [{ project_id: 'project-research', conversation_id: 'default', name: '主要对话', workspace: 'D:\\research', open: true, status: 'idle' }] });
    const api = pickerApi(); api.directoryPicker.mockImplementation(async requestId => operation('pending', requestId));
    vi.spyOn(ApiClient.prototype, 'directoryPickerSupport').mockImplementation(api.directoryPickerSupport);
    vi.spyOn(ApiClient.prototype, 'startDirectoryPicker').mockImplementation(api.startDirectoryPicker);
    vi.spyOn(ApiClient.prototype, 'directoryPicker').mockImplementation(api.directoryPicker);
    const create = vi.spyOn(ApiClient.prototype, 'createConversation');
    saveToken('key'); render(<App/>);
    await screen.findByRole('heading', { name: '主要对话', level: 1 });
    const nav = screen.getByRole('complementary', { name: '主导航' });
    const createButton = within(nav).getByRole('button', { name: '新对话' });
    const projectCreateButton = within(nav).getByRole('button', { name: '在 研究项目 中新建对话' });
    const conversationButton = await within(nav).findByRole('button', { name: '主要对话' });
    const open = within(nav).getByRole('button', { name: '打开文件夹' });
    await waitFor(() => expect(open).toBeEnabled()); fireEvent.click(open);
    await waitFor(() => expect(within(nav).getByRole('button', { name: '正在等待选择文件夹…' })).toBeDisabled());
    expect(createButton).toBeDisabled(); expect(projectCreateButton).toBeDisabled();
    expect(conversationButton).toBeDisabled();
    expect(within(nav).getByRole('button', { name: '返回项目入口' })).toBeDisabled();
    expect(within(nav).getByRole('button', { name: '设置' })).toBeDisabled();
    fireEvent.keyDown(document, { key: 'k', ctrlKey: true }); expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(create).not.toHaveBeenCalled();
    const requestId = api.startDirectoryPicker.mock.calls[0][0].request_id; api.directoryPicker.mockResolvedValue(operation('cancelled', requestId));
    await waitFor(() => expect(within(nav).getByRole('button', { name: '打开文件夹' })).toBeEnabled());
    expect(createButton).toBeEnabled(); expect(projectCreateButton).toBeEnabled(); expect(conversationButton).toBeEnabled();
  });
  it('opens a chosen directory without typing a path and treats cancel as an ordinary outcome', async () => {
    const api = pickerApi(); const register = vi.fn();
    api.startDirectoryPicker.mockImplementationOnce(async ({ request_id }) => operation('cancelled', request_id));
    render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={register} onCreate={vi.fn()} directoryPicker={api}/>);
    const choose = await screen.findByRole('button', { name: '打开文件夹' });
    await waitFor(() => expect(choose).toBeEnabled());
    expect(screen.queryByLabelText('已有目录路径')).not.toBeInTheDocument();
    fireEvent.click(choose);
    await waitFor(() => expect(choose).toBeEnabled());
    expect(register).not.toHaveBeenCalled(); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    fireEvent.click(choose);
    await waitFor(() => expect(register).toHaveBeenCalledWith('D:\\research\\已存在目录'));
    expect(register).toHaveBeenCalledTimes(1);
    expect(api.startDirectoryPicker.mock.calls[0][0].request_id).not.toBe(api.startDirectoryPicker.mock.calls[1][0].request_id);
  });
  it('chooses a parent without creating anything until the name and create action are confirmed', async () => {
    const api = pickerApi(); const register = vi.fn(); const create = vi.fn();
    render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={register} onCreate={create} directoryPicker={api}/>);
    fireEvent.click(await screen.findByRole('button', { name: '新建项目' }));
    fireEvent.change(screen.getByLabelText('新目录名称'), { target: { value: '研究记录' } });
    fireEvent.click(screen.getByRole('button', { name: '选择父目录' }));
    await waitFor(() => expect(screen.getByLabelText('父目录路径')).toHaveValue('D:\\research\\已存在目录'));
    expect(register).not.toHaveBeenCalled(); expect(create).not.toHaveBeenCalled();
    expect(screen.getByLabelText('新目录名称')).toHaveValue('研究记录');
    fireEvent.click(screen.getByRole('button', { name: '创建并进入项目' }));
    expect(create).toHaveBeenCalledWith({ parent: 'D:\\research\\已存在目录', directory_name: '研究记录', name: '研究记录' });
  });
  it('keeps the same picker request after a lost reply and blocks another intent until it is resolved', async () => {
    const api = pickerApi(); const register = vi.fn();
    api.startDirectoryPicker.mockRejectedValueOnce(new ApiError('network_error', 'lost response'))
      .mockImplementationOnce(async ({ request_id }) => operation('selected', request_id, 'D:\\picked'));
    render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={register} onCreate={vi.fn()} directoryPicker={api}/>);
    const choose = await screen.findByRole('button', { name: '打开文件夹' });
    await waitFor(() => expect(choose).toBeEnabled()); fireEvent.click(choose);
    const retry = await screen.findByRole('button', { name: '重试目录选择' });
    expect(screen.getByRole('button', { name: '打开文件夹' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '新建项目' })).toBeDisabled();
    fireEvent.click(retry);
    await waitFor(() => expect(register).toHaveBeenCalledWith('D:\\picked'));
    expect(api.startDirectoryPicker.mock.calls[1][0]).toEqual(api.startDirectoryPicker.mock.calls[0][0]);
  });
  it('keeps manual paths available when the local service does not support a native picker', async () => {
    const api = pickerApi(); api.directoryPickerSupport.mockResolvedValue({ supported: false });
    const register = vi.fn();
    render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={register} directoryPicker={api}/>);
    fireEvent.change(await screen.findByLabelText('已有目录路径'), { target: { value: ' /home/research ' } });
    fireEvent.click(screen.getByRole('button', { name: '打开项目' }));
    expect(register).toHaveBeenCalledWith('/home/research'); expect(api.startDirectoryPicker).not.toHaveBeenCalled();
  });
  it('waits beyond the ordinary HTTP timeout by reading a pending operation rather than opening another dialog', async () => {
    vi.useFakeTimers(); const api = pickerApi(); const selected = vi.fn();
    api.directoryPicker.mockImplementation(async requestId => operation('pending', requestId));
    const { result } = renderHook(() => useDirectoryPicker(api, true, selected));
    await act(async () => undefined);
    act(() => result.current.choose('open'));
    await act(async () => undefined);
    await act(async () => { await vi.advanceTimersByTimeAsync(14000); });
    expect(result.current.pending).toBe(true); expect(api.startDirectoryPicker).toHaveBeenCalledTimes(1);
    expect(api.directoryPicker).toHaveBeenCalledTimes(28);
    const requestId = api.startDirectoryPicker.mock.calls[0][0].request_id;
    expect(api.directoryPicker.mock.calls.every(([id]) => id === requestId)).toBe(true);
    api.directoryPicker.mockResolvedValue(operation('selected', requestId, 'D:\\after-browsing'));
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(selected).toHaveBeenCalledWith('D:\\after-browsing', 'open'); expect(result.current.pending).toBe(false);
  });
  it('reports a native failure and allows a fresh choice without registering a directory', async () => {
    const api = pickerApi(); const selected = vi.fn();
    api.startDirectoryPicker.mockImplementationOnce(async ({ request_id }) => ({ ...operation('failed', request_id), message: '无法显示系统目录窗口' }));
    const { result } = renderHook(() => useDirectoryPicker(api, true, selected));
    await waitFor(() => expect(result.current.supported).toBe(true));
    act(() => result.current.choose('open'));
    await waitFor(() => expect(result.current.error).toBe('无法显示系统目录窗口'));
    expect(result.current.pending).toBe(false); expect(selected).not.toHaveBeenCalled();
    act(() => result.current.choose('parent'));
    await waitFor(() => expect(result.current.pending).toBe(true));
    expect(api.startDirectoryPicker).toHaveBeenCalledTimes(2);
  });
  it('retains a selected result through disconnect and consumes it only after reconnection', async () => {
    vi.useFakeTimers(); const api = pickerApi(); const selected = vi.fn();
    let resolveStart!: (value: DirectoryPickerResult) => void;
    api.startDirectoryPicker.mockImplementationOnce(() => new Promise<DirectoryPickerResult>(resolve => { resolveStart = resolve; }));
    const { result, rerender } = renderHook(({ connected }) => useDirectoryPicker(api, connected, selected), { initialProps: { connected: true } });
    await act(async () => undefined); act(() => result.current.choose('open'));
    const requestId = api.startDirectoryPicker.mock.calls[0][0].request_id;
    rerender({ connected: false });
    await act(async () => { resolveStart(operation('selected', requestId, 'D:\\chosen-before-disconnect')); });
    expect(selected).not.toHaveBeenCalled(); expect(result.current.pending).toBe(true);
    api.directoryPicker.mockResolvedValue(operation('selected', requestId, 'D:\\chosen-before-disconnect'));
    rerender({ connected: true });
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(selected).toHaveBeenCalledWith('D:\\chosen-before-disconnect', 'open');
    expect(api.startDirectoryPicker).toHaveBeenCalledTimes(1);
  });
  it('can recover an operation lost on service restart with the same harmless picker ID', async () => {
    const api = pickerApi(); const selected = vi.fn();
    api.directoryPicker.mockRejectedValueOnce(new ApiError('directory_picker_not_found', '操作未找到', 404));
    const { result } = renderHook(() => useDirectoryPicker(api, true, selected));
    await waitFor(() => expect(result.current.supported).toBe(true));
    act(() => result.current.choose('open'));
    await waitFor(() => expect(result.current.error).toBe('目录选择记录未读到，请重试本次选择。'));
    expect(result.current.pending).toBe(true); expect(selected).not.toHaveBeenCalled();
    api.startDirectoryPicker.mockImplementationOnce(async ({ request_id }) => operation('cancelled', request_id));
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.pending).toBe(false));
    expect(api.startDirectoryPicker.mock.calls[1][0]).toEqual(api.startDirectoryPicker.mock.calls[0][0]);
  });
  it('uses authenticated service routes and encodes the exact operation ID', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => new Response(JSON.stringify({ supported: true }), { headers: { 'Content-Type': 'application/json' } }));
    const api = new ApiClient('launch-key', transport);
    await api.directoryPickerSupport(); await api.startDirectoryPicker({ request_id: 'directory-test' }); await api.directoryPicker('exact/?');
    expect(transport.mock.calls.map(([path]) => path)).toEqual(['/api/v1/directory-picker', '/api/v1/directory-picker', '/api/v1/directory-picker/exact%2F%3F']);
    expect(transport.mock.calls[1][1]).toMatchObject({ method: 'POST', body: '{"request_id":"directory-test"}', headers: { Authorization: 'Bearer launch-key' } });
  });
});
