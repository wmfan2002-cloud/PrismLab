import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import { chatBackend, project, worker } from '../test/chatFixtures';
import { feedMessage, turnView } from '../test/feedFixtures';
import { chooseContext, clickChatTool } from '../test/navigation';

const label = '暂未收到新的输出或工具进展';
const visibleInactivity = () => screen.getAllByText(label).filter(node => !node.closest('[aria-hidden="true"]'));
afterEach(() => vi.unstubAllGlobals());

function visibleRuntime() {
  const old = Date.now() - 180_000;
  const backend = chatBackend(project({ status: 'running', coordinator: { instance_id: 'codex-one', session_id: 'session-main' }, executor_ids: ['claude-one'],
    authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 2 }, available_actions: ['send', 'pause', 'stop'],
    coordinator_process: { state: 'running', session_id: 'session-main', native_confirmed: true, reason: null }, stoppable_scopes: [{ kind: 'coordinator' }] }));
  backend.state.instances = backend.state.instances.map(instance => ({ ...instance, availability: 'available' }));
  backend.state.workers = [{ ...worker, instance_id: 'claude-one', label: '审查实例', turn_state: 'running' }];
  backend.state.messages = [feedMessage({ id: 'dispatch', sequence: '9', rev: '9', task_id: worker.task_id, run_id: worker.run_id, kind: 'status', text: '已派发修订 1', display_text: '已派发修订 1', recipient: 'claude-one', turn_id: null })];
  backend.state.feed = { ...backend.state.feed, rev: '10',
    turns: [turnView({ state: 'running', rev: '10', order: '10', started_at_ms: old, ended_at_ms: null, last_activity_at_ms: old })],
    runs: [{ task_id: worker.task_id, run_id: worker.run_id!, instance_id: 'claude-one', turn_state: 'running', active_since_ms: old, last_activity_at_ms: old, latest_activity: null }] };
  return backend;
}
async function open() {
  saveToken('key'); render(<App/>);
  await screen.findByRole('heading', { name: '分析实例' });
  chooseContext('任务');
}

describe('runtime feedback in the real chat composition', () => {
  it('shows coordinator and exact-run inactivity, clears it on events and never sends an automatic command', async () => {
    const { state, transport } = visibleRuntime(); await open();
    await waitFor(() => expect(visibleInactivity()).toHaveLength(3)); // dock, run reference, sidebar
    expect(screen.getByRole('button', { name: '停止项目助手本轮' })).toBeEnabled();
    // A background app-update check is also POST; this assertion guards task/control commands.
    const unexpectedPosts = transport.mock.calls.filter(([path, init]) => {
      const route = String(path);
      return init?.method === 'POST' && route !== '/api/v1/app/update/check' && !route.endsWith('/open');
    });
    expect(unexpectedPosts).toHaveLength(0);
    state.feed.rev = '20'; state.feed.turns = state.feed.turns.map(turn => ({ ...turn, rev: '20', last_activity_at_ms: Date.now() }));
    state.feed.runs = state.feed.runs.map(run => ({ ...run, last_activity_at_ms: Date.now() }));
    fireEvent(window, new Event('focus'));
    await waitFor(() => expect(screen.queryByText(label)).not.toBeInTheDocument());
    expect(state.project.authorization.used_turns).toBe(2);
  });
  it('removes inactivity when paused or unable to read current state, leaving execution decisions to the user', async () => {
    const { state, transport } = visibleRuntime(); await open();
    await waitFor(() => expect(visibleInactivity()).toHaveLength(3));
    clickChatTool('暂停项目推进');
    await waitFor(() => expect(screen.queryByText(label)).not.toBeInTheDocument());
    expect(transport.mock.calls.filter(([path, init]) => String(path).endsWith('/control') && init?.method === 'POST')).toHaveLength(1);
    state.project = { ...state.project, status: 'running', version: '3' }; fireEvent(window, new Event('focus'));
    await waitFor(() => expect(visibleInactivity()).toHaveLength(3));
    state.failProject = true; fireEvent(window, new Event('focus'));
    await waitFor(() => expect(screen.queryByText(label)).not.toBeInTheDocument());
    expect(screen.getByText(/读取最新状态失败/)).toBeVisible();
  });
  it('stops calling a finished, non-exited executor active without marking its task complete', async () => {
    const { state } = visibleRuntime();
    state.workers = state.workers.map(card => ({ ...card, turn_state: 'completed' }));
    state.feed.runs = state.feed.runs.map(run => ({ ...run, turn_state: 'completed' }));
    await open();
    await waitFor(() => expect(screen.getAllByText('本轮已结束 · 未提交')).toHaveLength(3)); // summary, run reference, sidebar
    expect(state.workers[0].status).toBe('running'); expect(state.workers[0].exit).toBeNull(); expect(state.workers[0].submitted).toBe(false);
    expect(visibleInactivity()).toHaveLength(1); // only the coordinator is still quiet and running
  });
});
