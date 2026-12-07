import { useEffect, useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, saveToken } from './api';
import App from './App';
import TaskWorkbench from './TaskWorkbench';
import ProjectEntry from './chat/ProjectEntry';
import { LabExitButton, LabLifecycleScope } from './LabLifecycle';
import { useLabActivity, useLabWork } from './labActivity';
import { Modal } from './ui';
import type { ServiceSnapshot, ShutdownWrite } from './serviceTypes';
import { chatBackend } from './test/chatFixtures';
import { json, workspace } from './test/fixtures';

const projects: ServiceSnapshot['projects'] = [
  { project_id: 'project-one', name: '当前研究', workspace: 'D:\\research\\one', control: 'active', active_turns: 1, pending_inputs: 2, pending_tasks: 3, pending_questions: 1, pending_approvals: 2, recovery_required: false },
  { project_id: 'project-two', name: '另一项研究', workspace: 'D:\\research\\two', control: 'paused', active_turns: 0, pending_inputs: 1, pending_tasks: 2, pending_questions: 0, pending_approvals: 0, recovery_required: true },
];
function service(): ServiceSnapshot { return { service_id: 'boot-one', version: '18446744073709551610', phase: 'running', projects, shutdown: null, last_shutdown: null }; }
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
function backend() {
  const state = { snapshot: service() };
  const api = new ApiClient('key');
  const read = vi.spyOn(api, 'service').mockImplementation(async () => state.snapshot);
  const stop = vi.spyOn(api, 'shutdown').mockImplementation(async body => {
    state.snapshot = { ...state.snapshot, phase: 'stopping', shutdown: { service_id: body.service_id, command_id: body.command_id, requested_at_ms: 5, completed_at_ms: null, attempts: 1, acknowledge_unconfirmed: false, projects: body.project_ids.map(project_id => ({ project_id, paused: true, closure: 'pending', error_code: null, result_reconciliation_required: false })) } };
    return state.snapshot;
  });
  const finish = vi.spyOn(api, 'finishShutdown').mockImplementation(async (_id, body) => {
    state.snapshot = { ...state.snapshot, phase: 'exiting', shutdown: { ...state.snapshot.shutdown!, acknowledge_unconfirmed: body.acknowledge_unconfirmed } };
    return state.snapshot;
  });
  const retry = vi.spyOn(api, 'retryShutdown').mockImplementation(async () => {
    state.snapshot = { ...state.snapshot, phase: 'stopping', shutdown: { ...state.snapshot.shutdown!, attempts: state.snapshot.shutdown!.attempts + 1, projects: state.snapshot.shutdown!.projects.map(project => project.closure === 'unconfirmed' ? { ...project, closure: 'pending', error_code: null } : project) } };
    return state.snapshot;
  });
  function close(confirmed = true) {
    state.snapshot = { ...state.snapshot, phase: confirmed ? 'ready_to_exit' : 'needs_attention', shutdown: { ...state.snapshot.shutdown!, completed_at_ms: 6, projects: state.snapshot.shutdown!.projects.map((project, index) => ({ ...project, closure: confirmed || index > 0 ? 'confirmed' : 'unconfirmed', error_code: confirmed || index > 0 ? null : 'native_close_unconfirmed' })) } };
  }
  return { state, api, read, stop, finish, retry, close };
}
function View({ poll = () => undefined, pending = false }: { poll?: () => void; pending?: boolean }) {
  const active = useLabActivity(); const [draft, setDraft] = useState(''); const [form, setForm] = useState(false);
  useLabWork('未发送的研究目标', 'draft', !!draft); useLabWork('正在发送目标', 'pending', pending);
  useEffect(() => { if (!active) return; poll(); const timer = setInterval(poll, 3000); return () => clearInterval(timer); }, [active, poll]);
  return <div><h1>原来的工作台</h1><LabExitButton/><label>研究目标<input value={draft} onChange={event => setDraft(event.target.value)}/></label><button onClick={() => setForm(true)}>打开原表单</button>{form && <Modal title="原来的表单" onClose={() => setForm(false)}><label>范围<textarea defaultValue="不改共享数据"/></label></Modal>}</div>;
}
function mount(api: ApiClient, children = <View/>) { return render(<LabLifecycleScope api={api}>{children}</LabLifecycleScope>); }
async function preview() {
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '退出 Lab' })); });
  expect(screen.getByRole('dialog', { name: '退出 PrismLab？' })).toBeVisible();
}
async function start() {
  await preview();
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '确认退出' })); });
  expect(screen.getByRole('heading', { name: '正在安全退出…' })).toBeVisible();
}
async function poll() { await act(async () => { await vi.advanceTimersByTimeAsync(1500); }); }
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); window.localStorage.clear(); });

