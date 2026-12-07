import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from './api';
import { LabExitButton, LabLifecycleScope, LabRetainedNotice } from './LabLifecycle';
import { useLabWork, type LabWork } from './labActivity';
import type { DesktopExitRequest } from './desktopExit';
import { DESKTOP_TRAY_READY } from './settings/preferences';
import type { ServiceSnapshot, ShutdownWrite } from './serviceTypes';

const requestId = 'a'.repeat(32);
const input: DesktopExitRequest = { version: 1, requestId, serviceId: 'boot-one', ownership: 'owned', serviceEnded: false };
function hook() {
  const value = window.__PRISMLAB_DESKTOP_EXIT__;
  expect(value, 'the mounted lifecycle owner must expose the narrow native exit hook').toBeDefined();
  return value!;
}
function service(): ServiceSnapshot { return { service_id: 'boot-one', version: '18446744073709551610', phase: 'running', projects: [], shutdown: null, last_shutdown: null }; }
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
function backend() {
  const state = { snapshot: service() }; const api = new ApiClient('key');
  const read = vi.spyOn(api, 'service').mockImplementation(async () => state.snapshot);
  function stopping(body: ShutdownWrite): ServiceSnapshot {
    state.snapshot = { ...state.snapshot, phase: 'stopping', shutdown: { service_id: body.service_id, command_id: body.command_id, requested_at_ms: 5, completed_at_ms: null, attempts: 1, acknowledge_unconfirmed: false, projects: [{ project_id: 'p', conversation_id: 'main', paused: true, closure: 'pending', error_code: null, result_reconciliation_required: false }] } };
    return state.snapshot;
  }
  const stop = vi.spyOn(api, 'shutdown').mockImplementation(async body => stopping(body));
  const finish = vi.spyOn(api, 'finishShutdown').mockImplementation(async (_id, body) => {
    state.snapshot = { ...state.snapshot, phase: 'exiting', shutdown: { ...state.snapshot.shutdown!, acknowledge_unconfirmed: body.acknowledge_unconfirmed } }; return state.snapshot;
  });
  const retry = vi.spyOn(api, 'retryShutdown').mockImplementation(async () => state.snapshot);
  function close(confirmed = true, code: string | null = null, reconciliation = false) {
    state.snapshot = { ...state.snapshot, phase: confirmed ? 'ready_to_exit' : 'needs_attention', shutdown: { ...state.snapshot.shutdown!, completed_at_ms: 6, projects: [{ project_id: 'p', conversation_id: 'main', paused: true, closure: confirmed ? 'confirmed' : 'unconfirmed', error_code: code, result_reconciliation_required: reconciliation }] } };
  }
  return { state, api, read, stop, finish, retry, stopping, close };
}
function View({ kind, label = '原入口的未决内容' }: { kind?: LabWork['kind']; label?: string }) {
  const [draft, setDraft] = useState('');
  useLabWork('未发送的研究目标', 'draft', !!draft);
  useLabWork(label, kind ?? 'draft', !!kind);
  return <><h1>原来的工作台</h1><LabRetainedNotice/><input aria-label="研究目标" value={draft} onChange={event => setDraft(event.target.value)}/><LabExitButton/></>;
}
function mount(api: ApiClient, kind?: LabWork['kind']) { return render(<LabLifecycleScope api={api}><View kind={kind}/></LabLifecycleScope>); }
async function open(request: DesktopExitRequest = input) { await act(async () => { hook().request(request); }); }
async function confirm() { await act(async () => { fireEvent.click(screen.getByRole('button', { name: '确认关闭' })); }); }
async function poll() { await act(async () => { await vi.advanceTimersByTimeAsync(1500); }); }
afterEach(() => {
  vi.useRealTimers();
  delete window.__PRISMLAB_DESKTOP_TRAY_AVAILABLE__;
  window.dispatchEvent(new Event(DESKTOP_TRAY_READY));
});

