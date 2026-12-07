import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { project } from '../test/chatFixtures';
import RestartPrompt, { CoordinatorProcessLine, RestartResult, executorRestartNotice, processLabel, restartStatus, useRestartOutcome } from './RestartPrompt';
import type { CoordinatorProcess, InstanceRestart, PendingRestart, ProjectSnapshot, RestartRequestView } from './types';

function pending(overrides: Partial<PendingRestart> = {}): PendingRestart {
  return { revision: '12', instance_version: '3', categories: ['model'], reason: '已更新：模型', native_config: false, hot_reload: 'unknown', restartable: true, turn_active: false, launch_blocked: null, fresh_process: false, executor_runs: [], terminal_hint: null, ...overrides };
}
function request(overrides: Partial<RestartRequestView> = {}): RestartRequestView {
  return { command_id: 'restart-command', when: 'after_turn', state: 'scheduled', reason: null, target_revision: '12', session_id: 'session-main', old_attempt_id: 'attempt-old', new_attempt_id: null, fresh_process: false, native_confirmed: true, ...overrides };
}
function view(overrides: Partial<InstanceRestart> = {}): InstanceRestart {
  return { instance_id: 'claude-one', pending: pending(), request: null, ...overrides };
}
function mount(restart: InstanceRestart, connected = true) {
  const api = new ApiClient('key'); const onSaved = vi.fn(); const onFailure = vi.fn();
  const call = vi.spyOn(api, 'restartInstance').mockResolvedValue({ ...project({ version: '9' }), restart: request({ state: 'restarting', when: 'now' }) });
  render(<RestartPrompt api={api} project={project()} restart={restart} label="审查实例" connected={connected} onSaved={onSaved} onRefresh={vi.fn().mockResolvedValue(undefined)} onFailure={onFailure}/>);
  return { call, onSaved, onFailure };
}