describe('Lab exit contract', () => {
  it('lists independent team scopes while confirming each real Project only once', async () => {
    const b = backend(); b.state.snapshot.projects = [
      { ...projects[0], conversation_id: 'default', conversation_name: '方法探索' },
      { ...projects[0], conversation_id: 'beta', conversation_name: '论文修订', active_turns: 2 },
    ]; mount(b.api); await preview();
    expect(screen.getByText(/3 个进行中轮次和10 项待处理任务/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '确认退出' }));
    await waitFor(() => expect(b.stop).toHaveBeenCalledOnce());
    expect(b.stop.mock.calls[0][0].project_ids).toEqual(['project-one']);
    expect(b.stop.mock.calls[0][0].expected_version).toBe('18446744073709551610');
  });
  it('leaves entirely on the client, suspends polling, retains drafts and token, and resumes the original view', async () => {
    vi.useFakeTimers(); const b = backend(); const pollView = vi.fn(); saveToken('kept-key'); mount(b.api, <View poll={pollView}/>);
    fireEvent.change(screen.getByLabelText('研究目标'), { target: { value: '尚未提交的研究' } });
    const trigger = screen.getByRole('button', { name: '退出 Lab' });
    await act(async () => { fireEvent.click(trigger); });
    const readsAfterPrompt = b.read.mock.calls.length;
    fireEvent.click(screen.getByRole('button', { name: '仅离开页面' }));
    expect(screen.getByRole('heading', { name: '已离开当前页面' })).toBeVisible(); expect(screen.queryByRole('heading', { name: '原来的工作台' })).not.toBeInTheDocument();
    const before = pollView.mock.calls.length; await act(async () => { await vi.advanceTimersByTimeAsync(9000); });
    expect(pollView).toHaveBeenCalledTimes(before); expect(b.read).toHaveBeenCalledTimes(readsAfterPrompt); expect(b.stop).not.toHaveBeenCalled(); expect(b.finish).not.toHaveBeenCalled();
    expect(window.sessionStorage.getItem('prismlab.connection-token')).toBe('kept-key');
    fireEvent.click(screen.getByRole('button', { name: '返回工作台' }));
    expect(screen.getByLabelText('研究目标')).toHaveValue('尚未提交的研究'); expect(trigger).toHaveFocus(); expect(pollView.mock.calls.length).toBeGreaterThan(before);
  });
  it('warns on unsaved browser closure without sending any shutdown', () => {
    const b = backend(); mount(b.api); fireEvent.change(screen.getByLabelText('研究目标'), { target: { value: '未保存' } });
    const event = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true); expect(b.stop).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('研究目标'), { target: { value: '' } }); const clean = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(clean); expect(clean.defaultPrevented).toBe(false);
  });
  it('shows every affected project and sends the exact boot/version/project scope after confirmation', async () => {
    const b = backend(); mount(b.api); await preview();
    expect(screen.getByText(/1 个进行中轮次和8 项待处理任务/)).toBeVisible(); expect(b.stop).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '确认退出' })); });
    expect(screen.getByRole('heading', { name: '正在安全退出…' })).toBeVisible();
    expect(b.stop).toHaveBeenCalledExactlyOnceWith({ command_id: expect.any(String), service_id: 'boot-one', expected_version: '18446744073709551610', project_ids: ['project-one', 'project-two'] });
    expect(b.finish).not.toHaveBeenCalled(); expect(screen.queryByRole('heading', { name: '本地服务已停止' })).not.toBeInTheDocument();
  });
  it('treats preview cancellation as no mutation and restores focus', async () => {
    const b = backend(); mount(b.api); const trigger = screen.getByRole('button', { name: '退出 Lab' }); await preview();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(trigger).toHaveFocus(); expect(b.stop).not.toHaveBeenCalled();
  });
  it('keeps dialog focus while the asynchronous scope arrives and restores trigger focus on Escape', async () => {
    const b = backend(); const loading = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(loading.promise); mount(b.api);
    const trigger = screen.getByRole('button', { name: '退出 Lab' }); trigger.focus(); fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: '退出 PrismLab？' }); expect(dialog.contains(document.activeElement)).toBe(true);
    await act(async () => { loading.resolve(b.state.snapshot); });
    expect(dialog.contains(document.activeElement)).toBe(true); expect(screen.getByText(/1 个进行中轮次和8 项待处理任务/)).toBeVisible();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(trigger).toHaveFocus();
  });
  it('repairs focus after a failed preview retry removes its button without stealing a still-present control', async () => {
    const b = backend(); b.read.mockRejectedValueOnce(new ApiError('busy', '稍后重试', 503)); mount(b.api);
    fireEvent.click(screen.getByRole('button', { name: '退出 Lab' })); await screen.findByText('稍后重试');
    const retry = screen.getByRole('button', { name: '重新检查服务' }); retry.focus(); const loading = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(loading.promise); fireEvent.click(retry);
    expect(screen.getByText(/确认后将停止本地协作服务/)).toHaveFocus();
    const back = screen.getByRole('button', { name: '取消' }); back.focus(); await act(async () => { loading.resolve(b.state.snapshot); }); expect(back).toHaveFocus();
  });
  it('keeps user focus inside the dialog during normal close-result polling', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await preview();
    const confirm = screen.getByRole('button', { name: '确认退出' }); confirm.focus(); await act(async () => { fireEvent.click(confirm); });
    expect(screen.getByRole('status')).toHaveFocus();
    const closeButton = screen.getByRole('button', { name: '关闭对话框' }); closeButton.focus(); b.close(false);
    await poll(); expect(screen.getByRole('heading', { name: '关闭仍未确认' })).toBeVisible(); expect(closeButton).toHaveFocus();
  });
  it('requires a fresh preview and new explicit confirmation after a scope conflict', async () => {
    const b = backend(); b.stop.mockRejectedValueOnce(new ApiError('service_scope_changed', 'changed', 409)); mount(b.api); await preview();
    fireEvent.click(screen.getByRole('button', { name: '确认退出' }));
    expect(await screen.findByText(/项目状态有更新/)).toBeVisible(); expect(screen.getByRole('button', { name: '确认退出' })).toBeDisabled();
    const first = b.stop.mock.calls[0][0]; b.state.snapshot = { ...b.state.snapshot, version: '18446744073709551611', projects: [projects[0]] };
    fireEvent.click(screen.getByRole('button', { name: '取消' })); await preview();
    await waitFor(() => expect(screen.getByRole('button', { name: '确认退出' })).toBeEnabled());
    expect(b.stop).toHaveBeenCalledTimes(1); expect(screen.getByText(/1 个进行中轮次和5 项待处理任务/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '确认退出' })); await waitFor(() => expect(b.stop).toHaveBeenCalledTimes(2));
    expect(b.stop.mock.calls[1][0]).toMatchObject({ expected_version: '18446744073709551611', project_ids: ['project-one'] }); expect(b.stop.mock.calls[1][0].command_id).not.toBe(first.command_id);
  });
  it('retries an uncertain shutdown with the original command and freezes ordinary view polling', async () => {
    const b = backend(); b.stop.mockRejectedValueOnce(new TypeError('lost reply')); const pollView = vi.fn(); mount(b.api, <View poll={pollView}/>); await preview();
    fireEvent.click(screen.getByRole('button', { name: '确认退出' })); await screen.findByText('连接中断，退出结果未知'); const first = b.stop.mock.calls[0][0];
    expect(screen.queryByRole('heading', { name: '本地服务已停止' })).not.toBeInTheDocument();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试停止' })); });
    expect(screen.getByRole('heading', { name: '正在安全退出…' })).toBeVisible(); expect(b.stop).toHaveBeenCalledTimes(2); expect(b.stop.mock.calls[1][0]).toEqual(first);
  });
  it('uses observed close receipts to finish automatically, then stops all polling before expected disconnect', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.close();
    await poll(); expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    expect(b.finish).toHaveBeenCalledExactlyOnceWith(b.stop.mock.calls[0][0].command_id, { service_id: 'boot-one', acknowledge_unconfirmed: false });
    const reads = b.read.mock.calls.length; await act(async () => { await vi.advanceTimersByTimeAsync(6000); }); expect(b.read).toHaveBeenCalledTimes(reads);
    fireEvent.click(screen.getByRole('button', { name: '查看保留的页面' })); expect(screen.getByRole('heading', { name: '原来的工作台' })).toBeVisible(); expect(screen.getByText(/当前页面仅保留内容/)).toBeVisible();
  });
  it('requires explicit acknowledgement for unconfirmed closures and never labels them stopped', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.close(false); await poll();
    expect(screen.getByRole('heading', { name: '关闭仍未确认' })).toBeVisible(); expect(b.finish).not.toHaveBeenCalled(); expect(screen.getByText('运行关闭尚未确认')).toBeVisible();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '强制退出' })); });
    expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    expect(b.finish).toHaveBeenCalledExactlyOnceWith(b.stop.mock.calls[0][0].command_id, { service_id: 'boot-one', acknowledge_unconfirmed: true }); expect(screen.getByText('运行关闭尚未确认')).toBeVisible();
  });
  it('explains unreconciled old sessions as unconfirmed closure and retains that fact after acknowledged exit', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.close(false);
    b.state.snapshot.shutdown!.projects[0].error_code = 'session_reconciliation_required'; b.state.snapshot.shutdown!.projects[0].result_reconciliation_required = true; await poll();
    expect(screen.getByRole('heading', { name: '关闭仍未确认' })).toBeVisible(); expect(screen.getByText('运行关闭尚未确认')).toBeVisible(); expect(screen.queryByText(/session_reconciliation_required/)).not.toBeInTheDocument(); expect(b.finish).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '强制退出' })); });
    expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible(); expect(screen.getByText('运行关闭尚未确认')).toBeVisible();
  });
  it('automatically finishes confirmed process closure while independently retaining unknown input or task results', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.close(); b.state.snapshot.shutdown!.projects[0].result_reconciliation_required = true;
    await poll(); expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    expect(screen.queryByRole('button', { name: '强制退出' })).not.toBeInTheDocument(); expect(screen.queryByText('运行关闭尚未确认')).not.toBeInTheDocument();
    expect(b.finish).toHaveBeenCalledExactlyOnceWith(b.stop.mock.calls[0][0].command_id, { service_id: 'boot-one', acknowledge_unconfirmed: false });
  });
  it('finishes confirmed process closure without exposing raw lifecycle_record_failed codes', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.close(); b.state.snapshot.shutdown!.projects[0].error_code = 'lifecycle_record_failed';
    await poll(); expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    expect(screen.queryByText(/lifecycle_record_failed/)).not.toBeInTheDocument(); expect(screen.queryByText('运行关闭尚未确认')).not.toBeInTheDocument();
    expect(b.finish).toHaveBeenCalledExactlyOnceWith(b.stop.mock.calls[0][0].command_id, { service_id: 'boot-one', acknowledge_unconfirmed: false });
  });
  it('binds closure retry to the saved shutdown command without creating another stop', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); const first = b.stop.mock.calls[0][0]; b.close(false); await poll();
    expect(screen.getByRole('heading', { name: '关闭仍未确认' })).toBeVisible();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试关闭' })); });
    expect(b.retry).toHaveBeenCalledTimes(1); expect(b.retry).toHaveBeenCalledWith(first.command_id, { service_id: first.service_id }); expect(b.stop).toHaveBeenCalledTimes(1); expect(b.finish).not.toHaveBeenCalled();
  });
  it('retries an unknown closure-retry reply against the same saved intent', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.close(false); await poll();
    expect(screen.getByRole('heading', { name: '关闭仍未确认' })).toBeVisible();
    b.retry.mockRejectedValueOnce(new TypeError('lost retry reply'));
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试关闭' })); });
    expect(screen.getByText('连接中断，退出结果未知')).toBeVisible();
    const first = b.retry.mock.calls[0];
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试关闭' })); });
    expect(b.retry).toHaveBeenCalledTimes(2); expect(b.retry.mock.calls[1]).toEqual(first); expect(b.stop).toHaveBeenCalledTimes(1);
  });
  it('ignores a pre-retry GET that arrives after the retry response, even at the same version', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start();
    b.close(false); await poll(); expect(screen.getByRole('heading', { name: '关闭仍未确认' })).toBeVisible();
    const stale = b.state.snapshot; const delayed = deferred<ServiceSnapshot>(); b.read.mockReturnValueOnce(delayed.promise); const reads = b.read.mock.calls.length;
    await poll(); expect(b.read).toHaveBeenCalledTimes(reads + 1);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试关闭' })); });
    await act(async () => { delayed.resolve(stale); }); expect(screen.queryByRole('heading', { name: '关闭仍未确认' })).not.toBeInTheDocument(); expect(screen.getByRole('heading', { name: '正在安全退出…' })).toBeVisible();
  });
  it('keeps an authoritative GET receipt when the original POST reply is later lost', async () => {
    const b = backend(); const delayed = deferred<ServiceSnapshot>(); b.stop.mockImplementationOnce(body => { b.state.snapshot = { ...service(), phase: 'stopping', shutdown: { service_id: body.service_id, command_id: body.command_id, requested_at_ms: 5, completed_at_ms: null, attempts: 1, acknowledge_unconfirmed: false, projects: [] } }; return delayed.promise; });
    mount(b.api); vi.useFakeTimers(); await preview(); fireEvent.click(screen.getByRole('button', { name: '确认退出' })); await poll();
    expect(screen.getByRole('heading', { name: '正在安全退出…' })).toBeVisible(); await act(async () => { delayed.reject(new TypeError('late lost reply')); });
    expect(screen.queryByText('连接中断，退出结果未知')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '重试停止' })).not.toBeInTheDocument();
  });
  it('never regresses a service snapshot to a lower u64 version', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.state.snapshot = { ...service(), version: '2' }; await poll();
    expect(b.read).toHaveBeenCalledTimes(2); expect(screen.getByRole('heading', { name: '正在安全退出…' })).toBeVisible();
  });
  it('keeps an uncertain finish pending rather than treating connection loss as success', async () => {
    const b = backend(); b.finish.mockRejectedValueOnce(new TypeError('connection closed')); mount(b.api); vi.useFakeTimers(); await start(); b.close(); await poll();
    expect(screen.getByText('连接中断，退出结果未知')).toBeVisible(); expect(screen.queryByRole('heading', { name: '本地服务已停止' })).not.toBeInTheDocument(); expect(b.stop).toHaveBeenCalledTimes(1);
    const first = b.finish.mock.calls[0]; await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试停止' })); });
    expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible(); expect(b.finish.mock.calls[1]).toEqual(first); expect(b.stop).toHaveBeenCalledTimes(1);
  });
  it('does not send the previous boot request to a restarted service', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers(); await start(); b.state.snapshot = { ...service(), service_id: 'new-boot' }; await poll();
    expect(screen.getByText(/本地服务已重新启动/)).toBeVisible(); expect(b.finish).not.toHaveBeenCalled(); expect(b.stop).toHaveBeenCalledTimes(1);
  });
  it('blocks stop while an existing entry has an unresolved submission, but still permits leaving without discarding it', async () => {
    const b = backend(); mount(b.api, <View pending/>); await preview(); expect(screen.getByRole('button', { name: '确认退出' })).toBeDisabled(); expect(screen.getByText('仍有提交正在处理或结果未确认')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '仅离开页面' })); expect(screen.getByRole('heading', { name: '已离开当前页面' })).toBeVisible(); expect(b.stop).not.toHaveBeenCalled();
  });
  it('retains an open form across an exit overlay and restores its own fields', async () => {
    const b = backend(); mount(b.api); fireEvent.click(screen.getByRole('button', { name: '打开原表单' })); fireEvent.change(screen.getByLabelText('范围'), { target: { value: '保留的输入' } });
    await preview(); fireEvent.click(screen.getByRole('button', { name: '仅离开页面' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button', { name: '返回工作台' }));
    expect(screen.getByRole('dialog', { name: '原来的表单' })).toBeVisible(); expect(screen.getByLabelText('范围')).toHaveValue('保留的输入');
  });
  it('leaves the project entry without extra focus reads and restores its directory input', async () => {
    const b = backend(); mount(b.api, <><LabExitButton/><ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={vi.fn()}/></>);
    const directoryInput = screen.getByRole('textbox', { name: '已有目录路径' });
    fireEvent.change(directoryInput, { target: { value: 'D:\\unfinished-project' } });
    await preview(); const readsAfterPrompt = b.read.mock.calls.length;
    fireEvent.click(screen.getByRole('button', { name: '仅离开页面' }));
    fireEvent(window, new Event('focus')); expect(b.read).toHaveBeenCalledTimes(readsAfterPrompt);
    fireEvent.click(screen.getByRole('button', { name: '返回工作台' })); expect(screen.getByRole('textbox', { name: '已有目录路径' })).toHaveValue('D:\\unfinished-project');
  });
  it('suspends actual project chat timers and focus refresh while retaining the selected project and message draft', async () => {
    await import('./settings/ChannelSettings');
    const { transport } = chatBackend(); saveToken('key'); render(<App/>);
    const composer = await screen.findByLabelText('发送给主控的消息');
    fireEvent.change(composer, { target: { value: '返回后继续的目标' } });
    fireEvent.click(screen.getByRole('button', { name: '设置' }));
    fireEvent.click(await screen.findByRole('tab', { name: '系统与数据' }));
    fireEvent.click(await screen.findByRole('button', { name: '退出 Lab' }));
    vi.useFakeTimers();
    fireEvent.click(screen.getByRole('button', { name: '仅离开页面' }));
    await act(async () => undefined);
    const calls = transport.mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(15000); fireEvent(window, new Event('focus')); fireEvent(document, new Event('visibilitychange')); });
    expect(transport).toHaveBeenCalledTimes(calls);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '返回工作台' })); });
    await act(async () => { fireEvent.click(within(screen.getByRole('complementary', { name: '设置导航' })).getByRole('button', { name: '返回工作台' })); });
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('返回后继续的目标');
    expect(transport.mock.calls.length).toBeGreaterThan(calls);
    expect(transport.mock.calls.some(([path]) => /\/(control|shutdown)$/.test(String(path)))).toBe(false);
  });
  it('keeps exit available from the standalone read-only workspace information page', async () => {
    const fetcher = vi.fn<typeof fetch>().mockImplementation(async input => String(input).endsWith('/service') ? json(service()) : String(input).endsWith('/workspace') ? json(workspace) : json({ items: [], next_after: null })); vi.stubGlobal('fetch', fetcher); saveToken('key'); render(<TaskWorkbench/>);
    await screen.findByRole('heading', { name: '任务管理' }); fireEvent.click(screen.getByRole('button', { name: '工作区信息' })); await preview(); fireEvent.click(screen.getByRole('button', { name: '仅离开页面' }));
    fireEvent.click(screen.getByRole('button', { name: '返回工作台' })); expect(screen.getByRole('heading', { name: '工作区信息' })).toBeVisible(); expect(fetcher.mock.calls.every(([, init]) => init?.method === 'GET')).toBe(true);
  });
  it('keeps the original command across authentication refresh and uses the new shared token', async () => {
    const b = backend(); b.stop.mockRejectedValueOnce(new TypeError('lost reply')).mockRejectedValueOnce(new ApiError('authentication_required', 'expired', 401)); const reconnect = vi.fn();
    render(<LabLifecycleScope api={b.api} onReconnect={reconnect}><View/></LabLifecycleScope>); await preview(); fireEvent.click(screen.getByRole('button', { name: '确认退出' })); await screen.findByText('连接中断，退出结果未知');
    fireEvent.click(screen.getByRole('button', { name: '重试停止' })); await screen.findByLabelText('本次启动密钥'); expect((screen.getByLabelText('本次启动密钥') as HTMLInputElement).type).toBe('pass' + 'word'); fireEvent.change(screen.getByLabelText('本次启动密钥'), { target: { value: 'new-key' } }); fireEvent.click(screen.getByRole('button', { name: '更新连接密钥' }));
    expect(reconnect).toHaveBeenCalledWith('new-key'); expect(screen.getByLabelText('本次启动密钥')).toHaveValue('');
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试停止' })); });
    expect(screen.getByRole('heading', { name: '正在安全退出…' })).toBeVisible(); expect(b.stop.mock.calls[2][0]).toEqual(b.stop.mock.calls[0][0]);
  });
  it('reports missing lifecycle APIs without disabling the pure frontend leave path', async () => {
    const b = backend(); b.read.mockRejectedValue(new ApiError('not_found', '退出能力不可用', 404)); mount(b.api); fireEvent.click(screen.getByRole('button', { name: '退出 Lab' }));
    await screen.findByText('退出能力不可用'); expect(screen.getByRole('button', { name: '确认退出' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '仅离开页面' })); expect(screen.getByRole('heading', { name: '已离开当前页面' })).toBeVisible();
  });
  it('reopens an already authorized ready-to-exit service and finishes without issuing a new stop', async () => {
    const b = backend(); const request: ShutdownWrite = { command_id: 'other-window', service_id: 'boot-one', expected_version: '1', project_ids: ['project-one'] }; await b.api.shutdown(request); b.close();
    render(<LabLifecycleScope api={b.api} checkOnStart><View/></LabLifecycleScope>);
    await screen.findByRole('heading', { name: '本地服务已停止' }); expect(b.finish).toHaveBeenCalledWith('other-window', { service_id: 'boot-one', acknowledge_unconfirmed: false }); expect(b.stop).toHaveBeenCalledTimes(1);
  });
  it('reopens an unfinished shutdown into its existing risk decision without resuming projects', async () => {
    const b = backend(); await b.api.shutdown({ command_id: 'saved-stop', service_id: 'boot-one', expected_version: '1', project_ids: ['project-one'] }); b.close(false);
    render(<LabLifecycleScope api={b.api} checkOnStart><View/></LabLifecycleScope>); await screen.findByRole('heading', { name: '关闭仍未确认' });
    expect(screen.getByRole('button', { name: '强制退出' })).toBeEnabled(); expect(b.stop).toHaveBeenCalledTimes(1); expect(b.finish).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '重试关闭' })); await waitFor(() => expect(b.retry).toHaveBeenCalledWith('saved-stop', { service_id: 'boot-one' })); expect(b.stop).toHaveBeenCalledTimes(1);
  });
  it('keeps the dialog keyboard trap and close focus on the shared Modal path', async () => {
    const b = backend(); mount(b.api); const trigger = screen.getByRole('button', { name: '退出 Lab' }); await preview();
    const dialog = screen.getByRole('dialog', { name: '退出 PrismLab？' }); const buttons = within(dialog).getAllByRole('button'); buttons.at(-1)!.focus(); fireEvent.keyDown(document, { key: 'Tab' }); expect(buttons[0]).toHaveFocus();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(trigger).toHaveFocus();
  });
  it('offers an in-dialog recheck button after a 409 service_scope_changed error', async () => {
    const b = backend(); b.stop.mockRejectedValueOnce(new ApiError('service_scope_changed', 'changed', 409)); mount(b.api); await preview();
    fireEvent.click(screen.getByRole('button', { name: '确认退出' }));
    expect(await screen.findByText(/项目状态有更新/)).toBeVisible();
    expect(screen.getByRole('button', { name: '确认退出' })).toBeDisabled();
    const recheck = screen.getByRole('button', { name: '重新检查服务' });
    expect(recheck).toBeVisible();
    const first = b.stop.mock.calls[0][0];
    b.state.snapshot = { ...b.state.snapshot, version: '18446744073709551611', projects: [projects[0]] };
    fireEvent.click(recheck);
    await waitFor(() => expect(screen.getByRole('button', { name: '确认退出' })).toBeEnabled());
    expect(screen.getByText(/1 个进行中轮次和5 项待处理任务/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '确认退出' }));
    await waitFor(() => expect(b.stop).toHaveBeenCalledTimes(2));
    expect(b.stop.mock.calls[1][0]).toMatchObject({ expected_version: '18446744073709551611', project_ids: ['project-one'] });
    expect(b.stop.mock.calls[1][0].command_id).not.toBe(first.command_id);
  });
  it('surfaces the persistence-failure explanation in the exited view when window closure stays disabled', async () => {
    const b = backend(); mount(b.api); vi.useFakeTimers();
    const requestId = 'a'.repeat(32);
    const desktopHook = window.__PRISMLAB_DESKTOP_EXIT__!;
    await act(async () => { desktopHook.request({ version: 1, requestId, serviceId: 'boot-one', ownership: 'owned', serviceEnded: false }); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '确认关闭' })); });
    b.close(true);
    b.state.snapshot.shutdown!.projects[0].error_code = 'lifecycle_record_failed';
    await poll();
    expect(screen.getByRole('heading', { name: '本地服务已停止' })).toBeVisible();
    await act(async () => { desktopHook.request({ version: 1, requestId, serviceId: 'boot-one', ownership: 'owned', serviceEnded: true }); });
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeDisabled();
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent('退出记录保存尚未确认');
    expect(alert).toHaveTextContent('请保留当前页面核对状态，窗口不会自动关闭。');
    expect(screen.queryByText(/lifecycle_record_failed/)).not.toBeInTheDocument();
  });
});