describe('Desktop X uses the shared Lab exit workflow', () => {
  it.each(['boot-one', 'boot-two'])('binds a pre-mount end to the first actual service snapshot (%s)', async serviceId => {
    const b = backend(); const later = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(later.promise);
    render(<LabLifecycleScope api={b.api} checkOnStart><View/></LabLifecycleScope>);
    act(() => { hook().serviceEnded({ version: 1, serviceId }); });
    expect(screen.queryByText(/本地服务已经结束/)).not.toBeInTheDocument();
    await act(async () => { later.resolve(service()); });
    expect(!!screen.queryByText(/本地服务已经结束/)).toBe(serviceId === 'boot-one');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(b.stop).not.toHaveBeenCalled();
  });
  it('ignores a passive end from another service and invalidates a late read for the ended service', async () => {
    const b = backend(); mount(b.api); await open(); fireEvent.keyDown(document, { key: 'Escape' });
    await act(async () => { hook().serviceEnded({ version: 1, serviceId: 'boot-two' }); });
    expect(screen.queryByText(/本地服务已经结束/)).not.toBeInTheDocument();
    const later = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(later.promise);
    act(() => { hook().request({ ...input, requestId: 'b'.repeat(32) }); });
    await act(async () => { hook().serviceEnded({ version: 1, serviceId: input.serviceId }); });
    await act(async () => { later.resolve({ ...service(), phase: 'ready_to_exit', shutdown: { service_id: input.serviceId, command_id: 'late-old-preview', requested_at_ms: 5, completed_at_ms: 6, attempts: 1, acknowledge_unconfirmed: false, projects: [] } }); });
    expect(b.finish).not.toHaveBeenCalled(); expect(b.stop).not.toHaveBeenCalled();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(screen.getByText(/本地服务已经结束/)).toBeVisible();
  });
  it('keeps an unknown finish pending after a passive end notification', async () => {
    const b = backend(); b.finish.mockRejectedValueOnce(new ApiError('network_error', '断开', 0)); mount(b.api); vi.useFakeTimers(); await open(); await confirm(); b.close(); await poll();
    await act(async () => { hook().serviceEnded({ version: 1, serviceId: input.serviceId }); });
    expect(hook().status(requestId).disposition).toBe('blocked'); expect(b.finish).toHaveBeenCalledOnce();
    expect(screen.getByText('连接中断，退出结果未知')).toBeVisible();
  });
  it('opens a fresh service-bound preview without automatically stopping anything', async () => {
    const b = backend(); mount(b.api);
    expect(hook().version).toBe(1); await open();
    expect(screen.getByRole('heading', { name: '关闭 PrismLab？' })).toBeVisible();
    expect(screen.getByText(/确认后将停止本地协作服务/)).toBeVisible();
    expect(b.read).toHaveBeenCalledOnce(); expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled();
    expect(hook().status(requestId)).toMatchObject({ version: 1, requestId, disposition: 'presented' });
  });
  it.each([false, true])('focuses a plain cancel action so one Escape from the actual control cancels (ended=%s)', async serviceEnded => {
    const b = backend(); mount(b.api); const field = screen.getByRole('textbox', { name: '研究目标' });
    fireEvent.change(field, { target: { value: '保留键盘取消前的草稿' } }); field.focus();
    await open({ ...input, serviceEnded });
    const cancel = screen.getByRole('button', { name: '取消' });
    expect(cancel).toHaveFocus(); expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(field).toHaveValue('保留键盘取消前的草稿'); expect(field).toHaveFocus();
    expect(hook().status(requestId).disposition).toBe('cancelled'); expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled();
  });
  it('gives a native request the plain cancel focus even when the browser choice dialog was already mounted', async () => {
    const b = backend(); mount(b.api); await act(async () => { fireEvent.click(screen.getByRole('button', { name: '退出 Lab' })); });
    expect(screen.getByRole('dialog')).toBeVisible(); await open();
    expect(screen.getByRole('button', { name: '取消' })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(hook().status(requestId).disposition).toBe('cancelled'); expect(b.stop).not.toHaveBeenCalled();
  });
  it('has one owner when a nested task workbench supplies another lifecycle scope', async () => {
    const b = backend(); render(<LabLifecycleScope api={b.api}><LabLifecycleScope api={b.api}><View/></LabLifecycleScope></LabLifecycleScope>);
    await open(); expect(screen.getAllByRole('dialog')).toHaveLength(1); expect(b.read).toHaveBeenCalledOnce();
  });
  it.each(['Escape', 'header', 'return'])('cancels via %s with exact draft/focus retention and no mutation', async way => {
    const b = backend(); mount(b.api); const field = screen.getByRole('textbox', { name: '研究目标' });
    fireEvent.change(field, { target: { value: '不要丢失的草稿' } }); field.focus(); await open();
    expect(hook().status(requestId).disposition).toBe('presented');
    if (way === 'Escape') fireEvent.keyDown(document, { key: 'Escape' });
    else if (way === 'header') fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '关闭对话框' }));
    else fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(field).toHaveValue('不要丢失的草稿'); expect(field).toHaveFocus();
    expect(hook().status(requestId).disposition).toBe('cancelled');
    await open({ ...input, serviceEnded: true }); expect(hook().status(requestId).disposition).toBe('cancelled');
    expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled();
  });
  it.each(['stopping', 'ready_to_exit', 'exiting'] as const)('ignores a cancelled pre-confirmation preview that later reports %s', async phase => {
    const b = backend(); const later = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(later.promise); mount(b.api);
    const field = screen.getByRole('textbox', { name: '研究目标' }); fireEvent.change(field, { target: { value: '取消后继续编辑' } }); field.focus();
    act(() => { hook().request(input); }); fireEvent.keyDown(document, { key: 'Escape' });
    const record = b.stopping({ service_id: input.serviceId, command_id: 'another-authorized-stop', expected_version: '1', project_ids: [] }).shutdown;
    await act(async () => { later.resolve({ ...service(), phase, shutdown: record }); });
    expect(hook().status(requestId).disposition).toBe('cancelled');
    expect(screen.getByRole('heading', { name: '原来的工作台' })).toBeVisible(); expect(field).toHaveValue('取消后继续编辑'); expect(field).toHaveFocus();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled();
  });
  it('does not let an authentication-client refresh restart a cancelled preview', async () => {
    const b = backend(); const later = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(later.promise); const view = mount(b.api);
    act(() => { hook().request(input); });
    const replacement = new ApiClient('replacement-key'); const refreshedRead = vi.spyOn(replacement, 'service').mockResolvedValue({ ...service(), phase: 'exiting' });
    view.rerender(<LabLifecycleScope api={replacement}><View/></LabLifecycleScope>);
    fireEvent.keyDown(document, { key: 'Escape' });
    await act(async () => { later.resolve({ ...service(), phase: 'stopping' }); });
    expect(refreshedRead).not.toHaveBeenCalled(); expect(hook().status(requestId).disposition).toBe('cancelled');
    expect(screen.getByRole('heading', { name: '原来的工作台' })).toBeVisible();
  });
  it('queues a new X preview behind an obsolete read without reviving the cancelled one', async () => {
    const b = backend(); const later = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(later.promise); mount(b.api);
    act(() => { hook().request(input); }); fireEvent.keyDown(document, { key: 'Escape' });
    const second = { ...input, requestId: 'b'.repeat(32) }; act(() => { hook().request(second); });
    await act(async () => { later.resolve({ ...service(), service_id: 'obsolete-other-boot' }); });
    await waitFor(() => expect(b.read).toHaveBeenCalledTimes(2));
    expect(screen.getByRole('heading', { name: '关闭 PrismLab？' })).toBeVisible();
    expect(screen.getByRole('button', { name: '确认关闭' })).toBeEnabled();
    expect(hook().status(requestId).disposition).toBe('cancelled'); expect(hook().status(second.requestId).disposition).toBe('presented'); expect(b.stop).not.toHaveBeenCalled();
  });
  it('coalesces repeated X through a delayed preview, keeping one read and the same focus', async () => {
    const b = backend(); const later = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(later.promise); mount(b.api);
    act(() => { hook().request(input); }); expect(screen.getByRole('heading', { name: '关闭 PrismLab？' })).toBeVisible();
    const cancel = screen.getByRole('button', { name: '取消' });
    expect(cancel).toHaveFocus(); await open(); expect(b.read).toHaveBeenCalledOnce();
    await act(async () => { later.resolve(service()); });
    await open(); expect(cancel).toHaveFocus(); expect(b.read).toHaveBeenCalledOnce(); expect(b.stop).not.toHaveBeenCalled();
    const chosen = screen.getByRole('button', { name: '确认关闭' }); chosen.focus();
    await open(); expect(chosen).toHaveFocus(); expect(b.read).toHaveBeenCalledOnce();
  });
  it.each(['draft', 'dialog'] as const)('does not block desktop close or require a discard checkbox for %s while keeping original contents', async kind => {
    const b = backend(); mount(b.api, kind); const field = screen.getByRole('textbox', { name: '研究目标' });
    fireEvent.change(field, { target: { value: '仍然保留' } }); await open();
    const button = screen.getByRole('button', { name: '确认关闭' });
    expect(button).toBeEnabled();
    expect(screen.queryByRole('checkbox', { name: /丢弃未保存内容/ })).not.toBeInTheDocument();
    expect(hook().status(requestId).disposition).toBe('presented');
    expect(field).toHaveValue('仍然保留');
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(field).toHaveValue('仍然保留');
    expect(b.stop).not.toHaveBeenCalled();
  });
  it.each(['pending', 'uncertain'] as const)('never bypasses an original %s command with attached window-only', async kind => {
    const b = backend(); mount(b.api, kind); const field = screen.getByRole('textbox', { name: '研究目标' }); fireEvent.change(field, { target: { value: '原请求关联内容' } });
    await open({ ...input, ownership: 'attached' });
    expect(screen.queryByRole('checkbox', { name: /丢弃未保存内容/ })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '确认关闭' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '仅关闭窗口' })).toBeDisabled();
    expect(hook().status(requestId).disposition).toBe('blocked'); expect(b.stop).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '取消' })); expect(field).toHaveValue('原请求关联内容');
  });
  it('provides a separate explicit attached window-only action with zero business writes', async () => {
    const b = backend(); mount(b.api); await open({ ...input, ownership: 'attached' });
    expect(screen.getByText(/停止后会同时断开其他关联窗口/)).toBeVisible();
    expect(hook().status(requestId).disposition).toBe('presented');
    fireEvent.click(screen.getByRole('button', { name: '仅关闭窗口' }));
    expect(hook().status(requestId)).toMatchObject({ disposition: 'release', release: { kind: 'window_only' } });
    expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled(); expect(b.retry).not.toHaveBeenCalled();
  });
  it('does not offer live-owned detach and sends exact version/deduplicated Project scope only on confirmation', async () => {
    const b = backend(); b.state.snapshot.projects = ['main', 'beta'].map(conversation_id => ({ project_id: 'p', conversation_id, name: '研究', workspace: 'D:/synthetic', control: 'active', active_turns: 1, pending_inputs: 2, pending_tasks: 3, pending_questions: 0, pending_approvals: 0, recovery_required: false })); mount(b.api); await open();
    expect(screen.queryByRole('button', { name: '仅关闭窗口' })).not.toBeInTheDocument();
    await confirm(); expect(b.stop).toHaveBeenCalledOnce();
    expect(b.stop.mock.calls[0][0]).toMatchObject({ service_id: input.serviceId, expected_version: '18446744073709551610', project_ids: ['p'] });
    await open(); expect(b.stop).toHaveBeenCalledOnce(); expect(b.finish).not.toHaveBeenCalled(); expect(hook().status(requestId).disposition).toBe('presented');
  });
  it('finishes confirmed shutdown once and releases only the exact matching service/command', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await open(); await confirm(); b.close(true, null, true); await poll();
    expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    expect(b.finish).toHaveBeenCalledOnce(); const command = b.stop.mock.calls[0][0].command_id;
    expect(b.finish).toHaveBeenCalledWith(command, { service_id: input.serviceId, acknowledge_unconfirmed: false });
    expect(hook().status(requestId)).toMatchObject({ disposition: 'release', release: { kind: 'service_finished', serviceId: input.serviceId, commandId: command } });
    await open({ ...input, serviceEnded: true }); expect(b.finish).toHaveBeenCalledOnce(); expect(b.stop).toHaveBeenCalledOnce();
  });
  it('keeps needs_attention past native timeout and only acknowledges it on the existing explicit choice', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await open(); await confirm(); b.close(false, 'native_close_unconfirmed'); await poll();
    await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
    expect(hook().status(requestId).disposition).toBe('presented'); expect(b.finish).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '强制退出' })); });
    expect(b.finish).toHaveBeenCalledWith(b.stop.mock.calls[0][0].command_id, { service_id: input.serviceId, acknowledge_unconfirmed: true });
    expect(hook().status(requestId).disposition).toBe('release');
  });
  it('keeps desktop release blocked and surfaces persistence-failure warning before exit completes', async () => {
    const b = backend(); const finishLater = deferred<ServiceSnapshot>(); b.finish.mockReturnValueOnce(finishLater.promise);
    mount(b.api); vi.useFakeTimers(); await open(); await confirm(); b.close(true, 'lifecycle_record_failed'); await poll();
    expect(b.finish).toHaveBeenCalledOnce(); expect(hook().status(requestId).disposition).toBe('blocked');
    expect(screen.getByRole('alert')).toHaveTextContent('退出记录保存尚未确认');
    await act(async () => { finishLater.resolve({ ...b.state.snapshot, phase: 'exiting' }); });
    expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    expect(hook().status(requestId).disposition).toBe('blocked');
    await open({ ...input, serviceEnded: true }); expect(screen.getByRole('button', { name: '关闭窗口' })).toBeDisabled();
  });
  it.each(['shutdown', 'finish'] as const)('cancel during a delayed %s revokes physical closure before its late response', async stage => {
    const b = backend(); const later = deferred<ServiceSnapshot>(); mount(b.api); vi.useFakeTimers(); await open();
    if (stage === 'shutdown') b.stop.mockImplementationOnce(body => { b.stopping(body); return later.promise; });
    else b.finish.mockReturnValueOnce(later.promise);
    await confirm();
    if (stage === 'finish') { b.close(); await poll(); }
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(hook().status(requestId).disposition).toBe('cancelled');
    b.state.snapshot = { ...b.state.snapshot, phase: 'exiting' };
    await act(async () => { later.resolve(b.state.snapshot); });
    await open({ ...input, serviceEnded: true });
    expect(hook().status(requestId).disposition).toBe('cancelled'); expect(b.stop).toHaveBeenCalledOnce();
    expect(screen.getByRole('heading', { name: '原来的工作台' })).toBeVisible();
  });
  it('cancels a previously reported release if the user returns before native actual end', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await open(); await confirm(); b.close(); await poll();
    expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible(); expect(hook().status(requestId).disposition).toBe('release');
    fireEvent.click(screen.getByRole('button', { name: '查看保留的页面' }));
    await open({ ...input, serviceEnded: true }); expect(hook().status(requestId).disposition).toBe('cancelled');
  });
  it('retains an uncertain shutdown and retries the exact request without a second scope or ID', async () => {
    const b = backend(); b.stop.mockRejectedValueOnce(new ApiError('network_error', '断开', 0)); mount(b.api); await open(); await confirm();
    const original = b.stop.mock.calls[0][0]; expect(hook().status(requestId).disposition).toBe('blocked');
    const reads = b.read.mock.calls.length; await open(); expect(b.read).toHaveBeenCalledTimes(reads);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试停止' })); });
    expect(b.stop.mock.calls[1][0]).toEqual(original); expect(b.stop).toHaveBeenCalledTimes(2);
  });
  it('reconciles native fallback cancellation with a late preview without reopening the page', async () => {
    const b = backend(); const later = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(later.promise); mount(b.api);
    act(() => { hook().request(input); }); act(() => { hook().cancel(requestId); });
    expect(hook().status(requestId).disposition).toBe('cancelled');
    await act(async () => { later.resolve({ ...service(), phase: 'exiting' }); });
    expect(screen.getByRole('heading', { name: '原来的工作台' })).toBeVisible(); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled();
  });
  it('lets a fresh native attempt replace an orphan while retaining the original uncertain command and block', async () => {
    const b = backend(); b.stop.mockRejectedValueOnce(new ApiError('network_error', '断开')); mount(b.api); await open(); await confirm();
    const original = b.stop.mock.calls[0][0]; expect(hook().status(requestId).disposition).toBe('blocked');
    const next = { ...input, requestId: 'b'.repeat(32) }; await open(next);
    expect(hook().status(requestId).disposition).toBe('cancelled'); expect(hook().status(next.requestId).disposition).toBe('blocked');
    act(() => { hook().cancel(requestId); }); expect(hook().status(next.requestId).disposition).toBe('blocked');
    expect(b.stop).toHaveBeenCalledOnce();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试停止' })); });
    expect(b.stop.mock.calls[1][0]).toEqual(original); expect(b.stop).toHaveBeenCalledTimes(2);
  });
  it('never converts native-ended into a receipt for an uncertain finish', async () => {
    const b = backend(); b.finish.mockRejectedValueOnce(new ApiError('network_error', '断开', 0)); mount(b.api); vi.useFakeTimers(); await open(); await confirm(); b.close(); await poll();
    expect(hook().status(requestId).disposition).toBe('blocked');
    const reads = b.read.mock.calls.length; await open({ ...input, serviceEnded: true });
    expect(hook().status(requestId).disposition).toBe('blocked'); expect(b.finish).toHaveBeenCalledOnce(); expect(b.read).toHaveBeenCalledTimes(reads);
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeDisabled();
  });
  it('rejects the wrong backend identity instead of turning X into a new boot confirmation', async () => {
    const b = backend(); b.state.snapshot.service_id = 'boot-two'; mount(b.api); await open();
    expect(screen.getByRole('alert')).toHaveTextContent('本地服务已重新启动，旧退出请求不会停止新服务。');
    expect(screen.getByRole('button', { name: '确认关闭' })).toBeDisabled(); expect(hook().status(requestId).disposition).toBe('blocked');
    fireEvent.click(screen.getByRole('button', { name: '重新检查服务' })); await waitFor(() => expect(b.read).toHaveBeenCalledTimes(2));
    expect(b.stop).not.toHaveBeenCalled();
  });
  it('requires fresh preview and explicit confirmation after scope conflict without changing native boot', async () => {
    const b = backend(); b.stop.mockRejectedValueOnce(new ApiError('service_scope_changed', '变化', 409)); mount(b.api); await open(); await confirm();
    expect(screen.getByRole('button', { name: '确认关闭' })).toBeDisabled(); const first = b.stop.mock.calls[0][0];
    await open(); expect(b.stop).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    await open({ ...input, requestId: 'b'.repeat(32) }); await confirm();
    expect(b.stop.mock.calls[1][0].command_id).not.toBe(first.command_id); expect(b.stop.mock.calls[1][0].service_id).toBe(input.serviceId);
  });
  it.each([401, 403])('does not stop or release on preview authentication failure %i', async status => {
    const b = backend(); b.read.mockRejectedValueOnce(new ApiError('authentication_required', '需要连接', status)); mount(b.api); await open();
    expect(screen.getByRole('button', { name: '确认关闭' })).toBeDisabled();
    expect(hook().status(requestId).disposition).not.toBe('release'); expect(b.stop).not.toHaveBeenCalled();
  });
  it('requires an explicit local close after native-ended, without any HTTP call or invented receipt', async () => {
    const b = backend(); mount(b.api); await open({ ...input, serviceEnded: true });
    expect(b.read).not.toHaveBeenCalled(); expect(hook().status(requestId).disposition).toBe('presented');
    fireEvent.click(screen.getByRole('button', { name: '关闭窗口' }));
    expect(hook().status(requestId)).toMatchObject({ disposition: 'release', release: { kind: 'window_only' } }); expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled();
  });
  it('allows immediate local close after native-ended even with a local draft without clearing data', async () => {
    const b = backend(); mount(b.api); const field = screen.getByRole('textbox', { name: '研究目标' }); fireEvent.change(field, { target: { value: '后台停止后的本地草稿' } });
    await open({ ...input, serviceEnded: true });
    expect(screen.queryByRole('checkbox', { name: /丢弃未保存内容/ })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: '关闭窗口' }));
    expect(field).toHaveValue('后台停止后的本地草稿');
    expect(hook().status(requestId).disposition).toBe('release');
    expect(b.read).not.toHaveBeenCalled(); expect(b.stop).not.toHaveBeenCalled();
  });
  it.each(['pending', 'uncertain'] as const)('directs an ended-service %s submission back to its owner while keeping close blocked', async kind => {
    const b = backend(); mount(b.api, kind); await open({ ...input, serviceEnded: true });
    expect(screen.getByText('请先返回原入口核对提交结果，再关闭窗口。')).toBeVisible();
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeDisabled();
    expect(hook().status(requestId).disposition).toBe('blocked'); expect(b.read).not.toHaveBeenCalled(); expect(b.stop).not.toHaveBeenCalled();
  });
  it('does not treat a normal Web-button shutdown as a native X permission', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); const field = screen.getByRole('textbox', { name: '研究目标' }); fireEvent.change(field, { target: { value: '仍留在本页' } });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '退出 Lab' })); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '确认退出' })); });
    b.close(); await poll(); expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    expect(hook().status(requestId).disposition).toBe('unavailable'); expect(field).toHaveValue('仍留在本页');
    expect(screen.queryByRole('checkbox', { name: /丢弃未保存内容/ })).not.toBeInTheDocument();
  });
});

