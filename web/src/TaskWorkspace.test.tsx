import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App';
import { ApiClient, ApiError, saveToken, type TaskDetail } from './api';
import { CHANNEL_SETTINGS, requestNavigation } from './shell/Navigation';
import { chatBackend, project } from './test/chatFixtures';
import { json, requirements, task } from './test/fixtures';

beforeAll(async () => {
  await Promise.all([import('./task-center/TaskCenterWorkspace'), import('./TaskWorkbench')]);
});
let originalScrollIntoView: PropertyDescriptor | undefined;
beforeEach(() => {
  originalScrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollIntoView');
  Object.defineProperty(Element.prototype, 'scrollIntoView', { configurable: true, writable: true, value: vi.fn() });
});
afterEach(() => {
  if (originalScrollIntoView) Object.defineProperty(Element.prototype, 'scrollIntoView', originalScrollIntoView);
  else delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
  vi.unstubAllGlobals(); window.localStorage.clear();
});
async function openWorkspace(records: TaskDetail[] = [task()]) {
  const current = project({ conversation_id: 'default', conversation_name: '方法探索', default_conversation_id: 'default', coordinator: { instance_id: 'claude-one', session_id: null } });
  const b = chatBackend(current);
  const original = b.transport.getMockImplementation()!;
  b.transport.mockImplementation((input, init) => {
    const path = new URL(String(input), 'http://localhost').pathname;
    if (path.endsWith('/conversations')) return Promise.resolve(json({ items: [{ ...current, conversation_id: 'default', name: '方法探索' }] }));
    if (path.endsWith('/conversations/default')) return Promise.resolve(json(b.state.project));
    if (path.endsWith('/task-records') && (!init?.method || init.method === 'GET')) return Promise.resolve(json({ items: records, next_after: null }));
    return original(input, init);
  });
  saveToken('test'); render(<App/>);
  await screen.findByRole('heading', { name: '方法探索' });
  await within(screen.getByRole('complementary', { name: '主导航' })).findByRole('button', { name: '方法探索' });
  return b;
}
function navigation() { return within(screen.getByRole('complementary', { name: '主导航' })); }
function openProjectWorkbench(label: '任务管理' | 'Lab 会话') {
  const nav = navigation();
  fireEvent.click(nav.getByRole('button', { name: '研究项目：项目操作' }));
  fireEvent.click(nav.getByRole('menuitem', { name: '打开任务中心' }));
  if (label === 'Lab 会话') {
    const center = screen.getByRole('region', { name: '任务中心' });
    fireEvent.click(within(center).getByRole('tab', { name: '共享资料与会话' }));
    fireEvent.click(within(center).getByRole('button', { name: 'Lab 会话' }));
  }
}
async function tasks() { openProjectWorkbench('任务管理'); await screen.findByRole('heading', { name: '任务管理' }, { timeout: 5000 }); }

