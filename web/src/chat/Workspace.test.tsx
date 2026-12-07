import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import { chatBackend, project, worker } from '../test/chatFixtures';
import { chooseContext, clickChatTool } from '../test/navigation';

let originalScrollIntoView: PropertyDescriptor | undefined;
beforeEach(() => {
  originalScrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollIntoView');
  Object.defineProperty(Element.prototype, 'scrollIntoView', { configurable: true, writable: true, value: vi.fn() });
});
afterEach(() => {
  if (originalScrollIntoView) Object.defineProperty(Element.prototype, 'scrollIntoView', originalScrollIntoView);
  else delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
  vi.unstubAllGlobals();
});
async function enter() {
  saveToken('test'); render(<App/>);
  await screen.findByRole('heading', { name: '审查实例' });
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
}

describe('integrated research workspace', () => {
  it('switches work views without losing the draft or granting execution permission', async () => {
    const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null }, executor_ids: ['codex-one'] }));
    await enter(); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '这份草稿属于当前对话' } });
    clickChatTool('团队与模式');
    expect(screen.getAllByRole('heading', { name: '团队与模式' })[0]).toBeVisible(); expect(screen.getByText('已选 1 位')).toBeVisible();
    expect(screen.queryByRole('region', { name: '任务与运行' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '修改模型 分析实例' }));
    const picker = await screen.findByRole('dialog', { name: '选择模型' }); expect(within(picker).getByText('分析实例')).toBeVisible();
    fireEvent.click(within(picker).getByRole('button', { name: '手动输入模型 ID' }));
    fireEvent.change(within(picker).getByLabelText('手动模型 ID'), { target: { value: 'chosen-model' } });
    fireEvent.click(within(picker).getByRole('button', { name: '保存模型配置' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(state.instances.find(item => item.instance_id === 'codex-one')?.model).toBe('chosen-model');
    fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(screen.getByRole('region', { name: '任务与运行' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '收起左侧栏' })); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('这份草稿属于当前对话');
    fireEvent.click(screen.getByRole('button', { name: '展开左侧栏' }));
    expect(transport.mock.calls.filter(([path, init]) => init?.method === 'POST' && String(path) !== '/api/v1/app/update/check').map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
    expect(state.project.authorization.model_calls).toBe(false);
  });
  it('keeps submitted results distinct from completed tasks when filtering', async () => {
    const { state } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null } }));
    state.workers = [{ ...worker, task_id: 'review', current_goal: '报告等待验收', status: 'awaiting_review', submitted: true }, { ...worker, task_id: 'done', current_goal: '已验收的方法比较', status: 'completed', exit: 'succeeded', turn_state: 'completed' }];
    await enter(); chooseContext('任务');
    const sidebar = screen.getByRole('complementary', { name: '任务与执行者' });
    const tasks = screen.getByRole('region', { name: '任务与运行' });
    expect(within(sidebar).getByRole('button', { name: '当前 1' })).toHaveAttribute('aria-pressed', 'true');
    expect(within(tasks).queryByText('已验收的方法比较')).not.toBeInTheDocument();
    fireEvent.click(within(sidebar).getByRole('button', { name: '需关注 1' })); expect(within(tasks).getByRole('heading', { name: '报告等待验收' })).toBeVisible(); expect(within(tasks).queryByText('已验收的方法比较')).not.toBeInTheDocument();
    fireEvent.click(within(sidebar).getByRole('button', { name: '已完成 1' })); expect(within(tasks).getByRole('heading', { name: '已验收的方法比较' })).toBeVisible(); expect(within(tasks).queryByText('报告等待验收')).not.toBeInTheDocument();
    fireEvent.click(within(sidebar).getByRole('button', { name: '全部 2' })); expect(within(tasks).getAllByRole('article')).toHaveLength(2);
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '保留任务筛选和这份草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '关闭右栏' })); chooseContext('任务');
    expect(screen.getByRole('button', { name: '全部 2' })).toHaveAttribute('aria-pressed', 'true');
    clickChatTool('团队与模式'); fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(screen.getByRole('button', { name: '全部 2' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('保留任务筛选和这份草稿');
  });
  it('opens the existing mode editor from the composer without silently changing authorization', async () => {
    const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null }, executor_ids: ['codex-one'] }));
    await enter(); const initialMode = state.project.mode;
    const control = screen.getByRole('button', { name: /^协作模式：/ });
    expect(control.closest('.composer-bar-start')).not.toBeNull();
    expect(document.querySelector('.chat-heading-avatar')).toHaveAttribute('data-runtime', 'claude');
    fireEvent.click(control);
    const modeDialog = await screen.findByRole('dialog', { name: '协作模式' }); expect(modeDialog).toBeVisible();
    fireEvent.click(within(modeDialog).getByRole('button', { name: '团队与规则' }));
    expect((await screen.findAllByRole('heading', { name: '团队与模式' }))[0]).toBeVisible();
    expect(state.project.mode).toBe(initialMode); expect(state.project.authorization.model_calls).toBe(false);
    expect(transport.mock.calls.filter(([path, init]) => init?.method === 'POST' && String(path) !== '/api/v1/app/update/check').map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
  });
});