describe('Antumi-style Desktop close shell behavior (isDesktopShell)', () => {
  function enableDesktopShell() {
    window.__PRISMLAB_DESKTOP_TRAY_AVAILABLE__ = true;
    window.dispatchEvent(new Event(DESKTOP_TRAY_READY));
  }

  it('does not attach beforeunload in Desktop mode even with unsaved drafts or pending work', () => {
    enableDesktopShell();
    const b = backend();
    mount(b.api, 'pending');
    const field = screen.getByRole('textbox', { name: '研究目标' });
    fireEvent.change(field, { target: { value: '桌面未发送草稿' } });

    const event = new Event('beforeunload', { cancelable: true });
    window.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(false);
    expect(screen.queryByRole('button', { name: '退出 Lab' })).not.toBeInTheDocument();
  });

  it('hosts __PRISMLAB_DESKTOP_CLOSE__ inside LabLifecycleScope without blocking on drafts or flashing away/retained notices on quit', async () => {
    enableDesktopShell();
    const b = backend();
    render(<LabLifecycleScope api={b.api} checkOnStart><View kind="draft"/></LabLifecycleScope>);
    await waitFor(() => expect(b.read).toHaveBeenCalledOnce());
    const field = screen.getByRole('textbox', { name: '研究目标' });
    fireEvent.change(field, { target: { value: '不阻断关闭的草稿' } });

    const closeBridge = window.__PRISMLAB_DESKTOP_CLOSE__;
    expect(closeBridge).toBeDefined();

    await act(async () => {
      expect(
        closeBridge!.request({
          requestId: 'close-req-1',
          ownership: 'owned',
          activeAgents: 2,
          trayAvailable: true,
        }),
      ).toEqual({ accepted: true });
    });

    expect(closeBridge!.status('close-req-1')).toEqual({ state: 'pending' });
    expect(screen.getByRole('dialog', { name: '关闭 PrismLab' })).toBeVisible();
    expect(screen.getByText('当前有 2 个协作助手正在后台推进，最小化到托盘可继续运行。')).toBeVisible();
    expect(screen.getByRole('button', { name: '直接退出' })).toBeEnabled();

    fireEvent.click(screen.getByRole('checkbox', { name: '记住我的选择' }));
    fireEvent.click(screen.getByRole('button', { name: '直接退出' }));

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(closeBridge!.status('close-req-1')).toEqual({
      state: 'decided',
      action: 'quit',
      remember: true,
    });

    // Backend ending in the background must not flash lab-away-screen or LabRetainedNotice.
    await act(async () => {
      hook().serviceEnded({ version: 1, serviceId: input.serviceId });
    });
    expect(screen.queryByRole('heading', { name: '本地服务已停止' })).not.toBeInTheDocument();
    expect(screen.queryByText(/本地服务已经结束/)).not.toBeInTheDocument();
  });

  it('never flashes exited away screen or bounces into retained notice during clean legacy desktop shutdown', async () => {
    enableDesktopShell();
    const b = backend();
    mount(b.api);
    vi.useFakeTimers();

    await open();
    await confirm();
    b.close(true);
    await poll();

    expect(screen.queryByRole('heading', { name: '本地服务已停止' })).not.toBeInTheDocument();
    expect(screen.queryByText(/本地服务已经结束/)).not.toBeInTheDocument();
    const command = b.stop.mock.calls[0][0].command_id;
    expect(hook().status(requestId)).toMatchObject({
      disposition: 'release',
      release: { kind: 'service_finished', serviceId: input.serviceId, commandId: command },
    });

    await act(async () => {
      hook().serviceEnded({ version: 1, serviceId: input.serviceId });
    });
    expect(screen.queryByRole('heading', { name: '本地服务已停止' })).not.toBeInTheDocument();
    expect(screen.queryByText(/本地服务已经结束/)).not.toBeInTheDocument();
  });
});
