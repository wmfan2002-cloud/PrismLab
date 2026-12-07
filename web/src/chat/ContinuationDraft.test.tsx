import { useState } from 'react';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { chatBackend, project } from '../test/chatFixtures';
import { turnView } from '../test/feedFixtures';
import ProjectChat from './ProjectChat';

afterEach(() => vi.unstubAllGlobals());

it.each(['', '原草稿\n保留引用对应的说明'])('offers one accurate draft action after stopping (draft=%j)', async initialDraft => {
  const initial = project({ project_id: `stopped-${initialDraft.length}`, status: 'paused', coordinator: { instance_id: 'codex-one', session_id: 'owned-session' },
    authorization: { native_config: true, model_calls: true, max_turns: 20, used_turns: 1 }, available_actions: ['send', 'resume'],
    coordinator_process: { state: 'ready', session_id: 'owned-session', native_confirmed: true, reason: '项目已暂停，排队输入不会自动处理。' } });
  const backend = chatBackend(initial); backend.state.feed.turns = [turnView({ state: 'interrupted' })];
  const api = new ApiClient('key');
  function Harness() {
    const [draft, setDraft] = useState(initialDraft);
    return <ProjectChat api={api} initialProject={initial} connected draft={draft} onDraft={setDraft} onSnapshot={vi.fn()} onFailure={vi.fn()} onConnected={vi.fn()} onTaskManagement={vi.fn()} onNavigationLock={vi.fn()}/>;
  }
  const { container } = render(<Harness/>);
  const action = await screen.findByRole('button', { name: initialDraft ? '编辑当前草稿' : '填写继续指令' });
  await waitFor(() => expect(action).toBeEnabled());
  const status = container.querySelector<HTMLDetailsElement>('.conversation-status-details')!;
  expect(status.open).toBe(false);
  expect(status).toHaveTextContent('项目已暂停，排队输入不会自动处理。');
  fireEvent.click(status.querySelector('summary')!);
  expect(status.open).toBe(true);
  expect(container.querySelectorAll('.composer-continuation .composer-continuation-action')).toHaveLength(1);
  expect(screen.getByRole('button', { name: '关闭本轮停止提示' })).toBeVisible();
  fireEvent.click(action);
  const input = screen.getByLabelText('发送给主控的消息');
  expect(input).toHaveFocus();
  expect(input).toHaveValue(initialDraft || '请从刚才停止的位置继续，先核对已完成的工作与已有结果。');
  expect(screen.getByRole('button', { name: '编辑当前草稿' })).toBeVisible();
  expect(screen.getByRole('button', { name: '继续对话' })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: '关闭本轮停止提示' }));
  expect(container.querySelector('.composer-continuation')).toBeNull();
  expect(backend.transport.mock.calls.filter(([, request]) => request?.method === 'POST')).toHaveLength(0);
});

it('hides the interrupted banner when a stopped coordinator turn never started or produced output', async () => {
  const initial = project({
    project_id: 'stopped-empty',
    status: 'idle',
    coordinator: { instance_id: 'codex-one', session_id: 'owned-session' },
    authorization: { native_config: true, model_calls: true, max_turns: 20, used_turns: 1 },
    available_actions: ['send', 'pause'],
    coordinator_process: { state: 'ready', session_id: 'owned-session', native_confirmed: true, reason: null },
  });
  const backend = chatBackend(initial);
  backend.state.feed.turns = [turnView({ state: 'interrupted', started_at_ms: null, last_activity_at_ms: null })];
  const api = new ApiClient('key');
  const { container } = render(
    <ProjectChat api={api} initialProject={initial} connected draft="" onDraft={vi.fn()} onSnapshot={vi.fn()} onFailure={vi.fn()} onConnected={vi.fn()} onTaskManagement={vi.fn()} onNavigationLock={vi.fn()}/>,
  );
  await screen.findByLabelText('发送给主控的消息');
  expect(container.querySelector('.composer-continuation')).toBeNull();
});