describe('coordinator process and restart prompt', () => {
  it('shows blocked-process reasons in full without expanding compact running status lines', () => {
    const reason = 'Agent 的 MCP 配置里已有名为 prismlab 的服务（即使已停用），会与 Lab 工具桥冲突；请在 Agent 配置中改名或移除后重试。';
    const base: CoordinatorProcess = { state: 'not_started', reason, session_id: null, native_confirmed: false };
    const { rerender } = render(<CoordinatorProcessLine process={base}/>);
    expect(screen.getByRole('status')).toHaveClass('explain'); expect(screen.getByRole('status')).toHaveTextContent(reason);
    rerender(<CoordinatorProcessLine process={{ ...base, state: 'needs_attention' }}/>);
    expect(screen.getByRole('status')).toHaveClass('explain');
    rerender(<CoordinatorProcessLine process={{ ...base, state: 'running' }}/>);
    expect(screen.getByRole('status')).not.toHaveClass('explain');
    rerender(<CoordinatorProcessLine process={{ ...base, reason: null }}/>);
    expect(screen.getByRole('status')).not.toHaveClass('explain');
  });
  it('names every process state and keeps the reason readable', () => {
    const base: CoordinatorProcess = { state: 'ready', reason: null, session_id: 's', native_confirmed: true };
    expect(processLabel(base)).toEqual({ label: '主控进程已就绪', tone: 'ready' });
    expect(processLabel({ ...base, native_confirmed: false }).label).toContain('首次输入时确认');
    expect(processLabel({ ...base, state: 'starting' })).toEqual({ label: '主控进程启动中', tone: 'busy' });
    expect(processLabel({ ...base, state: 'running' }).label).toBe('主控执行中');
    expect(processLabel({ ...base, state: 'restarting' }).label).toContain('重启');
    expect(processLabel({ ...base, state: 'stopping' }).label).toBe('主控进程关闭中');
    expect(processLabel({ ...base, state: 'needs_attention' }).tone).toBe('warning');
    expect(processLabel({ ...base, state: 'not_started' })).toEqual({ label: '主控未启动', tone: 'idle' });
    render(<CoordinatorProcessLine process={{ ...base, state: 'not_started', reason: '尚未授权沿用原生配置与调用模型。' }}/>);
    expect(screen.getByRole('status')).toHaveTextContent('主控未启动 · 尚未授权沿用原生配置与调用模型。');
  });
  it('describes each restart result without claiming more than was observed', () => {
    expect(restartStatus(null)).toBeNull();
    expect(restartStatus(request())).toContain('本轮结束后重启');
    expect(restartStatus(request({ when: 'now' }))).toContain('安全关闭点');
    expect(restartStatus(request({ state: 'restarting' }))).toContain('恢复同一原生会话');
    expect(restartStatus(request({ state: 'resumed' }))).toBe('已重启并恢复同一原生会话。');
    expect(restartStatus(request({ state: 'resumed', reason: '已清除的模型设置无法应用到已有的 Codex 会话。' }))).toContain('Codex');
    expect(restartStatus(request({ state: 'resumed', fresh_process: true, reason: '此前没有对话。' }))).toBe('已以新进程开始：此前没有对话，没有可恢复的内容。');
    expect(restartStatus(request({ state: 'restarting', fresh_process: true }))).toContain('以新进程开始');
    expect(restartStatus(request(), true)).toContain('恢复推进后才会重启');
    expect(restartStatus(request({ state: 'deferred', reason: null }))).toBe('已选择稍后重启。');
    expect(restartStatus(request({ state: 'deferred', reason: '已选择稍后重启；提示保留。' }))).toBe('已选择稍后重启；提示保留。');
    expect(restartStatus(request({ state: 'blocked', reason: '已请求停止' }))).toBe('未重启：已请求停止');
    expect(restartStatus(request({ state: 'failed', reason: '恢复未成功' }))).toBe('重启未完成：恢复未成功');
    expect(restartStatus(request({ state: 'reconciliation_required', reason: null }))).toBe('需要核对');
  });
  it('offers now, after the turn and later, and sends exactly the prompt it answers', async () => {
    const { call, onSaved } = mount(view());
    expect(screen.getByText('配置已更新。审查实例 需要重启以加载新配置；会恢复同一原生会话，不中断当前轮次。')).toBeVisible();
    expect(screen.getByText(/已更新：模型 · 热加载未经验证/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '立即重启' }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(call).toHaveBeenCalledWith('project-research', 'claude-one', { command_id: expect.any(String), expected_instance_version: '3', target_revision: '12', when: 'now' });
    fireEvent.click(screen.getByRole('button', { name: '稍后' }));
    await waitFor(() => expect(call).toHaveBeenCalledTimes(2));
    expect(call.mock.calls[1][2].when).toBe('later');
  });
  it('explains why now is unavailable while a turn runs and keeps after-turn available', () => {
    const { call } = mount(view({ pending: pending({ turn_active: true }) }));
    const now = screen.getByRole('button', { name: '立即重启' });
    expect(now).toBeDisabled(); expect(now).toHaveAccessibleDescription('当前轮次执行中，请选本轮结束后重启。');
    fireEvent.click(now); expect(call).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '本轮结束后重启' }));
    expect(call.mock.calls[0][2].when).toBe('after_turn');
  });
  it('shows a scheduled choice, an in-flight restart and a later choice for the current prompt only', () => {
    const { unmount } = render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ request: request() })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText(/已排定：本轮结束后重启/)).toBeVisible();
    expect(screen.getByRole('button', { name: '本轮结束后重启' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '立即重启' })).toBeEnabled();
    unmount();
    const second = render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ request: request({ state: 'restarting' }) })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    for (const name of ['立即重启', '本轮结束后重启', '稍后']) expect(screen.getByRole('button', { name })).toBeDisabled();
    second.unmount();
    // A request for an older prompt is not shown as the answer to a newer one.
    render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ request: request({ state: 'deferred', target_revision: '11', reason: '已选择稍后重启。' }) })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.queryByText('已选择稍后重启。')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '稍后' })).toBeEnabled();
  });
  it('reports an unsuccessful result without actions and the ordinary-terminal hint for native changes', () => {
    const { unmount } = render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ pending: null, request: request({ state: 'failed', reason: '会话与材料已保留。' }) })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText('重启未完成：会话与材料已保留。')).toBeVisible();
    expect(screen.getByRole('region', { name: '审查实例 配置待重启' })).toHaveClass('warning');
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    unmount();
    render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ pending: pending({ native_config: true, terminal_hint: '本机配置也影响普通终端；请自行结束并重新打开相应 Agent。' }) })} label="审查实例" connected={false} onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText(/普通终端/)).toBeVisible();
    expect(screen.getByRole('button', { name: '立即重启' })).toBeDisabled();
  });
  it('keeps the prompt and shows the server explanation when a restart is refused', async () => {
    const api = new ApiClient('key'); const onFailure = vi.fn();
    vi.spyOn(api, 'restartInstance').mockRejectedValue(new ApiError('turn_active', '当前轮次执行中，不能立即重启；请选择本轮结束后重启。', 409));
    render(<RestartPrompt api={api} project={project()} restart={view()} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn().mockResolvedValue(undefined)} onFailure={onFailure}/>);
    fireEvent.click(screen.getByRole('button', { name: '立即重启' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('当前轮次执行中，不能立即重启');
    expect(onFailure).toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '本轮结束后重启' })).toBeEnabled();
  });
  it('says before and after the click when there was no conversation to resume', () => {
    const { unmount } = render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ pending: pending({ fresh_process: true }) })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText(/此前没有对话，将以新进程开始/)).toBeVisible();
    expect(screen.queryByText(/会恢复同一原生会话/)).not.toBeInTheDocument();
    unmount();
    render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ pending: null, request: request({ state: 'resumed', fresh_process: true, reason: '此前没有对话。' }) })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText('已以新进程开始：此前没有对话，没有可恢复的内容。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '知道了' }));
    expect(screen.queryByRole('region')).not.toBeInTheDocument();
  });
  it('never offers a lossless restart for an Agent without exact session restoration', () => {
    const blocked = '此 Agent 不能精确恢复原会话：重启会新建会话并附交接材料，须你确认，Lab 不会自动执行。';
    mount(view({ pending: pending({ exact_resume: false, launch_blocked: blocked }) }));
    expect(screen.getByText(/不能精确恢复原生会话：重启会新建原生会话并附交接材料，须你确认，不会自动执行/)).toBeVisible();
    expect(screen.queryByText(/会恢复同一原生会话/)).not.toBeInTheDocument();
    for (const name of ['立即重启', '本轮结束后重启']) { expect(screen.getByRole('button', { name })).toBeDisabled(); expect(screen.getByRole('button', { name })).toHaveAccessibleDescription(blocked); }
  });
  it('keeps now and after-turn unavailable without authorization or while a restart is in flight', () => {
    const { call } = mount(view({ pending: pending({ launch_blocked: '尚未授权沿用原生配置与调用模型。' }) }));
    for (const name of ['立即重启', '本轮结束后重启']) expect(screen.getByRole('button', { name })).toHaveAccessibleDescription('尚未授权沿用原生配置与调用模型。');
    expect(screen.getByRole('button', { name: '立即重启' })).toBeDisabled(); expect(screen.getByRole('button', { name: '本轮结束后重启' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '稍后' })); expect(call.mock.calls[0][2].when).toBe('later');
    cleanup();
    // A newer change during an in-flight restart neither hides it nor re-enables the choices.
    render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ pending: pending({ revision: '13' }), request: request({ state: 'restarting', target_revision: '12' }) })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText(/正在重启：已安全关闭原进程/)).toBeVisible();
    expect(screen.getByText('正在重启，完成后可对最新的配置提示重新选择。')).toBeVisible();
    for (const name of ['立即重启', '本轮结束后重启', '稍后']) expect(screen.getByRole('button', { name })).toBeDisabled();
  });
  it('explains that pause holds an after-turn restart but not an explicit one', () => {
    render(<RestartPrompt api={new ApiClient('key')} project={project({ status: 'paused' })} restart={view({ request: request() })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText(/「立即重启」仍会重启进程（不发送输入）/)).toBeVisible();
    expect(screen.getByText(/项目暂停中，恢复推进后才会重启/)).toBeVisible();
    expect(screen.getByRole('button', { name: '立即重启' })).toBeEnabled();
  });
  it('identifies executor Runs that keep their launch configuration', () => {
    const snapshot = project({ instance_restarts: [view({ instance_id: 'codex-one', pending: pending({ restartable: false, executor_runs: [{ task_id: 'task-one', run_id: 'run-one' }] }) })] });
    expect(executorRestartNotice(snapshot, 'codex-one', 'task-one', 'run-one')).toBe(true);
    expect(executorRestartNotice(snapshot, 'codex-one', 'task-one', 'run-two')).toBe(false);
    expect(executorRestartNotice(snapshot, 'claude-one', 'task-one', 'run-one')).toBe(false);
    expect(executorRestartNotice(undefined, 'codex-one', 'task-one', 'run-one')).toBe(false);
    expect(executorRestartNotice(snapshot, null, 'task-one', null)).toBe(false);
  });
});

