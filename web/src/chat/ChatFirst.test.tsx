import { useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { ApiClient, saveToken } from '../api';
import { chatBackend, project } from '../test/chatFixtures';
import { material } from '../test/materialFixtures';
import { chooseContext, clickChatTool, openChatTools } from '../test/navigation';
import { ChatLayout, type WorkspaceView } from './ChatLayout';

afterEach(() => { vi.unstubAllGlobals(); window.localStorage.clear(); });
function Layout({ stop }: { stop: () => void }) {
  const [open, setOpen] = useState(false); const [side, setSide] = useState<'collaboration' | 'material'>('collaboration');
  const [view, setView] = useState<WorkspaceView>('tasks');
  return <ChatLayout title="方法讨论" conversation={<p>已保存消息</p>} composer={<textarea aria-label="普通草稿" defaultValue="保留草稿"/>}
    collaboration={<><h3 data-attention-heading tabIndex={-1}>待处理事项</h3><button>核对答复</button></>} team={<p>当前团队</p>}
    material={<div className="material-dock-reading" tabIndex={0}>固定 v2</div>} executionControls={<div className="conversation-controls"><button onClick={stop}>停止此对话</button></div>}
    collaborationOpen={open} onToggleCollaboration={() => setOpen(value => !value)} sideView={side} onSideView={setSide} workspaceView={view} onWorkspaceView={setView}
    pendingLabel="待处理 1" onShowPending={() => { setOpen(true); setSide('collaboration'); setView('tasks'); }}/>;
}

describe('chat-first working surface', () => {
  it('keeps version-tab focus across keyboard switches and hands off after the last tab closes', async () => {
    chatBackend();
    const old = material({ latest_version: '2' }); const latest = material({ version: '2', latest_version: '2' });
    vi.spyOn(ApiClient.prototype, 'materials').mockResolvedValue({ items: [latest], total: 1, next_after: null });
    vi.spyOn(ApiClient.prototype, 'material').mockImplementation(async (_project, _id, version) => version === '1' ? old : latest);
    vi.spyOn(ApiClient.prototype, 'materialVersions').mockResolvedValue({ items: [latest, old], total: 2, next_after: null });
    saveToken('key'); render(<App/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '先比较两个版本' } });
    clickChatTool('资料与成果');
    let dialog = await screen.findByRole('dialog', { name: '资料与成果' });
    fireEvent.click(await within(dialog).findByRole('button', { name: /研究问题与验证计划/ }));
    await waitFor(() => expect(within(dialog).getByRole('button', { name: '固定在聊天旁' })).toBeEnabled());
    fireEvent.click(within(dialog).getByRole('button', { name: '固定在聊天旁' }));
    await waitFor(() => expect(screen.getByRole('region', { name: '固定资料阅读区' })).toHaveFocus());
    fireEvent.click(screen.getByRole('button', { name: '查看完整资料' }));
    dialog = await screen.findByRole('dialog', { name: '资料与成果' });
    fireEvent.click(await within(dialog).findByRole('tab', { name: '版本与来源' }));
    fireEvent.click(await within(dialog).findByRole('button', { name: /^v1 / }));
    await waitFor(() => expect(within(dialog).getByRole('button', { name: '固定在聊天旁' })).toBeEnabled());
    fireEvent.click(within(dialog).getByRole('button', { name: '固定在聊天旁' }));
    const first = await screen.findByRole('tab', { name: /v2$/ }); const second = screen.getByRole('tab', { name: /v1$/ });
    const latestVersion = await screen.findByRole('button', { name: '查看当前 v2' }); latestVersion.focus(); fireEvent.click(latestVersion);
    await waitFor(() => expect(first).toHaveAttribute('aria-selected', 'true')); expect(screen.getByRole('region', { name: '固定资料阅读区' })).toHaveFocus();
    second.focus(); fireEvent.keyDown(second, { key: 'ArrowLeft' });
    await waitFor(() => expect(first).toHaveAttribute('aria-selected', 'true')); expect(first).toHaveFocus();
    fireEvent.keyDown(first, { key: 'End' }); expect(second).toHaveAttribute('aria-selected', 'true'); expect(second).toHaveFocus();
    fireEvent.click(screen.getByRole('button', { name: '关闭研究问题与验证计划 v1' })); expect(first).toHaveFocus();
    fireEvent.click(screen.getByRole('button', { name: '关闭研究问题与验证计划 v2' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: '固定资料阅读区' })).not.toBeInTheDocument());
    expect(screen.getByRole('heading', { name: '本对话资料' })).toHaveFocus(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('先比较两个版本');
  }, 15_000);
  it('fills an editable draft from a lightweight example and keeps first-use setup actionable', async () => {
    const b = chatBackend(); saveToken('key'); render(<App/>);
    const callout = (await screen.findByText('设置主控后即可开始对话。')).closest('.callout') as HTMLElement;
    const start = within(callout).getByRole('button', { name: '设置主控' }); await waitFor(() => expect(start).toBeEnabled());
    expect(screen.getByRole('button', { name: '直接安排任务' })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: '比较技术路线' })); const draft = screen.getByLabelText('发送给主控的消息');
    expect(draft).toHaveValue('请比较可行的技术路线，给出推荐与依据，并制定实现和实验计划。'); expect(draft).toHaveFocus(); expect(screen.getByLabelText('发送消息')).toBeDisabled();
    fireEvent.click(start); expect(await screen.findByRole('dialog', { name: '开始对话' })).toBeVisible();
    expect(b.transport.mock.calls.some(([path, init]) => /\/(messages|authorize|dispatch)$/.test(String(path)) && init?.method === 'POST')).toBe(false);
  });

  it('omits empty authority and duplicate task headings while keeping authorization reachable', async () => {
    const b = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null } })); saveToken('key'); render(<App/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled()); chooseContext('任务');
    const sidebar = screen.getByRole('complementary', { name: '任务与执行者' }); expect(within(sidebar).getByRole('heading', { name: '任务' })).toBeVisible();
    expect(within(sidebar).queryByRole('heading', { name: /^任务与运行/ })).not.toBeInTheDocument(); expect(within(sidebar).queryByText('模型轮次 0 / 0')).not.toBeInTheDocument();
    expect(within(sidebar).getByRole('button', { name: '任务管理' })).toBeEnabled();
    expect(within(screen.getByRole('region', { name: '开始前需处理' })).getByRole('button', { name: '用量设置' })).toBeEnabled();
    openChatTools();
    const toolsMenu = screen.getByRole('button', { name: '对话工具' }).closest('.navigation-menu') as HTMLElement;
    fireEvent.click(within(toolsMenu).getByRole('button', { name: '用量设置' }));
    expect(await within(sidebar).findByRole('button', { name: '保存对话设置' })).toBeVisible();
    expect(b.state.project.authorization).toEqual({ native_config: false, model_calls: false, max_turns: 0, used_turns: 0 });
  });

  it('keeps non-default turn usage and its original authorization action visible', async () => {
    const b = chatBackend(project({ authorization: { native_config: false, model_calls: false, max_turns: 6, used_turns: 2 } })); saveToken('key'); render(<App/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled()); chooseContext('任务');
    const sidebar = screen.getByRole('complementary', { name: '任务与执行者' }); expect(within(sidebar).getByText('2 / 6 轮')).toBeVisible();
    fireEvent.click(within(sidebar).getByRole('button', { name: '用量设置' })); expect(await within(sidebar).findByRole('button', { name: '保存对话设置' })).toBeVisible();
    expect(screen.getByLabelText('轮次上限')).toHaveValue(6); expect(b.state.project.authorization.used_turns).toBe(2);
  });

  it.each([false, true])('starts without tasks and keeps idle pause in More (narrow: %s)', async narrow => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: narrow, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    const b = chatBackend(project({ available_actions: ['pause'] })); saveToken('key'); render(<App/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
    expect(screen.queryByRole('complementary', { name: '任务与执行者' })).not.toBeInTheDocument();
    expect(screen.queryByLabelText('对话执行控制')).not.toBeInTheDocument();
    clickChatTool('暂停项目推进');
    await waitFor(() => expect(screen.getByRole('button', { name: '继续对话' })).toBeEnabled());
    expect(b.state.project.status).toBe('paused'); expect(screen.getByLabelText('发送给主控的消息')).toBeVisible();
  });

  it.each([{ scroll: 480, top: -380, expected: 0 }, { scroll: 90, top: 520, expected: 502 }])('scrolls to the actionable heading after the full plan ($expected)', async ({ scroll, top, expected }) => {
    render(<Layout stop={vi.fn()}/>); chooseContext('任务');
    const content = screen.getByRole('complementary', { name: '协作与固定资料' }).querySelector<HTMLElement>('.collaboration-content')!;
    const heading = screen.getByRole('heading', { name: '待处理事项' });
    vi.spyOn(content, 'getBoundingClientRect').mockReturnValue({ top: 100 } as DOMRect);
    vi.spyOn(heading, 'getBoundingClientRect').mockReturnValue({ top } as DOMRect);
    content.scrollTop = scroll;
    fireEvent.click(screen.getByRole('button', { name: '查看待处理事项' }));
    await waitFor(() => expect(screen.getByRole('heading', { name: '待处理事项' })).toHaveFocus());
    expect(content.scrollTop).toBe(expected); expect(screen.getByLabelText('普通草稿')).toHaveValue('保留草稿');
  });

  it('restores the desktop menu opener after closing the only sidebar close control', async () => {
    render(<Layout stop={vi.fn()}/>); chooseContext('任务');
    const close = screen.getByRole('button', { name: '关闭右栏' }); close.focus(); fireEvent.click(close);
    await waitFor(() => expect(screen.getByRole('button', { name: '打开右栏' })).toHaveFocus());
    expect(screen.queryByRole('complementary', { name: '协作与固定资料' })).not.toBeInTheDocument();
  });

  it.each([false, true])('keeps one reachable stop control through tasks and exclusive reading (narrow: %s)', async narrow => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: narrow, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    const stop = vi.fn(); render(<Layout stop={stop}/>); chooseContext('任务');
    let action = screen.getByRole('button', { name: '停止此对话' });
    expect(action.closest('[hidden], [inert]')).toBeNull(); fireEvent.click(action); expect(stop).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '继续阅读' })); if (!narrow) fireEvent.click(screen.getByRole('button', { name: '放大阅读' }));
    action = screen.getByRole('button', { name: '停止此对话' });
    expect(screen.getAllByRole('button', { name: '停止此对话' })).toHaveLength(1);
    expect(action.closest('[hidden], [inert]')).toBeNull(); expect(screen.getByLabelText('普通草稿')).not.toBeVisible();
    action.focus(); fireEvent.click(action); expect(stop).toHaveBeenCalledTimes(2);
    if (narrow) { fireEvent.keyDown(action, { key: 'Tab' }); expect(screen.getByRole('button', { name: '返回对话' })).toHaveFocus(); }
    expect(screen.getByRole('button', { name: '查看待处理事项' }).closest('[hidden], [inert]')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '查看待处理事项' }));
    await waitFor(() => expect(screen.getByRole('heading', { name: '待处理事项' })).toHaveFocus());
    expect(screen.getByLabelText('普通草稿')).toHaveValue('保留草稿');
  });
});