describe('task management inside the project workspace', () => {
  it('opens settings directly and preserves chat drafts and Ctrl-K when navigation is collapsed', async () => {
    await openWorkspace();
    const nav = navigation(); expect(nav.getByRole('button', { name: '项目' })).toHaveAttribute('aria-expanded', 'true');
    expect(nav.getByRole('button', { name: '设置' })).not.toHaveAttribute('aria-expanded');
    expect(nav.queryByRole('button', { name: '任务管理' })).not.toBeInTheDocument(); expect(nav.queryByRole('button', { name: '管理渠道' })).not.toBeInTheDocument();
    const draft = screen.getByLabelText('发送给主控的消息'); fireEvent.change(draft, { target: { value: '收起目录也保留这条草稿' } });
    fireEvent.click(nav.getByRole('button', { name: '收起左侧栏' }));
    expect(nav.getByRole('button', { name: '展开左侧栏' })).toHaveAttribute('aria-expanded', 'false');
    expect(draft).toBeVisible(); expect(draft).toHaveValue('收起目录也保留这条草稿');
    draft.focus(); fireEvent.keyDown(draft, { key: 'k', ctrlKey: true });
    const dialog = await screen.findByRole('dialog', { name: '搜索与快速打开' });
    const search = within(dialog).getByRole('combobox', { name: '搜索内容或操作' }); expect(search).toHaveFocus();
    fireEvent.keyDown(search, { key: 'Escape' }); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(draft).toHaveValue('收起目录也保留这条草稿'); expect(nav.getByRole('button', { name: '展开左侧栏' })).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(nav.getByRole('button', { name: '展开左侧栏' })); expect(nav.getByRole('button', { name: '方法探索' })).toBeVisible();
  });
  it('retains the project directory, one main landmark and the chat draft across real task views', async () => {
    await openWorkspace();
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '方法探索自己的草稿' } });
    await tasks();
    expect(navigation().getByRole('button', { name: '研究项目' })).toBeVisible();
    expect(navigation().getByRole('button', { name: '方法探索' })).toBeVisible();
    expect(screen.getAllByRole('main')).toHaveLength(1);
    expect(screen.queryByRole('navigation', { name: '任务视图' })).not.toBeInTheDocument();
    const center = screen.getByRole('region', { name: '任务中心' });
    fireEvent.click(within(center).getByRole('tab', { name: '共享资料与会话' }));
    fireEvent.click(within(center).getByRole('button', { name: 'Lab 会话' }));
    expect(await screen.findByText('还没有 Lab 会话')).toBeVisible();
    await waitFor(() => expect(navigation().getByRole('button', { name: '方法探索' })).toBeEnabled());
    fireEvent.click(within(center).getByRole('button', { name: '返回对话' }));
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('方法探索自己的草稿');
    await waitFor(() => expect(screen.getByLabelText('发送给主控的消息')).toHaveFocus());
  });
  it('keeps a task editor and uncertain command in their owner until the original request is resolved', async () => {
    const b = await openWorkspace(); await tasks();
    const saved = task(); const create = vi.spyOn(ApiClient.prototype, 'create').mockRejectedValueOnce(new ApiError('network_error', '保存结果未知')).mockResolvedValueOnce({ command_id: 'receipt', committed_version: '1', task: saved });
    fireEvent.click(screen.getByRole('button', { name: '新建任务' }));
    expect(navigation().getByRole('button', { name: '方法探索' })).toBeDisabled();
    expect(navigation().getByRole('button', { name: '设置' })).toBeDisabled();
    for (const button of screen.getAllByRole('button', { name: '返回对话' })) expect(button).toBeDisabled();
    expect(requestNavigation(CHANNEL_SETTINGS)).toBe(false);
    fireEvent.change(screen.getByLabelText(/^目标/), { target: { value: requirements.goal } });
    fireEvent.change(screen.getByLabelText(/^工作范围/), { target: { value: requirements.work_scope } });
    fireEvent.change(screen.getByLabelText(/^交付内容/), { target: { value: '报告' } });
    fireEvent.change(screen.getByLabelText(/^完成标准/), { target: { value: '可核对' } });
    fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    await screen.findByText(/保存结果未知/);
    expect(navigation().getByRole('button', { name: '设置' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '刷新工作区' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '重试原请求' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(create.mock.calls[1][0]).toEqual(create.mock.calls[0][0]);
    await waitFor(() => expect(navigation().getByRole('button', { name: '设置' })).toBeEnabled()); expect(navigation().getByRole('button', { name: '方法探索' })).toBeEnabled();
    expect(b.transport.mock.calls.some(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST')).toBe(false);
  });
  it('uses visible task summaries to filter and sort, without creating execution requests', async () => {
    const records = [task({ id: 'a-done', status: 'completed' }), task({ id: 'z-review', status: 'awaiting_review' }), task({ id: 'm-planned', status: 'pending_execution' })];
    const b = await openWorkspace(records); await tasks();
    const list = screen.getByRole('region', { name: '任务管理' });
    const views = within(list).getByRole('group', { name: '已载入任务概况' });
    expect(within(views).getByRole('button', { name: /^全部\s*3$/ })).toBeVisible();
    fireEvent.click(within(views).getByRole('button', { name: /^需处理\s*1$/ }));
    expect(within(list).getAllByRole('button', { name: new RegExp(requirements.goal) })).toHaveLength(1);
    fireEvent.click(within(views).getByRole('button', { name: /^已完成\s*1$/ }));
    expect(within(list).getAllByRole('button', { name: new RegExp(requirements.goal) })).toHaveLength(1);
    expect(within(list).getByRole('button', { name: new RegExp(requirements.goal) })).toHaveTextContent('已完成');
    expect(within(list).queryByLabelText('按任务状态筛选')).not.toBeInTheDocument(); fireEvent.click(within(list).getByRole('button', { name: '筛选与排序' }));
    fireEvent.change(within(list).getByLabelText('按任务状态筛选'), { target: { value: 'pending_execution' } });
    expect(within(list).getByRole('button', { name: new RegExp(requirements.goal) })).toHaveTextContent('待执行');
    fireEvent.change(within(list).getByLabelText('任务排序'), { target: { value: 'name' } });
    expect(within(list).getByLabelText('任务排序')).toHaveValue('name');
    fireEvent.click(within(list).getByRole('button', { name: '筛选与排序' })); expect(within(list).queryByLabelText('任务排序')).not.toBeInTheDocument();
    expect(within(list).getByText('待执行 · 按名称排序')).toBeVisible(); expect(within(list).getByRole('button', { name: new RegExp(requirements.goal) })).toHaveTextContent('待执行');
    fireEvent.click(within(list).getByRole('button', { name: '筛选与排序' })); expect(within(list).getByLabelText('任务排序')).toHaveValue('name'); expect(within(list).getByLabelText('按任务状态筛选')).toHaveValue('pending_execution');
    expect(b.transport.mock.calls.filter(([, init]) => init?.method === 'POST')).toHaveLength(1);
  });
});