function Outcome({ snapshot, instanceId = 'claude-one' }: { snapshot: ProjectSnapshot; instanceId?: string }) {
  const { outcome, dismiss } = useRestartOutcome(snapshot, instanceId);
  return outcome ? <RestartResult label="审查实例" fresh={outcome.fresh} onDismiss={dismiss}/> : null;
}
const ready: CoordinatorProcess = { state: 'ready', reason: null, session_id: 'session-main', native_confirmed: true };

describe('restart strip details and the completed-restart confirmation', () => {
  it('keeps the turn note only as the disabled reason once after-turn is scheduled', () => {
    render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ pending: pending({ turn_active: true }), request: request() })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    const now = screen.getByRole('button', { name: '立即重启' }); expect(now).toBeDisabled();
    expect(now).toHaveAccessibleDescription('当前轮次执行中；已排定本轮结束后重启。'); expect(screen.getByText('当前轮次执行中；已排定本轮结束后重启。')).toHaveClass('sr-only');
    expect(screen.queryByText('当前轮次执行中，请选本轮结束后重启。')).not.toBeInTheDocument(); expect(screen.getByText(/已排定：本轮结束后重启/)).toBeVisible();
    expect(screen.getByRole('button', { name: '本轮结束后重启' })).toBeDisabled();
  });
  it('shortens the pause note when after-turn is already scheduled', () => {
    render(<RestartPrompt api={new ApiClient('key')} project={project({ status: 'paused' })} restart={view({ request: request() })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByText('项目已暂停：「立即重启」仍会重启进程（不发送输入）。')).toBeVisible(); expect(screen.queryByText(/「本轮结束后重启」会等恢复推进后执行/)).not.toBeInTheDocument();
  });
  it('confirms a restart whose record disappears while the same Lab session is ready again, until dismissed', () => {
    const watching = project({ coordinator_process: { ...ready, state: 'restarting' }, instance_restarts: [view({ request: request({ state: 'restarting', when: 'now' }) })] });
    const { rerender } = render(<Outcome snapshot={watching}/>); expect(screen.queryByRole('region')).not.toBeInTheDocument();
    rerender(<Outcome snapshot={project({ coordinator_process: ready, instance_restarts: [] })}/>);
    const result = screen.getByRole('region', { name: '审查实例 重启结果' }); expect(result).toHaveClass('success'); expect(screen.getByText('已重启并恢复同一原生会话。')).toBeVisible();
    expect(screen.getByText(/新配置是否生效，以下一轮的实际观察为准/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '知道了' })); expect(screen.queryByRole('region')).not.toBeInTheDocument();
  });
  it('says a fresh process started when there was no conversation, and clears itself after a while', () => {
    vi.useFakeTimers();
    try {
      const { rerender } = render(<Outcome snapshot={project({ coordinator_process: ready, instance_restarts: [view({ pending: null, request: request({ fresh_process: true }) })] })}/>);
      rerender(<Outcome snapshot={project({ coordinator_process: { ...ready, state: 'running' }, instance_restarts: [] })}/>);
      expect(screen.getByText('已以新进程开始：此前没有对话，没有可恢复的内容。')).toBeVisible();
      act(() => { vi.advanceTimersByTime(30000); }); expect(screen.queryByRole('region')).not.toBeInTheDocument();
    } finally { vi.useRealTimers(); }
  });
  it('makes no claim when the process did not come back, the session changed, nothing was in flight, or the coordinator changed', () => {
    const inFlight = project({ coordinator_process: ready, instance_restarts: [view({ request: request({ state: 'restarting' }) })] });
    const first = render(<Outcome snapshot={inFlight}/>); first.rerender(<Outcome snapshot={project({ coordinator_process: { ...ready, state: 'needs_attention' }, instance_restarts: [] })}/>);
    expect(screen.queryByRole('region')).not.toBeInTheDocument(); first.unmount();
    const second = render(<Outcome snapshot={inFlight}/>); second.rerender(<Outcome snapshot={project({ coordinator_process: { ...ready, session_id: 'another-session' }, instance_restarts: [] })}/>);
    expect(screen.queryByRole('region')).not.toBeInTheDocument(); second.unmount();
    const third = render(<Outcome snapshot={project({ coordinator_process: ready, instance_restarts: [view({ request: request({ state: 'deferred' }) })] })}/>); third.rerender(<Outcome snapshot={project({ coordinator_process: ready, instance_restarts: [] })}/>);
    expect(screen.queryByRole('region')).not.toBeInTheDocument(); third.unmount();
    const fourth = render(<Outcome snapshot={inFlight}/>); fourth.rerender(<Outcome snapshot={project({ coordinator_process: ready, instance_restarts: [] })} instanceId="codex-one"/>);
    expect(screen.queryByRole('region')).not.toBeInTheDocument(); fourth.unmount();
    render(<Outcome snapshot={project({ coordinator_process: ready, instance_restarts: [] })} instanceId={undefined as unknown as string}/>); expect(screen.queryByRole('region')).not.toBeInTheDocument();
  });
  it('shows a resumed result with a reason as a success that can be dismissed', () => {
    render(<RestartPrompt api={new ApiClient('key')} project={project()} restart={view({ pending: null, request: request({ state: 'resumed', reason: '已清除的模型设置无法应用到已有的 Codex 会话。' }) })} label="审查实例" connected onSaved={vi.fn()} onRefresh={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByRole('region', { name: '审查实例 配置待重启' })).toHaveClass('success'); expect(screen.getByText(/Codex 会话/)).toBeVisible();
  });
});
