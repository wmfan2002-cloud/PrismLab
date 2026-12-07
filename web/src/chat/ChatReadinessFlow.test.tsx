import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import { chatBackend, project } from '../test/chatFixtures';

afterEach(() => vi.unstubAllGlobals());
async function enter() {
  saveToken('key'); render(<App/>);
  await screen.findByRole('region', { name: '开始前需处理' });
  const draft = screen.getByRole('textbox', { name: '发送给主控的消息' });
  fireEvent.change(draft, { target: { value: '配置好后再讨论实验设计' } }); return draft;
}
const selected = { instance_id: 'codex-one', session_id: null };

describe('chat preparation through existing authorization and source flows', () => {
  it('takes a missing coordinator to its exact source before authorization and keeps the draft', async () => {
    const { state, transport } = chatBackend(project({ coordinator: selected }));
    state.instances[0] = { ...state.instances[0], availability: 'missing', detail: '没有发现指定程序，请先安装。' };
    const draft = await enter(); const panel = screen.getByRole('region', { name: '开始前需处理' });
    expect(within(panel).getByRole('status')).toHaveTextContent('尚未检测到 Codex 的可用程序。');
    expect(draft).toHaveAccessibleDescription('尚未检测到 Codex 的可用程序。');
    fireEvent.click(within(panel).getByRole('button', { name: '配置来源' }));
    const source = await screen.findByRole('dialog', { name: '分析实例 · 配置来源' }); fireEvent.click(within(source).getByRole('button', { name: '返回' }));
    expect(draft).toHaveValue('配置好后再讨论实验设计');
    fireEvent.click(within(panel).getByRole('button', { name: '查看说明' })); expect(within(panel).getByText('没有发现指定程序，请先安装。')).toBeVisible();
    expect(within(panel).getByRole('button', { name: '用量设置' })).toBeVisible();
    expect(transport.mock.calls.filter(([path, init]) => init?.method !== 'GET' && String(path).startsWith('/api/v1/projects/')).every(([path]) => ['/api/v1/projects/project-research/open', '/api/v1/projects/project-research/instances/codex-one/profile/preview'].includes(String(path)))).toBe(true);
  });
  it('asks only for missing model permission and never sends the prepared message after saving authorization', async () => {
    const { state, transport } = chatBackend(project({ coordinator: selected, authorization: { native_config: true, model_calls: false, used_turns: 1, max_turns: 5 }, available_actions: ['authorize'] }));
    state.instances[0] = { ...state.instances[0], availability: 'available' };
    const draft = await enter(); const panel = screen.getByRole('region', { name: '开始前需处理' });
    expect(within(panel).getByRole('status')).toHaveTextContent('本工作区的 Agent 使用已关闭，可在用量设置中开启。');
    fireEvent.click(within(panel).getByRole('button', { name: '用量设置' }));
    const sidebar = await screen.findByRole('complementary', { name: '任务与执行者' });
    expect(await within(sidebar).findByRole('button', { name: '保存对话设置' })).toBeVisible();
    expect(within(sidebar).getByRole('checkbox', { name: '使用已有配置' })).toBeChecked();
    fireEvent.click(within(sidebar).getByRole('checkbox', { name: '启用 Agent' }));
    fireEvent.click(within(sidebar).getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: '开始前需处理' })).not.toBeInTheDocument());
    expect(draft).toHaveValue('配置好后再讨论实验设计');
    expect(screen.getByRole('button', { name: '发送消息' })).toBeEnabled();
    expect(transport.mock.calls.some(([path]) => /\/(messages|control|restart)$/.test(String(path)))).toBe(false);
    expect(state.project.authorization).toMatchObject({ native_config: true, model_calls: true, used_turns: 1, max_turns: 5 });
  });
  it('offers native-turn allowance adjustment while preserving a paused project and its draft', async () => {
    const { state, transport } = chatBackend(project({ coordinator: selected, status: 'paused', authorization: { native_config: true, model_calls: true, used_turns: 4, max_turns: 4 }, available_actions: ['authorize'] }));
    state.instances[0] = { ...state.instances[0], availability: 'available' };
    const draft = await enter(); const panel = screen.getByRole('region', { name: '开始前需处理' });
    expect(within(panel).getByRole('status')).toHaveTextContent('预算限制');
    fireEvent.click(within(panel).getByRole('button', { name: '查看说明' }));
    expect(within(panel).getByText('已达到你设置的 4 轮上限（已用 4 轮）。')).toBeVisible();
    fireEvent.click(within(panel).getByRole('button', { name: '用量设置' }));
    const sidebar = await screen.findByRole('complementary', { name: '任务与执行者' });
    expect(await within(sidebar).findByRole('button', { name: '保存对话设置' })).toBeVisible();
    fireEvent.change(within(sidebar).getByLabelText('轮次上限'), { target: { value: '6' } });
    fireEvent.click(within(sidebar).getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: '开始前需处理' })).not.toBeInTheDocument()); expect(state.project.status).toBe('paused');
    expect(state.project.authorization).toMatchObject({ used_turns: 4, max_turns: 6 }); expect(draft).toHaveValue('配置好后再讨论实验设计');
    expect(screen.getByText('项目已暂停；恢复后才会继续投递。')).toBeVisible();
    expect(transport.mock.calls.some(([path]) => /\/(messages|control|restart)$/.test(String(path)))).toBe(false);
  });
  it('keeps the actual connection failure visible even while authorization is missing', async () => {
    const { state } = chatBackend(project({ coordinator: selected })); await enter();
    state.failProject = true; fireEvent(window, new Event('focus'));
    await waitFor(() => expect(screen.getByText('连接中断，草稿已保留。重连后再继续。')).toBeVisible());
    const panel = screen.getByRole('region', { name: '开始前需处理' }); expect(within(panel).getByRole('button', { name: '用量设置' })).toBeDisabled();
  });
});
