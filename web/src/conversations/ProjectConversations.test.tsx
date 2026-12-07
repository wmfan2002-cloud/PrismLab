import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { ApiClient, ApiError, saveToken } from '../api';
import { project } from '../test/chatFixtures';
import { feedMessage, feedResponse } from '../test/feedFixtures';
import { error, json } from '../test/fixtures';
import type { ProjectSnapshot } from '../chat/types';
import { openChatTools } from '../test/navigation';

beforeAll(async () => {
  if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
  if (!HTMLElement.prototype.scrollTo) HTMLElement.prototype.scrollTo = () => {};
  await Promise.all([import('../task-center/TaskCenterWorkspace'), import('../TaskWorkbench'), import('../monitor/MonitorWorkspace')]);
});
beforeEach(() => { window.localStorage.clear(); });

function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

function backend() {
  const teams: Record<string, ProjectSnapshot> = Object.fromEntries(['default', 'beta'].map((id, index) => [id, project({
    project_id: 'p', name: '研究项目', conversation_id: id, conversation_name: index ? '论文修订' : '方法探索', default_conversation_id: 'default', conversation_count: 2,
    coordinator: { instance_id: 'same-instance', session_id: `session-${id}` }, mode: 'automatic', available_actions: ['send', 'pause', 'stop', 'authorize'],
    authorization: { native_config: true, model_calls: true, used_turns: index + 1, max_turns: 10 },
  })]));
  const texts: Record<string, string[]> = { default: ['方法探索的原始记录'], beta: ['论文修订的原始记录'] };
  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const url = new URL(String(input), 'http://localhost'); const path = url.pathname; const method = init?.method ?? 'GET';
    if (path === '/api/v1/service') return json({ service_id: 'boot', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    if (path === '/api/v1/projects') return json({ items: [teams.default] });
    if (path === '/api/v1/projects/p/open') return json(teams.default);
    if (path === '/api/v1/projects/p/conversations' && method === 'GET') return json({ items: Object.values(teams).map(team => ({ project_id: 'p', conversation_id: team.conversation_id, name: team.conversation_name, workspace: team.workspace, status: team.status, open: true })) });
    if (path === '/api/v1/projects/p/team-overview') return json({ project_id: 'p', items: Object.values(teams).map(team => ({ project_id: 'p', conversation_id: team.conversation_id, name: team.conversation_name, workspace: team.workspace, status: team.status, open: true, detail: null })) });
    if (path === '/api/v1/projects/p/published-materials') return json({ items: [] });
    const match = path.match(/^\/api\/v1\/projects\/p\/conversations\/([^/]+)(.*)$/);
    if (!match) return error('not_found', 404);
    const [, id, suffix] = match; const team = teams[id]; if (!team) return error('not_found', 404);
    if (suffix === '' || suffix === '/open') return json(team);
    if (suffix === '/instances') return json({ items: [{ instance_id: 'same-instance', version: '1', label: id === 'default' ? '方法助手' : '写作助手', runtime: 'codex', model: null, availability: 'available', roles: ['coordinator', 'executor'], detail: null }] });
    if (suffix === '/tasks' || suffix === '/task-records' || suffix === '/sessions') return json({ items: [], next_after: null });
    if (suffix === '/feed') return json(feedResponse({ rev: String(texts[id].length), messages: texts[id].map((text, i) => feedMessage({ id: `same-message-${i}`, rev: String(i + 1), sequence: String(i + 1), text, instance_id: 'same-instance' })) }));
    if (suffix === '/messages' && method === 'POST') { texts[id].push(JSON.parse(String(init!.body)).text); team.version = String(BigInt(team.version) + 1n); return json(team); }
    if (suffix === '/control' && method === 'POST') { team.status = 'paused'; team.available_actions = ['resume', 'authorize']; team.version = String(BigInt(team.version) + 1n); return json(team); }
    return error('not_found', 404);
  });
  vi.stubGlobal('fetch', transport); saveToken('key'); render(<App/>);
  return { teams, texts, transport };
}
afterEach(() => { vi.unstubAllGlobals(); window.localStorage.clear(); });
async function enter() {
  await screen.findByRole('heading', { name: '方法探索' });
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toHaveAttribute('title', '方法助手 · Codex'));
}
async function openTaskManagement() {
  fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
  const palette = await screen.findByRole('dialog', { name: '搜索与快速打开' });
  fireEvent.click(within(palette).getByRole('option', { name: /任务管理/ }));
}
async function openMonitorWorkspace() {
  fireEvent.click(within(screen.getByRole('complementary', { name: '主导航' })).getByRole('button', { name: /^任务中心/ }));
  const center = await screen.findByRole('region', { name: '任务中心' });
  fireEvent.click(within(center).getByRole('tab', { name: '监控与用量' }));
}
async function sidebarConversationButton(name: string) {
  const group = await screen.findByRole('group', { name: '研究项目 的对话' });
  return await within(group).findByRole('button', { name: new RegExp(`^(?!.*更多操作).*${name}`) });
}
async function switchTo(name: string) {
  fireEvent.click(await sidebarConversationButton(name));
  await screen.findByRole('heading', { name });
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toHaveAttribute('title', `${name === '论文修订' ? '写作助手' : '方法助手'} · Codex`));
}
describe('same Project independent team conversations', () => {
  it('keeps drafts, feed identities and messages bound to the selected team even when instance/message IDs match', async () => {
    const b = backend(); await enter(); expect(await screen.findByText('方法探索的原始记录')).toBeVisible();
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: 'A 的草稿' } });
    await switchTo('论文修订'); expect(await screen.findByText('论文修订的原始记录')).toBeVisible();
    expect(screen.queryByText('方法探索的原始记录')).not.toBeInTheDocument(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('');
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: 'B 的草稿' } });
    await switchTo('方法探索'); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('A 的草稿');
    await switchTo('论文修订'); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('B 的草稿');
    fireEvent.click(screen.getByLabelText('发送消息')); await waitFor(() => expect(b.texts.beta).toContain('B 的草稿'));
    expect(b.texts.default).not.toContain('B 的草稿');
    expect(b.transport.mock.calls.filter(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST').map(([path]) => path)).toEqual(['/api/v1/projects/p/conversations/beta/messages']);
  }, 15000);
  it('protects a hidden conversation draft when native X opens and cancels the shared exit owner', async () => {
    const b = backend(); await enter();
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: 'A 隐藏但未保存的草稿' } });
    await switchTo('论文修订'); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('');
    const bridge = window.__PRISMLAB_DESKTOP_EXIT__!; const requestId = 'a'.repeat(32);
    await act(async () => { bridge.request({ version: 1, requestId, serviceId: 'boot', ownership: 'owned', serviceEnded: false }); });
    expect(screen.getAllByRole('dialog', { name: '关闭 PrismLab？' })).toHaveLength(1);
    expect(screen.getByRole('button', { name: '确认关闭' })).toBeEnabled();
    expect(screen.queryByRole('checkbox', { name: /丢弃未保存内容/ })).not.toBeInTheDocument();
    expect(bridge.status(requestId).disposition).toBe('presented');
    fireEvent.keyDown(document, { key: 'Escape' }); expect(bridge.status(requestId).disposition).toBe('cancelled');
    expect(screen.getByRole('heading', { name: '论文修订' })).toBeVisible();
    await switchTo('方法探索'); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('A 隐藏但未保存的草稿');
    expect(b.transport.mock.calls.filter(([path, init]) => init?.method === 'POST' && /\/service\/shutdown|\/messages$|\/control$/.test(String(path)))).toHaveLength(0);
  }, 15000);
  it('pauses only the selected team and keeps task-management requests in that scope', async () => {
    const b = backend(); await enter(); await switchTo('论文修订');
    openChatTools();
    fireEvent.click(screen.getByRole('button', { name: '暂停此对话' })); await waitFor(() => expect(b.teams.beta.status).toBe('paused'));
    expect(b.teams.default.status).toBe('idle');
    await openTaskManagement();
    expect(await screen.findByRole('heading', { name: '任务管理' })).toBeVisible();
    expect(b.transport.mock.calls.some(([path]) => String(path).includes('/conversations/beta/task-records'))).toBe(true);
    expect(b.transport.mock.calls.some(([path]) => String(path) === '/api/v1/projects/p/task-records?limit=50')).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '查看任务归属说明' }));
    expect(await screen.findByText('任务与运行属于当前对话；同项目共享目录。')).toBeVisible();
  });
  it('offers a Project overview of independent work lines without reading another team’s private feed', async () => {
    const b = backend(); await enter(); await openMonitorWorkspace();
    const dialog = await screen.findByRole('region', { name: '监控工作台' });
    expect(await within(dialog).findByRole('article', { name: '论文修订' })).toBeVisible();
    expect(b.transport.mock.calls.some(([path]) => String(path).includes('/conversations/beta/feed'))).toBe(false);
    fireEvent.click(within(dialog).getByRole('button', { name: /论文修订/ }));
    await screen.findByRole('heading', { name: '论文修订' });
  });
  it.each(['侧栏', '监控工作台'])('freezes the current team while %s opens another conversation and keeps its draft', async source => {
    const b = backend(); await enter();
    const draft = screen.getByLabelText('发送给主控的消息');
    fireEvent.change(draft, { target: { value: '方法探索的未发草稿' } });
    const send = screen.getByLabelText('发送消息');
    const tools = screen.getByRole('button', { name: '对话工具' });
    const pending = deferred<ProjectSnapshot>(); vi.spyOn(ApiClient.prototype, 'openConversation').mockReturnValueOnce(pending.promise);
    if (source === '侧栏') {
      fireEvent.click(await sidebarConversationButton('论文修订'));
    } else {
      await openMonitorWorkspace();
      const dialog = await screen.findByRole('region', { name: '监控工作台' }); fireEvent.click(await within(dialog).findByRole('button', { name: /论文修订/ }));
    }
    expect(send).toBeDisabled(); expect(tools).toBeDisabled();
    expect(draft.closest('.preserved-chat')).toHaveAttribute('inert');
    fireEvent.click(send); fireEvent.keyDown(draft, { key: 'Enter' }); fireEvent.click(tools);
    expect(b.transport.mock.calls.some(([path, init]) => /\/(messages|control)$/.test(String(path)) && init?.method === 'POST')).toBe(false);
    expect(screen.queryByRole('dialog', { name: '团队与模式' })).not.toBeInTheDocument();
    await act(async () => pending.resolve(b.teams.beta)); await screen.findByRole('heading', { name: '论文修订' });
    await switchTo('方法探索'); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('方法探索的未发草稿');
  });
  it('retains an uncertain team command and its exact retry before allowing a conversation switch', async () => {
    const b = backend(); await enter();
    const original = ApiClient.prototype.sendMessage;
    const send = vi.spyOn(ApiClient.prototype, 'sendMessage').mockRejectedValueOnce(new ApiError('network_error', '发送结果未知')).mockImplementation(original);
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '只提交一次' } }); fireEvent.click(screen.getByLabelText('发送消息'));
    await screen.findByText('发送结果未知');
    fireEvent.click(await screen.findByRole('button', { name: '重新检查' }));
    await waitFor(() => expect(screen.queryByText(/本地服务连接中断/)).not.toBeInTheDocument());
    const target = await sidebarConversationButton('论文修订');
    expect(target).toBeDisabled(); expect(within(screen.getByRole('complementary', { name: '主导航' })).getByRole('button', { name: '资源库' })).toBeDisabled();
    fireEvent.click(target); expect(b.transport.mock.calls.some(([path]) => String(path).endsWith('/beta/open'))).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send.mock.calls[1]).toEqual(send.mock.calls[0]); await waitFor(() => expect(target).toBeEnabled());
    await switchTo('论文修订'); expect(b.texts.default.filter(text => text === '只提交一次')).toHaveLength(1);
  });
});
