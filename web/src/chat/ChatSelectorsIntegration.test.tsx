import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import { chatBackend, project } from '../test/chatFixtures';

afterEach(() => vi.unstubAllGlobals());

it('saves a model from the main composer, keeps the draft and shows the actual restart requirement without restarting', async () => {
  const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'session-main' },
    coordinator_process: { state: 'running', native_confirmed: true, session_id: 'session-main', reason: null },
    authorization: { native_config: true, model_calls: true, max_turns: 5, used_turns: 1 }, available_actions: ['authorize', 'send'] }));
  state.instances = state.instances.map(instance => ({ ...instance, availability: 'available' }));
  const original = transport.getMockImplementation()!;
  transport.mockImplementation(async (input, init) => {
    const response = await original(input, init);
    if (String(input).endsWith('/instances/claude-one') && init?.method === 'PUT') state.project = { ...state.project, version: '2', instance_restarts: [{ instance_id: 'claude-one', request: null, pending: { revision: '7', instance_version: '2', categories: ['model'], reason: '已更新：模型', native_config: false, hot_reload: 'unknown', restartable: true, turn_active: true, launch_blocked: null, fresh_process: false, executor_runs: [], terminal_hint: null } }] };
    return response;
  });
  saveToken('key'); render(<App/>);
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择模型配置/ })).toBeEnabled());
  fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '待讨论的研究目标' } });
  fireEvent.click(screen.getByRole('button', { name: /^选择模型配置/ }));
  const picker = await screen.findByRole('dialog', { name: '选择主控与模型' });
  fireEvent.change(within(picker).getByLabelText('搜索模型'), { target: { value: 'next-model' } });
  fireEvent.click(within(picker).getByRole('option', { name: /使用自定义模型.*next-model/ }));
  await screen.findByRole('region', { name: '审查实例 配置待重启' });
  expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('待讨论的研究目标');
  expect(screen.getByRole('button', { name: /^选择模型配置/ })).toHaveAttribute('title', '模型：next-model');
  expect(screen.getByRole('button', { name: '立即重启' })).toBeDisabled(); expect(screen.getByRole('button', { name: '本轮结束后重启' })).toBeEnabled();
  expect(state.project.coordinator?.session_id).toBe('session-main'); expect(state.restarts).toHaveLength(0);
  const writes = transport.mock.calls.filter(([path, init]) => init?.method !== 'GET' && String(path).startsWith('/api/v1/projects/')); expect(writes.map(([path]) => path)).toEqual(['/api/v1/projects/project-research/open', '/api/v1/projects/project-research/instances/claude-one']);
});

it('opens source configuration from the model picker while preserving the chat draft', async () => {
  const { transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null } }));
  saveToken('key'); render(<App/>);
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择模型配置/ })).toBeEnabled());
  fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '保留来源核对前的草稿' } });
  expect(screen.queryByRole('button', { name: '配置助手来源' })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: /^选择模型配置/ }));
  const picker = await screen.findByRole('dialog', { name: '选择主控与模型' });
  fireEvent.click(within(picker).getByRole('button', { name: '配置来源' }));
  expect(await screen.findByRole('dialog', { name: '审查实例 · 配置来源' })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: '关闭对话框' }));
  expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('保留来源核对前的草稿');
  expect(transport.mock.calls.filter(([path, init]) => init?.method && init.method !== 'GET' && String(path).startsWith('/api/v1/projects/')).map(([path]) => path)).toEqual(['/api/v1/projects/project-research/open', '/api/v1/projects/project-research/instances/claude-one/profile/preview']);
});
