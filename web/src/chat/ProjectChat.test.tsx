import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { ApiClient, ApiError, saveToken } from '../api';
import { chatBackend, project, worker } from '../test/chatFixtures';
import { configuredRun, executionPreview } from '../test/customizationFixtures';
import { coordinatorPreview } from '../test/projectEntryFixtures';
import { requirements, task } from '../test/fixtures';
import { structuredGoal, structuredMessages, structuredRunId, structuredTaskId } from '../test/structuredMessages';
import { activity, feedMessage, runActivity, summaryLeak, summaryOnlyReport, summaryTurn, turnView } from '../test/feedFixtures';
import { coordinatorStatus, workerState } from './ProjectChat';
import type { FeedQuery, FeedResponse } from './feed/types';
import type { Message } from './types';
import { selectAgent } from '../test/agentSelect';
import { chooseContext, clickChatTool } from '../test/navigation';

beforeAll(async () => {
  await import('../task-center/TaskCenterWorkspace');
  await import('../TaskWorkbench');
});
beforeEach(() => {
  vi.spyOn(ApiClient.prototype, 'uiDrafts').mockImplementation(async function (this: ApiClient, id: string) {
    return { project_id: id, conversation_id: this.conversationId ?? 'default', items: [] };
  });
  vi.spyOn(ApiClient.prototype, 'saveUiDraft').mockImplementation(async function (this: ApiClient, id: string, body) {
    return { project_id: id, conversation_id: this.conversationId ?? 'default', draft: { kind: body.kind, key: body.key, version: String(Number(body.expected_version) + 1), write_id: body.write_id, value: body.value, updated_at_ms: '1' } };
  });
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });
function deferred<T>() {
  let resolve!: (value: T) => void; let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const feedCalls = (transport: ReturnType<typeof chatBackend>['transport']) => transport.mock.calls.map(([path]) => new URL(String(path), 'http://localhost')).filter(url => url.pathname.endsWith('/feed'));
function chooseAssistantButton() {
  return within(screen.getByLabelText('主控、模型与思考深度')).getByRole('button', { name: '选择主控' });
}
async function enter() {
  await screen.findByRole('heading', { name: '新对话' });
  await waitFor(() => expect(chooseAssistantButton()).toBeEnabled());
}
function mockConfiguredProfiles() {
  return vi.spyOn(ApiClient.prototype, 'nativeProfile').mockResolvedValue({
    configured: true,
    selection: { runtime: 'claude', source: { kind: 'direct_local' } },
    consent: { copy_configuration: false, copy_file_credentials: false },
    suggested_source: { source_root: 'D:\\native', global_config_file: null },
    capabilities: { automatic: true, fine: false, summary_only: false, reason: '当前实例未实现精细模式执行前阻断' },
  });
}
async function openTeamSetup() {
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
  clickChatTool('团队与模式');
  const summary = screen.queryByText('手动指定主控、成员与运行模式');
  if (summary && !(summary.parentElement as HTMLDetailsElement).open) fireEvent.click(summary);
  await screen.findByRole('combobox', { name: '主控' });
}
function openTaskManagementFromSidebar(projectName = '研究项目') {
  const nav = screen.getByRole('complementary', { name: '主导航' });
  fireEvent.click(within(nav).getByRole('button', { name: `${projectName}：项目操作` }));
  fireEvent.click(screen.getByRole('menuitem', { name: '打开任务中心' }));
}
async function configure() {
  await openTeamSetup();
  selectAgent('主控', 'claude-one');
  fireEvent.click(screen.getByRole('switch', { name: '启用协作助手 分析实例' }));
  const autoMode = screen.getByRole('radio', { name: /自动/ });
  await waitFor(() => expect(autoMode).toBeEnabled());
  fireEvent.click(autoMode);
  const save = screen.getByRole('button', { name: '保存协作选择' });
  await waitFor(() => expect(save).toBeEnabled());
  fireEvent.click(save);
  await waitFor(() => expect(screen.getAllByText('团队已保存').length).toBeGreaterThan(0));
  fireEvent.click(screen.getByRole('button', { name: '收起团队与模式' }));
}
async function authorize() {
  fireEvent.click(await screen.findByRole('button', { name: '用量设置' }));
  const config = await screen.findByRole('checkbox', { name: '使用已有配置' });
  const calls = screen.getByRole('checkbox', { name: '启用 Agent' });
  expect(config).not.toBeChecked(); expect(calls).not.toBeChecked(); fireEvent.click(config); fireEvent.click(calls);
  fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
  await waitFor(() => expect(screen.getByRole('button', { name: '保存对话设置' })).toBeDisabled());
  fireEvent.click(screen.getByRole('button', { name: '收起用量设置' }));
}

describe('project-first collaboration UI', () => {
  it('shows a failed runtime check as needing verification rather than not installed', async () => {
    const { state } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'lab-one' }, authorization: { native_config: true, model_calls: true, max_turns: 4, used_turns: 0 }, available_actions: ['authorize'] }));
    state.instances = state.instances.map(instance => instance.instance_id === 'claude-one' ? { ...instance, availability: 'needs_check', detail: '尚未取得可用性检查结果' } : instance);
    saveToken('key'); render(<App/>); await screen.findByRole('heading', { name: '审查实例' });
    const preparation = screen.getByRole('region', { name: '开始前需处理' });
    expect(within(preparation).getByRole('status')).toHaveTextContent('Claude Code 的启动状态待核对。');
    fireEvent.click(within(preparation).getByRole('button', { name: '查看说明' }));
    expect(within(preparation).getByText('尚未取得可用性检查结果')).toBeVisible();
    expect(screen.queryByText(/未安装/)).not.toBeInTheDocument(); expect(screen.getByLabelText('发送消息')).toBeDisabled();
  });
  it('blocks project resume during a pending handoff while keeping original handoff and session checks available', async () => {
    const preview = coordinatorPreview(); const { state, transport } = chatBackend(project({ status: 'paused', coordinator: { instance_id: 'claude-one', session_id: 'old-session' }, available_actions: ['resume'], handoff_pending: true, handoff_recovery: { command_id: 'pending-handoff', expected_version: preview.version, instance_id: preview.to!.instance_id, executor_ids: preview.executor_ids, mode: preview.mode, handoff: { expected_preview: preview, note: '' } }, recovery_items: [{ session_id: 'old-session', instance_id: 'claude-one', role: 'coordinator', task_id: null, run_id: null, revision: null, can_resume: false, can_end: true, can_start_new: false, reason: '请核对旧进程及副作用' }] }));
    saveToken('key'); render(<App/>); await screen.findByRole('button', { name: '打开右栏' }); chooseContext('任务'); await waitFor(() => expect(screen.getByRole('button', { name: /继续原已确认交接/ })).toBeEnabled()); const resume = screen.getByRole('button', { name: '继续对话' }); expect(resume).toBeDisabled(); expect(resume).toHaveAttribute('title', '主控交接未完成，请先恢复交接'); expect(screen.getByRole('button', { name: /主控原生会话待核对/ })).toBeEnabled(); fireEvent.click(resume); expect(transport.mock.calls.some(([path]) => String(path).endsWith('/control'))).toBe(false);
    state.project = { ...state.project, version: '2', handoff_pending: false, handoff_recovery: null, recovery_items: [] }; fireEvent(window, new Event('focus')); await waitFor(() => expect(screen.getByRole('button', { name: '继续对话' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '继续对话' })); await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/control') && JSON.parse(String(init?.body)).action === 'resume')).toBe(true));
  });
  it.each([true, false])('preserves draft while instances load without showing a disconnected error (coordinator selected: %s)', async selected => {
    const { state } = chatBackend(project({ name: 'workspace', project_id: 'peer-confirmed', coordinator: selected ? { instance_id: 'claude-one', session_id: 'lab-one' } : null }));
    const pending = deferred<Awaited<ReturnType<ApiClient['instances']>>>(); vi.spyOn(ApiClient.prototype, 'instances').mockReturnValueOnce(pending.promise);
    saveToken('key'); render(<App/>);
    expect(await screen.findByRole('heading', { name: '新对话' })).toBeVisible();
    expect(screen.queryByText(/连接中断|本地服务连接中断|连接密钥已失效/)).not.toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    if (selected) expect(chooseAssistantButton()).toHaveTextContent('正在载入…');
    expect(screen.getByLabelText('发送消息')).toBeDisabled();
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '载入期间的草稿' } });
    await act(async () => { pending.resolve({ items: state.instances }); });
    expect(await screen.findByRole('heading', { name: selected ? '审查实例' : '新对话' })).toBeVisible();
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('载入期间的草稿');
    if (!selected) expect(chooseAssistantButton()).toBeEnabled();
  });
  it('turns an initial read failure into the real connection error and recovers through the existing retry', async () => {
    chatBackend(); const pending = deferred<Awaited<ReturnType<ApiClient['instances']>>>(); vi.spyOn(ApiClient.prototype, 'instances').mockReturnValueOnce(pending.promise);
    saveToken('key'); render(<App/>); await screen.findByRole('heading', { name: '新对话' });
    await act(async () => { pending.reject(new ApiError('network_error', '实例读取失败')); });
    expect(await screen.findByText('读取最新状态失败，请重试。')).toBeVisible(); expect(screen.getByText('连接中断，草稿已保留。重连后再继续。')).toBeVisible();
    expect(chooseAssistantButton()).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await waitFor(() => expect(chooseAssistantButton()).toBeEnabled());
    expect(screen.queryByText(/读取最新状态失败/)).not.toBeInTheDocument();
  });
  it('offers a direct first-conversation entry when no instances are registered', async () => {
    const { state, transport } = chatBackend(); state.instances = []; saveToken('key'); render(<App/>); await enter();
    const noticeStart = screen.getAllByRole('button', { name: '设置主控' }).find(btn => !btn.closest('.composer-selectors'))!;
    fireEvent.click(noticeStart); const dialog = await screen.findByRole('dialog', { name: '开始对话' });
    // The listed catalog, with no runtime preselected.
    const ready = await within(dialog).findByRole('radiogroup', { name: '本机已就绪' });
    expect(within(ready).getByRole('radio', { name: /^Codex CLI/ })).toBeEnabled();
    expect(within(ready).getByRole('radio', { name: /^Claude Code/ })).toBeEnabled();
    expect(within(ready).getAllByRole('radio').every(item => item.getAttribute('aria-checked') === 'false')).toBe(true);
    expect(within(dialog).getByRole('button', { name: '开始对话' })).toBeDisabled();
    expect(transport.mock.calls.filter(([path, init]) => init?.method !== 'GET' && !String(path).endsWith('/login-status')).map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
    fireEvent.click(within(dialog).getByRole('button', { name: '取消' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('allows an explicit no-coordinator executor setup and provides the direct task-management path', async () => {
    mockConfiguredProfiles();
    const { state, transport } = chatBackend(); saveToken('key'); render(<App/>); await enter(); await openTeamSetup();
    expect(screen.getByRole('combobox', { name: '主控' })).toHaveTextContent('不设主控');
    fireEvent.click(screen.getByRole('switch', { name: '启用协作助手 分析实例' }));
    const autoMode = screen.getByRole('radio', { name: /自动/ }); await waitFor(() => expect(autoMode).toBeEnabled());
    fireEvent.click(autoMode);
    const save = screen.getByRole('button', { name: '保存协作选择' }); await waitFor(() => expect(save).toBeEnabled());
    fireEvent.click(save);
    await waitFor(() => expect(state.project.executor_ids).toEqual(['codex-one']));
    expect(state.project.coordinator).toBeNull(); expect(transport.mock.calls.some(([path]) => String(path).endsWith('/authorize'))).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '直接安排任务' })); expect(await screen.findByRole('heading', { name: '任务管理', level: 1 }, { timeout: 5000 })).toBeInTheDocument();
  });
  it('shows the main chat first on narrow screens and opens collaboration only on request', async () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    chatBackend(); saveToken('key'); render(<App/>); await enter();
    expect(screen.queryByRole('complementary', { name: '任务与执行者' })).not.toBeInTheDocument(); expect(screen.getByLabelText('发送给主控的消息')).toBeVisible();
    chooseContext('任务'); expect(screen.getByRole('complementary', { name: '任务与执行者' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '关闭右栏' })); expect(screen.queryByRole('complementary', { name: '任务与执行者' })).not.toBeInTheDocument();
  });
  it('uses one concise recovery notice on narrow screens and moves authorization details into the dialog', async () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    const reason = '上次输入的处理结果未知。确认原进程已停止并核对副作用后，可恢复登记原会话；旧输入不会重发。';
    const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'lab-original' }, recovery: { session_id: 'lab-original', reason, available: true } }));
    state.messages = [{ id: 'visible-message', sequence: '1', author: 'coordinator', instance_id: 'claude-one', task_id: null, run_id: null, kind: 'text', text: '前一轮已有消息仍可阅读。', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: null }];
    saveToken('key'); render(<App/>); await waitFor(() => expect(screen.getByRole('button', { name: '详情' })).toBeEnabled());
    expect(await screen.findByText('前一轮已有消息仍可阅读。')).toBeVisible(); expect(screen.queryByText(reason)).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '用量设置' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '一键恢复并继续' })).toBeDisabled();
    expect(screen.getByText('主控会话待核对，请先查看恢复要求。')).toHaveClass('sr-only'); fireEvent.click(screen.getByRole('button', { name: '详情' }));
    const dialog = await screen.findByRole('dialog', { name: '恢复主控原生会话' });
    expect(within(dialog).getByText(reason)).toBeVisible(); expect(within(dialog).getByRole('button', { name: '恢复并继续' })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '用量设置' }));
    expect((await screen.findAllByRole('heading', { name: '用量设置', level: 2 }))[0]).toBeVisible(); expect(screen.queryByRole('dialog', { name: '恢复主控原生会话' })).not.toBeInTheDocument();
    expect(transport.mock.calls.filter(([, init]) => init?.method !== 'GET').map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
  });
  it('requires a connection token and recovers from an expired token without discarding the selected project', async () => {
    const { state, transport } = chatBackend(); render(<App/>);
    expect(screen.getByRole('heading', { name: '连接你的工作区' })).toBeVisible(); expect(transport).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'first' } }); fireEvent.click(screen.getByRole('button', { name: '连接工作区' })); await enter();
    state.unauthorized = true; fireEvent(window, new Event('focus')); fireEvent.click(await screen.findByRole('button', { name: '重新连接' }));
    expect(await screen.findByRole('dialog', { name: '重新连接本地服务' })).toBeVisible();
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'second' } }); state.unauthorized = false; fireEvent.click(screen.getByRole('button', { name: '连接工作区' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(screen.getByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).toBeVisible();
    expect(transport.mock.calls.at(-1)?.[1]?.headers).toMatchObject({ Authorization: 'Bearer second' });
  });
  it('opens a project cleanly and never starts an Agent on GET or open', async () => {
    const { transport } = chatBackend(); saveToken('key'); render(<App/>);
    await enter(); expect(screen.getByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).toBeVisible();
    expect(transport.mock.calls.filter(([, init]) => init?.method !== 'GET').map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
    expect(screen.getByLabelText('发送消息')).toBeDisabled();
    expect(screen.queryByLabelText('主控原生会话恢复')).not.toBeInTheDocument();
    fireEvent.click(within(screen.getByRole('complementary', { name: '主导航' })).getByRole('button', { name: '返回项目入口' }));
    expect(await screen.findByRole('heading', { name: '项目' })).toBeVisible();
  });
  it('recovers an actual registered coordinator session without replaying unknown messages or discarding the draft', async () => {
    const { state, transport } = chatBackend(project({ status: 'paused', coordinator: { instance_id: 'claude-one', session_id: 'lab-original' }, mode: 'automatic', authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 2 }, available_actions: ['recover', 'authorize'], recovery: { session_id: 'lab-original', reason: '主控输入写入结果未知，请先核对。', available: true } }));
    state.instances = state.instances.map(instance => ({ ...instance, availability: 'available' })); state.messages = [{ id: 'unknown-input', sequence: '1', author: 'user', instance_id: null, task_id: null, run_id: null, kind: 'text', text: '上次投递结果未知的输入', delivery: 'reconcile', delivery_applicable: true, recipient: null, turn_id: null }];
    saveToken('key'); render(<App/>); await waitFor(() => expect(screen.getByRole('button', { name: '详情' })).toBeEnabled());
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '留待恢复后的新草稿' } }); fireEvent.click(screen.getByRole('button', { name: '详情' }));
    expect(screen.getByRole('dialog', { name: '恢复主控原生会话' })).toBeVisible(); expect(within(screen.getByRole('complementary', { name: '主导航' })).getByRole('button', { name: '返回项目入口' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '恢复并继续' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(screen.queryByLabelText('主控原生会话恢复')).not.toBeInTheDocument(); expect(screen.getByText('投递待核对')).toBeVisible(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('留待恢复后的新草稿');
    const recovery = transport.mock.calls.find(([path]) => String(path).endsWith('/recovery'))!; expect(JSON.parse(String(recovery[1]?.body))).toMatchObject({ session_id: 'lab-original', confirm_process_stopped: true, acknowledge_uncertain_effects: true });
    expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST')).toBe(false); expect(state.project.coordinator?.session_id).toBe('lab-original');
  });
  it('selects either runtime, obtains explicit authorization, sends a real command and controls only the requested action', async () => {
    mockConfiguredProfiles();
    const { transport, state } = chatBackend(); saveToken('key'); render(<App/>); await enter(); await configure();
    expect(state.project.coordinator?.instance_id).toBe('claude-one'); expect(state.project.executor_ids).toEqual(['codex-one']);
    expect(state.project.authorization.model_calls).toBe(false); await authorize();
    const authorization = transport.mock.calls.find(([path]) => String(path).endsWith('/authorize'))!; expect(JSON.parse(String(authorization[1]?.body))).toMatchObject({ allow_native_config: true, allow_model_calls: true, max_turns: 0 });
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '请分析方法并让执行者核查证据' } }); fireEvent.click(screen.getByLabelText('发送消息'));
    const sentText = await within(screen.getByLabelText('主对话消息')).findByText('请分析方法并让执行者核查证据'); expect(sentText).toBeVisible(); expect(sentText.closest('article')).toHaveAttribute('data-delivery-status', '已保存 · 待投递'); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('');
    fireEvent.click(screen.getByLabelText('停止项目助手本轮')); await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/control') && JSON.parse(String(init?.body)).action === 'stop')).toBe(true));
    expect(screen.queryByText('进程已停止')).not.toBeInTheDocument(); clickChatTool('暂停项目推进'); expect(await screen.findByRole('button', { name: '继续对话' })).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '继续对话' }));
    await waitFor(() => expect(state.project.status).toBe('idle'));
  });
  it('registers a real directory and opens it with a distinct idempotent command', async () => {
    const { state, transport } = chatBackend(); state.projects = []; saveToken('key'); render(<App/>); await screen.findByRole('heading', { name: '项目' });
    // Native picker support is an asynchronous read; wait for the unsupported-service manual fallback.
    fireEvent.change(await screen.findByLabelText('已有目录路径'), { target: { value: 'D:\\new-research' } }); fireEvent.click(screen.getByRole('button', { name: '打开项目' }));
    await screen.findByRole('heading', { name: '新对话' });
    const mutations = transport.mock.calls.filter(([, init]) => init?.method === 'POST'); expect(mutations).toHaveLength(2);
    expect(JSON.parse(String(mutations[0][1]?.body))).toMatchObject({ workspace: 'D:\\new-research', name: 'new-research' });
    expect(mutations[1][0]).toBe('/api/v1/projects/new-project/open'); expect(JSON.parse(String(mutations[0][1]?.body)).command_id).not.toBe(JSON.parse(String(mutations[1][1]?.body)).command_id);
  });
  it('switches projects without issuing stop and preserves drafts per project', async () => {
    const { state, transport } = chatBackend(); state.projects.push(project({ project_id: 'second', name: '第二项目', workspace: 'D:\\second' })); saveToken('key'); render(<App/>); await enter();
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '第一项目草稿' } });
    fireEvent.click(screen.getByLabelText('展开导航')); fireEvent.click(screen.getAllByLabelText('收起导航')[0]);
    const nav = screen.getByRole('complementary', { name: '主导航' });
    fireEvent.click(within(nav).getByRole('button', { name: '第二项目' }));
    await waitFor(() => expect(within(nav).getByRole('button', { name: '第二项目' }).closest('.wts-project-row')).toHaveAttribute('data-active', 'true'));
    await screen.findByRole('heading', { name: '告诉我目标，剩下的交给团队。' }); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('');
    fireEvent.click(within(nav).getByRole('button', { name: '研究项目' }));
    // The sidebar switches in place: the second chat stays until the open command returns.
    await waitFor(() => expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('第一项目草稿')); expect(transport.mock.calls.some(([path]) => String(path).endsWith('/control'))).toBe(false);
  });
  it('shares a token renewed in task management with the parent chat', async () => {
    const { state, transport } = chatBackend(); saveToken('old-key'); render(<App/>); await enter();
    openTaskManagementFromSidebar(); await screen.findByRole('heading', { name: '任务管理', level: 1 });
    state.unauthorized = true; fireEvent(window, new Event('focus'));
    fireEvent.click(await screen.findByRole('button', { name: /重新连接/ })); fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new-key' } }); state.unauthorized = false;
    fireEvent.click(screen.getByRole('button', { name: '连接工作区' })); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    await waitFor(() => expect(within(screen.getByRole('region', { name: '任务中心' })).getByRole('button', { name: '返回对话' })).toBeEnabled());
    const before = transport.mock.calls.length; fireEvent.click(within(screen.getByRole('region', { name: '任务中心' })).getByRole('button', { name: '返回对话' })); await screen.findByRole('heading', { name: '新对话' });
    expect(transport.mock.calls.slice(before).every(([, init]) => (init?.headers as Record<string, string>).Authorization === 'Bearer new-key')).toBe(true);
    expect(screen.queryByRole('dialog', { name: '重新连接本地服务' })).not.toBeInTheDocument();
  });
  it('stops the coordinator through a separate command while a send result is uncertain', async () => {
    const { state, transport } = chatBackend(project({ project_id: 'project-uncertain-stop', coordinator: { instance_id: 'claude-one', session_id: 's' }, authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 }, available_actions: ['send', 'pause', 'stop'], stoppable_scopes: [{ kind: 'coordinator' }] }));
    saveToken('key'); render(<App/>); await screen.findByRole('heading', { name: '审查实例' });
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '可能已送达的请求' } }); state.failNextMessage = true; fireEvent.click(screen.getByLabelText('发送消息'));
    await screen.findByRole('alert'); fireEvent(window, new Event('focus')); await waitFor(() => expect(screen.getByRole('button', { name: '停止项目助手本轮' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '停止项目助手本轮' }));
    await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/control') && JSON.parse(String(init?.body)).scope?.kind === 'coordinator')).toBe(true));
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('可能已送达的请求'); expect(screen.getByLabelText('发送给主控的消息')).toBeDisabled();
    expect(transport.mock.calls.filter(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST')).toHaveLength(1);
  });
  it('requires an explicit project-wide stop confirmation and routes worker-only stop through the composer button', async () => {
    const { transport } = chatBackend(project({ project_id: 'project-worker-stop', available_actions: ['stop'], stoppable_scopes: [{ kind: 'run', task_id: 'task-one', run_id: 'run-one' }] })); saveToken('key'); render(<App/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '停止整个项目' })).toBeEnabled());
    const stopButton = screen.getByRole('button', { name: '停止整个项目' });
    expect(stopButton).toHaveClass('composer-stop');
    expect(stopButton).toHaveAttribute('data-running', 'true');
    expect(screen.queryByRole('button', { name: '发送消息' })).not.toBeInTheDocument();
    expect(screen.queryByLabelText('对话执行控制')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '停止项目助手本轮' })).not.toBeInTheDocument(); fireEvent.click(stopButton);
    expect(screen.getByText(/主控和执行者都会停止/)).toBeVisible(); expect(transport.mock.calls.some(([path]) => String(path).endsWith('/control'))).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '确认停止' }));
    await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/control') && JSON.parse(String(init?.body)).scope?.kind === 'project')).toBe(true));
  });
  it('renders the conversation from the feed and replaces a record in place only for a higher rev', async () => {
    const { state, transport } = chatBackend(); const first: Message = { ...structuredMessages[0], id: 'first', text: '第一段', display_text: null, task_id: null, run_id: null, turn_id: null, delivery_applicable: false };
    state.messages = [first]; saveToken('key'); render(<App/>); await enter();
    expect(await screen.findByText('第一段')).toBeVisible(); expect(feedCalls(transport)[0].search).toBe('?scope=main');
    state.messages = [{ ...first, sequence: '1', text: '第一段更新', rev: '2' } as Message]; fireEvent(window, new Event('focus'));
    await screen.findByText('第一段更新'); expect(screen.queryByText('第一段')).not.toBeInTheDocument();
    expect(feedCalls(transport).at(-1)?.searchParams.get('since')).toBe('1');
    expect(transport.mock.calls.some(([path]) => new URL(String(path), 'http://localhost').pathname.endsWith('/messages'))).toBe(false);
  });
  it('loads earlier history at the top with before=history_before and keeps the reading place', async () => {
    const { state, transport } = chatBackend(); state.messages = [{ ...structuredMessages[0], id: 'recent', sequence: '1200', text: '最近的对话', display_text: null, task_id: null, run_id: null, turn_id: null, delivery_applicable: false }];
    state.feed.history_before = '1001'; state.feed.history = { rev: '1', more: false, history_before: null, activities: [], turns: [], runs: [], messages: [feedMessage({ id: 'older', sequence: '900', rev: '900', turn_id: null, instance_id: 'claude-one', text: '更早的对话' })] };
    saveToken('key'); render(<App/>); await enter(); await screen.findByText('最近的对话');
    expect(screen.queryByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).not.toBeInTheDocument();
    const viewport = screen.getByLabelText('主对话消息'); let height = 1000; Object.defineProperty(viewport, 'scrollHeight', { configurable: true, get: () => height }); viewport.scrollTop = 0;
    fireEvent.click(screen.getByRole('button', { name: '加载更早记录' })); height = 1600;
    expect(await screen.findByText('更早的对话')).toBeVisible(); expect(screen.queryByRole('button', { name: '加载更早记录' })).not.toBeInTheDocument();
    expect(viewport.scrollTop).toBe(600); expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible();
    expect(screen.queryByText('有新动态')).not.toBeInTheDocument();
    const texts = [...viewport.querySelectorAll('.message-content')].map(item => item.textContent); expect(texts.indexOf('更早的对话')).toBeLessThan(texts.indexOf('最近的对话'));
    expect(feedCalls(transport).filter(url => url.searchParams.has('before')).map(url => url.search)).toEqual(['?scope=main&before=1001']);
  });
  it('discards a history page of the old client and releases its loading state after token renewal', async () => {
    const { state } = chatBackend(); state.messages = [{ ...structuredMessages[0], id: 'first', text: '当前首段', display_text: null, task_id: null, run_id: null, turn_id: null, delivery_applicable: false }]; state.feed.history_before = '5';
    const original = ApiClient.prototype.feed; const pending = deferred<FeedResponse>(); let oldPage = true;
    vi.spyOn(ApiClient.prototype, 'feed').mockImplementation(function (this: ApiClient, project: string, query: FeedQuery) {
      if (!query.before) return original.call(this, project, query);
      if (oldPage) { oldPage = false; return pending.promise; }
      return Promise.resolve({ rev: '1', more: false, activities: [], turns: [], runs: [], history_before: null, messages: [feedMessage({ id: 'renewed-older', sequence: '2', rev: '2', turn_id: null, text: '新连接读到的更早记录' })] });
    });
    saveToken('old-key'); render(<App/>); await enter(); await screen.findByText('当前首段'); fireEvent.click(screen.getByRole('button', { name: '加载更早记录' }));
    expect(screen.getByRole('button', { name: '正在加载…' })).toBeDisabled();
    state.unauthorized = true; fireEvent(window, new Event('focus')); fireEvent.click(await screen.findByRole('button', { name: '重新连接' })); await screen.findByRole('dialog', { name: '重新连接本地服务' }); fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new-key' } }); state.unauthorized = false; fireEvent.click(screen.getByRole('button', { name: '连接工作区' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '加载更早记录' })).toBeEnabled()); expect(screen.getByText('当前首段')).toBeVisible();
    await act(async () => { pending.resolve({ rev: '1', more: false, activities: [], turns: [], runs: [], history_before: null, messages: [feedMessage({ id: 'old-late', sequence: '3', rev: '3', turn_id: null, text: '旧连接迟到页' })] }); });
    expect(screen.queryByText('旧连接迟到页')).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button', { name: '加载更早记录' })); expect(await screen.findByText('新连接读到的更早记录')).toBeVisible();
  });
  it('keeps the shown conversation and draft when the feed cannot be read, and retries on request', async () => {
    const { state } = chatBackend(); state.messages = [{ ...structuredMessages[0], id: 'kept', text: '已显示的记录', display_text: null, task_id: null, run_id: null, turn_id: null, delivery_applicable: false }];
    saveToken('key'); render(<App/>); await enter(); await screen.findByText('已显示的记录'); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '保留的草稿' } });
    const read = vi.spyOn(ApiClient.prototype, 'feed').mockRejectedValue(new ApiError('request_failed', '对话记录暂不可读', 500));
    fireEvent(window, new Event('focus'));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    // A single transient refresh error stays silent while shown records and draft remain intact.
    expect(screen.queryByText(/读取对话记录失败/)).not.toBeInTheDocument(); expect(screen.getByText('已显示的记录')).toBeVisible(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('保留的草稿');
    fireEvent(window, new Event('focus'));
    expect(await screen.findByText(/读取对话记录失败/)).toBeVisible(); expect(screen.getByText('已显示的记录')).toBeVisible(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('保留的草稿');
    read.mockRestore(); fireEvent.click(within(screen.getByText(/读取对话记录失败/).closest('div')!).getByRole('button', { name: '重新读取' }));
    await waitFor(() => expect(screen.queryByText(/读取对话记录失败/)).not.toBeInTheDocument()); expect(screen.getByText('已显示的记录')).toBeVisible();
  });
  it('makes collapsed navigation inert and returns keyboard focus after closing a narrow drawer', async () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    chatBackend(); saveToken('key'); render(<App/>); await enter(); const nav = document.querySelector('.sidebar')!;
    expect(nav).toHaveAttribute('inert'); expect(nav).toHaveAttribute('aria-hidden', 'true'); const trigger = screen.getByRole('button', { name: '展开导航' }); trigger.focus(); fireEvent.click(trigger);
    expect(nav).not.toHaveAttribute('inert'); expect(within(nav as HTMLElement).getByRole('button', { name: '返回项目入口' })).toHaveFocus();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(nav).toHaveAttribute('inert'); expect(trigger).toHaveFocus();
  });
  it('adds an instance profile without starting execution', async () => {
    mockConfiguredProfiles();
    const { state, transport } = chatBackend(); saveToken('key'); render(<App/>); await enter(); await openTeamSetup();
    fireEvent.click(screen.getByRole('button', { name: '添加助手' }));
    // No runtime is preselected: an instance cannot be saved until one is chosen from the listed catalog.
    const ready = await screen.findByRole('radiogroup', { name: '本机已就绪' });
    expect(within(ready).getAllByRole('radio').every(item => item.getAttribute('aria-checked') === 'false')).toBe(true);
    fireEvent.click(screen.getByText('名称与说明'));
    fireEvent.change(screen.getByLabelText(/^名称/), { target: { value: '独立论文审查' } }); expect(screen.getByRole('button', { name: '仅添加' })).toBeDisabled();
    fireEvent.click(within(ready).getByRole('radio', { name: /^Claude Code/ }));
    fireEvent.click(screen.getByRole('combobox', { name: /模型名称/ }));
    fireEvent.click(screen.getByRole('button', { name: '自定义模型 ID' }));
    fireEvent.change(screen.getByLabelText('模型 ID'), { target: { value: 'native-model' } });
    fireEvent.click(screen.getByRole('button', { name: '采用此模型' }));
    fireEvent.click(screen.getByRole('button', { name: '仅添加' })); await waitFor(() => expect(state.instances).toHaveLength(3));
    expect(state.instances[2]).toMatchObject({ label: '独立论文审查', runtime: 'claude', model: 'native-model' });
    expect(await screen.findByRole('region', { name: '刚创建的助手' })).toHaveTextContent('独立论文审查');
    // The next instance starts without the previous choice.
    fireEvent.click(screen.getByRole('button', { name: '添加助手' }));
    const nextReady = await screen.findByRole('radiogroup', { name: '本机已就绪' });
    expect(within(nextReady).getAllByRole('radio').every(item => item.getAttribute('aria-checked') === 'false')).toBe(true);
    fireEvent.click(screen.getAllByRole('button', { name: '收起' })[0]);
    expect(transport.mock.calls.some(([path, init]) => init?.method !== 'GET' && (String(path).endsWith('/authorize') || String(path).endsWith('/messages')))).toBe(false);
    expect(transport.mock.calls.filter(([, init]) => init?.method === 'PUT')).toHaveLength(1); expect(state.project.authorization.model_calls).toBe(false);
    fireEvent.click(screen.getByRole('radio', { name: /自动/ })); fireEvent.click(screen.getByRole('button', { name: '收起团队与模式' }));
  });
  it('adds a catalog (ACP) instance from the Agent catalog, confirms its executable and keeps Fine unavailable', async () => {
    const { state, transport } = chatBackend(); saveToken('key'); render(<App/>); await enter(); await openTeamSetup();
    fireEvent.click(screen.getByRole('button', { name: '添加助手' }));
    const ready = await screen.findByRole('radiogroup', { name: '本机已就绪' });
    expect(within(ready).getByRole('radio', { name: /^Pi/ })).toBeEnabled();
    fireEvent.click(screen.getByText(/未就绪 \/ 未安装/));
    expect(screen.getByRole('button', { name: /Step Code/ })).toBeDisabled();
    fireEvent.click(screen.getByText('名称与说明'));
    fireEvent.change(screen.getByLabelText(/^名称/), { target: { value: 'ACP 主控' } });
    fireEvent.click(within(ready).getByRole('radio', { name: /^OpenCode/ }));
    expect(screen.getByText(/此 Agent 当前使用 默认模型/)).toBeVisible();
    fireEvent.click(screen.getByText('兼容性与版本'));
    expect(screen.getByRole('region', { name: 'OpenCode 的能力与检测结果' })).toHaveTextContent('实验性 · 未实测');
    const listings = () => transport.mock.calls.filter(([path]) => String(path) === '/api/v1/agent-runtimes').length; const before = listings();
    fireEvent.click(screen.getAllByRole('button', { name: '重新检测' })[0]); await waitFor(() => expect(listings()).toBe(before + 1));
    fireEvent.click(screen.getByRole('button', { name: '仅添加' })); await waitFor(() => expect(state.instances).toHaveLength(3));
    expect(state.instances[2]).toMatchObject({ runtime: 'opencode', model: null, runtime_label: 'OpenCode' });
    await waitFor(() => expect(state.confirmedLaunches).toHaveLength(1));
    expect(screen.getByRole('button', { name: '修改模型 ACP 主控' })).toBeDisabled();
    const id = state.instances[2].instance_id; selectAgent('主控', id);
    await waitFor(() => expect(screen.getByRole('radio', { name: /自动/ })).toBeEnabled()); expect(screen.getByRole('radio', { name: /精细/ })).toBeDisabled();
    expect(transport.mock.calls.some(([path, init]) => init?.method !== 'GET' && (String(path).endsWith('/authorize') || String(path).endsWith('/messages')))).toBe(false);
    fireEvent.click(screen.getByRole('radio', { name: /自动/ }));
    const save = screen.getByRole('button', { name: '保存协作选择' }); await waitFor(() => expect(save).toBeEnabled()); fireEvent.click(save);
    await waitFor(() => expect(state.project.coordinator?.instance_id).toBe(id));
    fireEvent.click(screen.getByRole('button', { name: '收起团队与模式' }));
    // The chat's source action opens the catalog launch confirmation, never the native profile source dialog.
    const preparation = await screen.findByRole('region', { name: '开始前需处理' });
    fireEvent.click(within(preparation).getByRole('button', { name: '启动程序' }));
    expect(await screen.findByRole('dialog', { name: 'ACP 主控 · 启动确认' })).toBeVisible(); expect(screen.queryByRole('dialog', { name: /· 配置来源/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '返回' })); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });
  it('preserves a coordinator selection on CAS conflict and requires explicit review', async () => {
    mockConfiguredProfiles();
    const { state } = chatBackend(); saveToken('key'); render(<App/>); await enter(); await openTeamSetup();
    selectAgent('主控', 'codex-one');
    const autoMode = screen.getByRole('radio', { name: /自动/ }); await waitFor(() => expect(autoMode).toBeEnabled()); fireEvent.click(autoMode);
    const save = screen.getByRole('button', { name: '保存协作选择' }); await waitFor(() => expect(save).toBeEnabled());
    state.conflictNext = true;
    fireEvent.click(save); expect(await screen.findByRole('alert')).toHaveTextContent('version_conflict'); expect(screen.getByRole('combobox', { name: '主控' })).toHaveTextContent('分析实例');
    expect(screen.getByRole('button', { name: '保存协作选择' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '保存协作选择' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '保存协作选择' }));
    await waitFor(() => expect(state.project.coordinator?.instance_id).toBe('codex-one'));
  });
  it('retries a frozen message after a network failure without replacing its command ID', async () => {
    const initial = project({ coordinator: { instance_id: 'claude-one', session_id: 's' }, authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 }, available_actions: ['send', 'authorize'] });
    const { state, transport } = chatBackend(initial); state.instances = state.instances.map(instance => ({ ...instance, availability: 'available' })); saveToken('key'); render(<App/>);
    await waitFor(() => expect(screen.getByRole('heading', { name: '审查实例' })).toBeVisible()); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '保持这份原始请求' } }); state.failNextMessage = true; fireEvent.click(screen.getByLabelText('发送消息'));
    expect(await screen.findByRole('alert')).toHaveTextContent('无法连接'); expect(screen.getByLabelText('发送给主控的消息')).toBeDisabled(); expect(screen.getByText(/发送结果未确认/)).toBeVisible();
    fireEvent(window, new Event('focus')); fireEvent.click(await screen.findByRole('button', { name: '重试原请求' }));
    expect(await screen.findByText('保持这份原始请求')).toBeVisible(); const requests = transport.mock.calls.filter(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST');
    expect(requests).toHaveLength(2); expect(requests[0][1]?.body).toBe(requests[1][1]?.body);
  });
  it('reports a policy denial without replacing authentication or discarding the message', async () => {
    const { state } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 's' }, authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 }, available_actions: ['send', 'authorize'] }));
    saveToken('key'); render(<App/>); await screen.findByRole('heading', { name: '审查实例' });
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '需要额外授权的工作' } }); state.denyNextMessage = true; fireEvent.click(screen.getByLabelText('发送消息'));
    expect(await screen.findByRole('alert')).toHaveTextContent('forbidden'); expect(screen.queryByRole('dialog', { name: '重新连接本地服务' })).not.toBeInTheDocument(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('需要额外授权的工作');
  });
  it('blocks stale decisions after a project snapshot read fails and restores them only after a fresh read', async () => {
    const { state } = chatBackend(); saveToken('key'); render(<App/>); await enter(); state.failProject = true; fireEvent(window, new Event('focus'));
    expect(await screen.findByText(/读取最新状态失败/)).toBeVisible(); expect(chooseAssistantButton()).toBeDisabled();
    state.failProject = false; fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await waitFor(() => expect(chooseAssistantButton()).toBeEnabled());
  });
  it('keeps existing task management scoped to the selected project and preserves the chat draft', async () => {
    const { transport } = chatBackend(); saveToken('key'); render(<App/>); await enter();
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '待讨论的草稿' } }); openTaskManagementFromSidebar();
    expect(await screen.findByRole('heading', { name: '任务管理', level: 1 })).toBeInTheDocument();
    expect(transport.mock.calls.some(([path]) => String(path).includes('/projects/project-research/task-records'))).toBe(true); expect(transport.mock.calls.some(([path]) => String(path).startsWith('/api/v1/tasks'))).toBe(false);
    fireEvent.click(within(screen.getByRole('region', { name: '任务中心' })).getByRole('button', { name: '返回对话' })); expect(await screen.findByLabelText('发送给主控的消息')).toHaveValue('待讨论的草稿');
  });
  it('shows scoped worker messages, tool records, submissions and corresponding requirements', async () => {
    const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'lab-one' } })); state.workers = [{ ...worker, submitted: true, summary: '核查完毕', artifacts: ['results/report.md'], checks: ['对照原文'] }];
    vi.spyOn(ApiClient.prototype, 'task').mockResolvedValue(task({ runs: [configuredRun({ id: 'run-one' })], submissions: [{ id: 'submission-one', run_id: 'run-one', revision: 1, summary: '核查完毕', artifacts: ['results/report.md'], checks: ['对照原文'], remaining_work: [] }] }));
    state.taskMessages = [
      { id: 'm1', sequence: '1', author: 'executor', instance_id: 'codex-one', task_id: 'task-one', run_id: 'run-one', kind: 'text', text: '这是执行者独立消息', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: 't1' },
      { id: 'm2', sequence: '2', author: 'executor', instance_id: 'codex-one', task_id: 'task-one', run_id: 'run-one', kind: 'tool', text: '已读取允许的输入材料', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: 't1' },
      { id: 'm3', sequence: '3', author: 'executor', instance_id: 'codex-one', task_id: 'task-one', run_id: 'other-run', kind: 'text', text: '另一个运行的记录', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: 't0' },
    ];
    saveToken('key'); render(<App/>);
    await screen.findByRole('button', { name: '打开右栏' }); chooseContext('任务'); fireEvent.click(await within(await screen.findByRole('region', { name: '任务与运行' })).findByRole('button', { name: /^比较方法/ })); expect(await screen.findByText('这是执行者独立消息')).toBeVisible();
    expect(screen.getByRole('tab', { name: '运行记录' })).toHaveAttribute('aria-selected', 'true'); expect(screen.queryByRole('tab', { name: '日志与工具' })).not.toBeInTheDocument(); expect(screen.queryByRole('tab', { name: '独立消息' })).not.toBeInTheDocument();
    expect(screen.getByText('已读取允许的输入材料')).toBeVisible(); expect(screen.getByText('旧格式记录')).toBeVisible(); expect(screen.queryByText('另一个运行的记录')).not.toBeInTheDocument();
    expect(feedCalls(transport).some(url => url.search === '?scope=run&task=task-one&run=run-one')).toBe(true);
    fireEvent.click(screen.getByRole('tab', { name: '产物' })); expect(screen.getByText('results/report.md')).toBeVisible(); expect(screen.getByText('对照原文')).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '任务要求' })); expect(within(screen.getByRole('tabpanel')).getByText('比较检索方法的证据质量')).toBeVisible();
  });
  it('shows readable structured production messages and opens their metadata-bound task using its goal', async () => {
    const { state, transport } = chatBackend(); state.messages = structuredMessages; state.workers = [{ ...worker, task_id: structuredTaskId, run_id: structuredRunId, goal: structuredGoal }]; state.taskMessages = structuredMessages;
    saveToken('key'); render(<App/>); await enter(); const conversation = within(screen.getByLabelText('主对话消息'));
    const submission = await conversation.findByRole('article', { name: /提交结果 · r1/ });
    expect(submission).toHaveTextContent('【合成 QA】结果回流样例已提交，等待主控验收。'); expect(screen.queryByText(/RecordFact/)).not.toBeInTheDocument();
    // API.md §3: Lab status bound to a Run belongs to that Run's card and view, not the main conversation.
    expect(conversation.queryByText('执行者已确认收到任务输入')).not.toBeInTheDocument(); expect(conversation.queryByText('原生进程已退出：成功')).not.toBeInTheDocument();
    expect(conversation.getByRole('article', { name: new RegExp(`任务派发 · r1：.*${structuredGoal}`) })).toBeVisible();
    expect(screen.queryByRole('button', { name: new RegExp(structuredTaskId) })).not.toBeInTheDocument();
    const openTaskButton = within(submission).getByRole('button', { name: '查看任务' }); expect(openTaskButton).toBeVisible();
    expect(transport.mock.calls.filter(([, init]) => init?.method !== 'GET').map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
    fireEvent.click(openTaskButton);
    expect((await screen.findAllByRole('heading', { name: '任务详情', level: 2 }))[0]).toBeVisible();
    await waitFor(() => expect(transport.mock.calls.some(([path]) => String(path).endsWith(`/task-records/${structuredTaskId}`))).toBe(true));
    fireEvent.click(screen.getByRole('button', { name: '关闭右栏' }));
    chooseContext('任务');
    fireEvent.click(await within(await screen.findByRole('region', { name: '任务与运行' })).findByRole('button', { name: new RegExp(`^${worker.current_goal}`) }));
    const panel = within(await screen.findByRole('complementary', { name: '任务与执行者' })); expect(await panel.findByText('执行者已确认收到任务输入')).toBeVisible(); expect(panel.getByText('原生进程已退出：成功')).toBeVisible();
    expect(feedCalls(transport).some(url => url.searchParams.get('scope') === 'run' && url.searchParams.get('task') === structuredTaskId && url.searchParams.get('run') === structuredRunId)).toBe(true);
  });
  it('opens task history instead of another run when a linked historical run has no current card', async () => {
    const { state, transport } = chatBackend(); state.messages = [{ ...structuredMessages[0], run_id: 'older-run', text: '较早运行留下的消息', display_text: null }]; state.workers = [{ ...worker, task_id: structuredTaskId, run_id: structuredRunId, goal: structuredGoal }];
    saveToken('key'); render(<App/>); await enter(); fireEvent.click(await screen.findByRole('button', { name: `查看任务 · ${structuredGoal}` }));
    expect((await screen.findAllByRole('heading', { name: '任务详情', level: 2 }))[0]).toBeVisible(); await waitFor(() => expect(transport.mock.calls.some(([path]) => String(path).endsWith(`/task-records/${structuredTaskId}`))).toBe(true));
    expect(feedCalls(transport).some(url => url.searchParams.get('scope') === 'run')).toBe(false);
  });
  it('opens the run view preselected from a live run card and shows its latest activity in the sidebar', async () => {
    const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'lab-one' } })); state.workers = [worker];
    state.feed.runs = [{ ...runActivity, instance_id: 'codex-one' }, { ...runActivity, run_id: 'run-zero', instance_id: 'codex-one', turn_state: 'running', latest_activity: null }];
    saveToken('key'); render(<App/>);
    await screen.findByRole('button', { name: '打开右栏' }); chooseContext('任务'); const sidebar = within(await screen.findByRole('complementary', { name: '任务与执行者' }));
    expect((await sidebar.findAllByText('运行 pytest tests/test_retrieval.py -k recall · 运行中'))[0]).toBeVisible();
    const cards = within(screen.getByLabelText('主对话消息')).getAllByRole('article', { name: '执行者运行：比较方法' }); expect(cards).toHaveLength(2);
    fireEvent.click(within(cards.find(card => !card.textContent!.includes('pytest'))!).getByRole('button', { name: /查看运行过程/ }));
    expect(await sidebar.findByText(/所选运行事实待读取/)).toBeVisible();
    await waitFor(() => expect(feedCalls(transport).some(url => url.search === '?scope=run&task=task-one&run=run-zero')).toBe(true));
    expect(feedCalls(transport).some(url => url.searchParams.get('run') === 'run-one')).toBe(false);
  });
  it('opens only the existing approval dialog from a transcript approval marker', async () => {
    const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'lab-one' }, pending_approvals: [{ id: 'approval-1', task_id: null, instance_id: 'claude-one', kind: 'tool', summary: '运行已展示的检查命令', allow_available: true }] }));
    state.feed.turns = [turnView({ id: 'turn-a', rev: '10', order: '10', instance_id: 'claude-one', state: 'running', ended_at_ms: null })];
    state.feed.activities = [activity({ id: 'act:turn-a:cmd', rev: '11', order: '11', turn_id: 'turn-a', instance_id: 'claude-one', kind: 'command', tool_name: 'Bash', summary: 'npm test', status: 'awaiting_approval', approval_id: 'approval-1' })];
    saveToken('key'); render(<App/>);
    const decide = await screen.findByRole('button', { name: '查看并决定' }); expect(screen.getByLabelText('主对话消息')).toContainElement(decide); await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
    fireEvent.click(decide); const dialog = within(await screen.findByRole('dialog')); expect(dialog.getByText('运行已展示的检查命令')).toBeVisible();
    expect(transport.mock.calls.some(([path]) => String(path).includes('/approvals/'))).toBe(false);
    fireEvent.click(dialog.getByRole('button', { name: '拒绝' })); await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/approvals/approval-1') && JSON.parse(String(init?.body)).decision === 'deny')).toBe(true));
  });
  it('answers a question from its transcript record beside the composer without replacing ordinary input', async () => {
    const { state } = chatBackend(project({ pending_questions: [{ id: 'q-1', task_id: 'task-one', question: '采用哪个数据集？', answer: null }] })); state.workers = [worker];
    state.messages = [{ id: 'q-1', sequence: '3', author: 'executor', instance_id: 'codex-one', task_id: 'task-one', run_id: 'run-one', kind: 'question', text: '{}', display_text: '提问：采用哪个数据集？', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: null }];
    saveToken('key'); render(<App/>); await enter(); fireEvent.click(await within(screen.getByLabelText('主对话消息')).findByRole('button', { name: '代答' }));
    const dialog = within(screen.getByRole('region', { name: '回答执行者问题' })); expect(dialog.getByText('采用哪个数据集？')).toBeVisible(); expect(dialog.getByLabelText('你的答复')).toBeEnabled(); expect(screen.getByLabelText('发送给主控的消息')).toBeVisible();
  });
  it('opens a run-bound question without closing the worker record or discarding its supplemental draft', async () => {
    const pending = { id: 'run-question', task_id: 'task-one', question: '是否先交付缺失项清单？', answer: null };
    const { state, transport } = chatBackend(project({ pending_questions: [pending] })); state.workers = [worker];
    state.messages = [{ id: pending.id, sequence: '3', author: 'executor', instance_id: 'codex-one', task_id: 'task-one', run_id: 'run-one', kind: 'question', text: pending.question, delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: null }];
    state.taskMessages = state.messages;
    saveToken('key'); render(<App/>); await enter();
    chooseContext('任务');
    fireEvent.click(await within(await screen.findByRole('region', { name: '任务与运行' })).findByRole('button', { name: new RegExp(`^${worker.goal}`) }));
    const runPanel = await screen.findByRole('complementary', { name: '任务与执行者' }); const input = await within(runPanel).findByLabelText('给执行者补充信息');
    fireEvent.change(input, { target: { value: '待发送的补充材料' } });
    fireEvent.click((await within(runPanel).findAllByRole('button', { name: '代答' }))[0]);
    const answer = await screen.findByRole('region', { name: '回答执行者问题' }); expect(within(answer).getByText(pending.question)).toBeVisible();
    fireEvent.click(within(answer).getByRole('button', { name: '收起' }));
    expect(runPanel).toBeVisible(); expect(input).toHaveValue('待发送的补充材料');
    expect(transport.mock.calls.some(([path]) => String(path).includes('/questions/run-question/answer'))).toBe(false);
  });
  it('keeps SummaryOnly turns free of streamed text and shows their formal report', async () => {
    const { state } = chatBackend(project({ coordinator: { instance_id: 'codex-one', session_id: 'lab-one' }, summary_reports: [summaryOnlyReport] }));
    state.feed.turns = [summaryTurn]; state.messages = [summaryLeak];
    saveToken('key'); render(<App/>);
    // The snapshot report is regrouped into its turn when the independent feed request arrives.
    await waitFor(() => expect(screen.getByText('已核对执行者提交，采用数据集 A。')).toBeVisible()); expect(screen.queryByText(/streamed-summary-text/)).not.toBeInTheDocument();
  });
  it('shows the coordinator turn state in the header once the turn is observed', async () => {
    const { state } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'lab-one' } }));
    state.messages = [{ id: 'ask', sequence: '5', author: 'user', instance_id: null, task_id: null, run_id: null, kind: 'text', text: '开始吧', delivery: 'accepted', delivery_applicable: true, recipient: null, turn_id: 'turn-live' }];
    state.feed.turns = [turnView({ id: 'turn-live', rev: '6', order: '6', instance_id: 'claude-one', state: 'running', ended_at_ms: null })];
    saveToken('key'); render(<App/>);
    await waitFor(() => expect(document.querySelector('.chat-header .conversation-state')).toHaveTextContent('正在运行'));
    expect(document.querySelector('.chat-header .chat-header-coordinator-badge')).toHaveAttribute('title', expect.stringContaining('Claude Code'));
  });
  it('answers real pending questions and records an explicit approval decision', async () => {
    const { state, transport } = chatBackend(project({ pending_questions: [{ id: 'q/1', task_id: 'task-one', question: '是否包含中文材料？', answer: null }], pending_approvals: [{ id: 'approval/1', task_id: 'task-one', instance_id: 'codex-one', kind: 'dispatch', summary: '启动分析实例核查材料' }] }));
    saveToken('key'); render(<App/>); await enter(); chooseContext('任务');
    const pendingRegion = screen.getByRole('region', { name: '待处理事项' });
    fireEvent.click(await within(pendingRegion).findByRole('button', { name: /是否包含中文材料/ })); fireEvent.change(screen.getByLabelText('你的答复'), { target: { value: '包含公开中文材料' } }); fireEvent.click(screen.getByRole('button', { name: '提交答复' }));
    await waitFor(() => expect(state.project.pending_questions[0].answer).toBe('包含公开中文材料'));
    await waitFor(() => expect(screen.queryByRole('region', { name: '回答执行者问题' })).not.toBeInTheDocument());
    fireEvent.click(within(pendingRegion).getByRole('button', { name: /启动分析实例核查材料/ })); fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '拒绝' }));
    await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/approvals/approval%2F1') && JSON.parse(String(init?.body)).decision === 'deny')).toBe(true));
  });
  it('exposes answered question provenance, dependency and late replies without reopening the first answer', async () => {
    chatBackend(project({ question_history: [{ id: 'q-history', task_id: 'task-one', run_id: 'run-one', instance_id: 'codex-one', revision: 2, dependent_work: '报告采用范围', question: '是否加入中文材料？', answer: '加入', answered_by: 'user', answers: [{ command_id: 'answer-first', text: '加入', answered_by: 'user', answered_at_ms: 1000, effective: true }, { command_id: 'answer-late', text: '只用英文', answered_by: 'coordinator:claude-one', answered_at_ms: 2000, effective: false }] }] }));
    saveToken('key'); render(<App/>); await enter(); chooseContext('任务'); fireEvent.click(screen.getByText('已回答问题与记录')); fireEvent.click(screen.getByRole('button', { name: '是否加入中文材料？' }));
    expect(screen.getByText('依赖答复的工作：报告采用范围')).toBeVisible(); expect(screen.getByText(/已生效答复 · 用户/)).toBeVisible(); expect(screen.getByText(/迟到答复（未覆盖）/)).toBeVisible(); expect(screen.getByRole('dialog', { name: '问题与答复' })).toBeVisible(); expect(screen.queryByLabelText('你的答复')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '提交答复' })).not.toBeInTheDocument();
  });
  it.each([undefined, true])('allows a safely described approval when allow_available is %s', async allow_available => {
    const { transport } = chatBackend(project({ pending_approvals: [{ id: 'safe-approval', task_id: null, instance_id: 'codex-one', kind: 'dispatch', summary: '执行已展示的检查', allow_available }] }));
    saveToken('key'); render(<App/>); await enter(); chooseContext('任务'); fireEvent.click(within(screen.getByRole('region', { name: '待处理事项' })).getByRole('button', { name: /执行已展示的检查/ })); fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '批准此请求' }));
    await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/approvals/safe-approval') && JSON.parse(String(init?.body)).decision === 'allow')).toBe(true));
  });
  it('shows the actual configured coordinator request and binds approval to the displayed instance version and mode', async () => {
    const preview = executionPreview({ instance_id: 'claude-one', expected_configuration: { instance_version: '3', mode: 'fine' }, model: { kind: 'explicit', id: 'requested-model', source: 'task' }, tools: { strategy: 'claude_fine_restricted', builtin_tools: ['Read', 'Edit'], external_mcp: 'disabled', skills: 'disabled', selection_supported: true }, per_run_max_turns: 4 });
    const { transport } = chatBackend(project({ pending_approvals: [{ id: 'configured-approval', task_id: 'task-one', instance_id: 'claude-one', kind: 'dispatch', summary: '继续核查已生成任务', allow_available: true, deny_available: true, execution_preview: preview, requirements, proposed_configuration: { instance_version: '2', mode: 'fine' }, execution_state: 'awaiting_confirmation' }] }));
    saveToken('key'); render(<App/>); await enter(); chooseContext('任务'); fireEvent.click(within(screen.getByRole('region', { name: '待处理事项' })).getByRole('button', { name: /比较检索方法的证据质量/ })); const dialog = within(await screen.findByRole('dialog'));
    expect(dialog.getByText(requirements.goal)).toBeVisible(); expect(dialog.getByText(/实例 v3 · 精细模式/)).toBeVisible(); expect(dialog.getByText(/requested-model/)).toBeVisible(); expect(dialog.getByText('内置工具：Read、Edit')).toBeVisible(); expect(dialog.getByText(/本次运行：最多 4 轮/)).toBeVisible();
    fireEvent.click(dialog.getByRole('button', { name: '批准此请求' })); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); const call = transport.mock.calls.find(([path]) => String(path).endsWith('/approvals/configured-approval'))!;
    expect(JSON.parse(String(call[1]?.body))).toEqual({ command_id: expect.any(String), decision: 'allow', expected_configuration: { instance_version: '3', mode: 'fine' } });
  });
  it('blocks approval when the latest snapshot cannot safely show the operation but still permits denial', async () => {
    const { state, transport } = chatBackend(project({ pending_approvals: [{ id: 'native-approval', task_id: null, instance_id: 'codex-one', kind: 'tool', summary: '准备读取工作区文件', allow_available: true }] }));
    saveToken('key'); render(<App/>); await enter(); chooseContext('任务'); fireEvent.click(within(screen.getByRole('region', { name: '待处理事项' })).getByRole('button', { name: /准备读取工作区文件/ })); const dialog = within(await screen.findByRole('dialog')); expect(dialog.getByRole('button', { name: '批准此请求' })).toBeEnabled();
    state.project = { ...state.project, version: '2', pending_approvals: [{ ...state.project.pending_approvals[0], summary: '请求参数无法完整安全展示；只允许拒绝。', allow_available: false }] }; fireEvent(window, new Event('focus'));
    await waitFor(() => expect(dialog.getByRole('button', { name: '批准此请求' })).toBeDisabled()); expect(dialog.getByText('请求参数无法完整安全展示；只允许拒绝。')).toBeVisible(); expect(dialog.getByRole('button', { name: '拒绝' })).toBeEnabled();
    fireEvent.click(dialog.getByRole('button', { name: '批准此请求' })); expect(transport.mock.calls.some(([path]) => String(path).includes('/approvals/'))).toBe(false);
    fireEvent.click(dialog.getByRole('button', { name: '拒绝' })); await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/approvals/native-approval') && JSON.parse(String(init?.body)).decision === 'deny')).toBe(true));
  });
  it('recovers a persisted task-mutation denial from a fresh page without changing the decision or requiring configuration', async () => {
    const { transport } = chatBackend(project({ pending_approvals: [{ id: 'mutation-denied', task_id: 'task-one', instance_id: 'claude-one', kind: 'task_mutation', summary: '修订实验报告的交付说明', recorded_decision: 'deny', allow_available: false, deny_available: true }] }));
    saveToken('key'); render(<App/>); await enter(); chooseContext('任务'); fireEvent.click(within(screen.getByRole('region', { name: '待处理事项' })).getByRole('button', { name: /修订实验报告的交付说明/ }));
    const dialog = within(await screen.findByRole('dialog'));
    expect(dialog.getByText('拒绝已保存。重试仅补送原拒绝通知，不会批准或执行此请求。')).toBeVisible();
    expect(dialog.getByRole('button', { name: '批准此请求' })).toBeDisabled();
    expect(dialog.queryByText(/执行内容无法完整安全展示|重新预览/)).not.toBeInTheDocument();
    const retry = dialog.getByRole('button', { name: '重试原拒绝' }); expect(retry).toBeEnabled(); fireEvent.click(retry);
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    const calls = transport.mock.calls.filter(([path]) => String(path).endsWith('/approvals/mutation-denied'));
    expect(calls).toHaveLength(1); expect(JSON.parse(String(calls[0][1]?.body))).toEqual({ command_id: expect.any(String), decision: 'deny' });
  });
  it('does not reinterpret exits or queued work as completion', () => {
    expect(workerState({ ...worker, started: false, delivered: false })).toEqual({ label: '待执行', tone: 'neutral' });
    expect(workerState({ ...worker, started: false }).label).toBe('已送达待开始');
    expect(workerState(worker).label).toBe('执行中'); expect(workerState({ ...worker, exit: 'succeeded' }).label).toBe('已退出未提交');
    expect(workerState({ ...worker, exit: 'failed' }).label).toBe('异常退出 · 未提交'); expect(workerState({ ...worker, submitted: true, status: 'awaiting_review' }).label).toBe('待验收');
    expect(workerState({ ...worker, pending_question: '问题' }).label).toBe('等待答复'); expect(workerState({ ...worker, status: 'completed' }).label).toBe('已完成');
    expect(workerState({ ...worker, status: 'cancelled' }).label).toBe('已取消'); expect(workerState({ ...worker, status: 'needs_attention' }).label).toBe('待核对');
    expect(workerState({ ...worker, status: 'paused', started: true }).label).toBe('后续推进已暂停');
    expect(workerState({ ...worker, status: 'awaiting_authorization', submitted: true, current_revision: 2 }).label).toBe('当前要求待批准');
    expect(workerState({ ...worker, status: 'cancelled', pending_question: '旧问题' }).label).toBe('已取消');
  });
  it('labels a failed or stopped executor turn by that fact and reserves 待核对 for unknown results, with a reason', () => {
    // R4 F6: the turn failed (model unavailable), then the process exited normally without a submission.
    const ended = { ...worker, status: 'needs_attention', exit: 'succeeded' as const };
    expect(workerState({ ...ended, turn_state: 'failed' })).toEqual({ label: '该轮失败', tone: 'amber', detail: '执行者本轮失败，未提交结果；原因见运行记录。' });
    expect(workerState({ ...ended, turn_state: 'interrupted' }).label).toBe('已中断');
    expect(workerState({ ...ended, turn_state: 'completed' }).label).toBe('已退出未提交');
    expect(workerState({ ...ended, exit: 'interrupted', turn_state: null }).label).toBe('已中断 · 未提交');
    for (const turn_state of ['reconcile', 'abandoned'] as const) {
      const state = workerState({ ...ended, turn_state }); expect(state.label).toBe('待核对'); expect(state.detail).toMatch(/核对已有修改/);
    }
    expect(workerState({ ...ended, exit: null, turn_state: null })).toMatchObject({ label: '待核对', detail: expect.stringContaining('未提交结果') });
    // Before the process exits, the turn fact already shows; a submission or a question still comes first.
    expect(workerState({ ...worker, turn_state: 'failed' }).label).toBe('该轮失败');
    expect(workerState({ ...worker, turn_state: 'running' }).label).toBe('执行中');
    expect(workerState({ ...worker, turn_state: 'failed', status: 'awaiting_review', submitted: true }).label).toBe('待验收');
    expect(workerState({ ...worker, turn_state: 'failed', pending_question: '问题' }).label).toBe('等待答复');
  });
  it('distinguishes selection, delivery, observed native output and failure using actual facts', () => {
    const selected = project({ coordinator: { instance_id: 'claude-one', session_id: null } }); const input = { ...structuredMessages[0], author: 'user' as const, task_id: null, run_id: null, turn_id: 'current-turn', delivery: 'queued' as const };
    expect(coordinatorStatus(project(), [])).toBe(''); expect(coordinatorStatus(selected, [])).toBe('已选定 · 尚未启动'); expect(coordinatorStatus({ ...selected, coordinator: { instance_id: 'claude-one', session_id: 'registered' } }, [])).toBe('原生会话已登记');
    expect(coordinatorStatus(selected, [input])).toBe('输入已保存 · 等待原生确认'); expect(coordinatorStatus(selected, [{ ...input, delivery: 'writing' }])).toBe('正在投递原生输入');
    expect(coordinatorStatus(selected, [{ ...input, delivery: 'accepted' }])).toBe('原生已确认输入 · 等待回复'); expect(coordinatorStatus(selected, [{ ...input, delivery: 'processed' }])).toBe('该轮已结束');
    expect(coordinatorStatus(selected, [{ ...input, delivery: 'accepted' }, { ...structuredMessages[0], turn_id: 'other-turn' }])).toBe('原生已确认输入 · 等待回复');
    expect(coordinatorStatus(selected, [{ ...input, delivery: 'accepted' }, { ...structuredMessages[0], turn_id: 'current-turn' }])).toBe('已收到原生输出');
    expect(coordinatorStatus(selected, [{ ...input, delivery: 'failed' }])).toBe('输入投递失败'); expect(coordinatorStatus(selected, [{ ...input, delivery: 'reconcile' }])).toBe('输入投递待核对');
    expect(coordinatorStatus({ ...selected, status: 'paused' }, [input])).toBe('项目已暂停'); expect(coordinatorStatus({ ...selected, status: 'needs_attention' }, [input])).toBe('运行待核对');
    expect(coordinatorStatus({ ...selected, conversation_id: 'independent-team', status: 'paused' }, [input])).toBe('此对话已暂停');
    expect(coordinatorStatus({ ...selected, pending_questions: [{ id: 'q', question: '待答问题', answer: null, task_id: null }] }, [])).toBe('等待问题答复');
  });
  it('prefers the observed coordinator turn after delivery facts, but never an older turn than the latest input', () => {
    const selected = project({ coordinator: { instance_id: 'claude-one', session_id: 'registered' } }); const input = { ...structuredMessages[0], author: 'user' as const, task_id: null, run_id: null, turn_id: 'turn-new', sequence: '20', delivery: 'accepted' as const };
    const own = turnView({ id: 'turn-new', order: '19', instance_id: 'claude-one', state: 'running' }); const older = turnView({ id: 'turn-old', order: '10', instance_id: 'claude-one', state: 'completed' });
    expect(coordinatorStatus(selected, [input], own)).toBe('正在运行'); expect(coordinatorStatus(selected, [input], { ...own, state: 'accepted' })).toBe('已送达，等待原生开始');
    // R4 F5: a stopped turn keeps its confirmed input delivered; the header reports the interruption, not a delivery failure.
    expect(coordinatorStatus(selected, [{ ...input, delivery: 'processed' }], { ...own, state: 'interrupted' })).toBe('该轮已中断');
    expect(coordinatorStatus(selected, [input], { ...own, state: 'completed' })).toBe('该轮已完成'); expect(coordinatorStatus(selected, [input], { ...own, state: 'failed' })).toBe('该轮失败');
    expect(coordinatorStatus(selected, [input], older)).toBe('原生已确认输入 · 等待回复');
    expect(coordinatorStatus(selected, [input], { ...older, id: 'turn-auto', order: '25', state: 'running' })).toBe('正在运行');
    expect(coordinatorStatus(selected, [], older)).toBe('该轮已完成');
    for (const delivery of ['queued', 'writing', 'failed', 'reconcile'] as const) expect(coordinatorStatus(selected, [{ ...input, delivery }], own)).toBe(coordinatorStatus(selected, [{ ...input, delivery }]));
    expect(coordinatorStatus({ ...selected, status: 'paused' }, [input], own)).toBe('项目已暂停');
  });
});

describe('coordinator process and configuration restart', () => {
  it('shows the bridge conflict and recovery instruction returned by actual project autostart', async () => {
    const conflict = 'Agent 的 MCP 配置里已有名为 prismlab 的服务（即使已停用），会与 Lab 工具桥冲突；请在 Agent 配置中改名或移除后重试。';
    const reason = `自动启动主控未成功：${conflict}修正配置或授权后重新打开项目，或发送消息时再试。`;
    const { state, transport } = chatBackend(project({ coordinator: { instance_id: 'pi-one', session_id: null }, mode: 'automatic',
      authorization: { native_config: true, model_calls: true, max_turns: 5, used_turns: 0 }, available_actions: ['authorize', 'send'],
      coordinator_process: { state: 'not_started', reason, session_id: null, native_confirmed: false } }));
    state.instances = [{ ...state.instances[0], instance_id: 'pi-one', label: 'Pi 主控', runtime: 'pi', runtime_label: 'Pi', availability: 'available' }];
    saveToken('key'); render(<App/>);
    fireEvent.click(await screen.findByLabelText(/^查看主控状态：/));
    const notice = await screen.findByText(`主控未启动 · ${reason}`);
    expect(notice).toBeVisible(); expect(notice.closest('[role="status"]')).toHaveAttribute('title', `主控未启动 · ${reason}`);
    expect(transport.mock.calls.some(([path]) => String(path).endsWith('/open'))).toBe(true);
    expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST')).toBe(false);
    expect(screen.queryByText('当前适配器无法可靠兑现所选执行配置。')).not.toBeInTheDocument();
    expect(screen.queryAllByRole('alert').filter(node => !node.closest('.conversation-status-popover'))).toHaveLength(0);
    expect(screen.getByLabelText('发送给主控的消息')).toBeEnabled();
  });
  it('shows the opened coordinator process and asks to restart it after a model edit', async () => {
    const { state, transport } = chatBackend(project({ status: 'paused', coordinator: { instance_id: 'claude-one', session_id: 'session-main' }, authorization: { native_config: true, model_calls: true, max_turns: 5, used_turns: 1 }, available_actions: ['authorize', 'send', 'resume', 'stop'],
      coordinator_process: { state: 'ready', reason: '项目已暂停，排队输入不会自动处理。', session_id: 'session-main', native_confirmed: true } }));
    state.instances = state.instances.map(item => ({ ...item, availability: 'available' }));
    saveToken('key'); render(<App/>);
    const process = await screen.findByText('主控进程已就绪 · 项目已暂停，排队输入不会自动处理。');
    expect(process).not.toBeVisible(); fireEvent.click(screen.getByLabelText(/^查看主控状态：/)); expect(process).toBeVisible();
    expect(screen.queryByRole('region', { name: /配置待重启/ })).not.toBeInTheDocument();
    await openTeamSetup();
    fireEvent.click(screen.getAllByRole('button', { name: '修改模型 审查实例' })[0]);
    const dialog = await screen.findByRole('dialog', { name: '选择模型' });
    fireEvent.click(within(dialog).getByRole('button', { name: '手动输入模型 ID' }));
    fireEvent.change(within(dialog).getByLabelText('手动模型 ID'), { target: { value: 'claude-next' } });
    state.project = { ...state.project, version: '2', instance_restarts: [{ instance_id: 'claude-one', request: null, pending: { revision: '7', instance_version: '2', categories: ['model'], reason: '已更新：模型', native_config: false, hot_reload: 'unknown', restartable: true, turn_active: false, launch_blocked: null, fresh_process: false, executor_runs: [], terminal_hint: null } }] };
    fireEvent.click(within(dialog).getByRole('button', { name: '保存模型配置' }));
    await waitFor(() => expect(transport.mock.calls.some(([path, init]) => String(path).endsWith('/instances/claude-one') && init?.method === 'PUT')).toBe(true));
    const edit = transport.mock.calls.find(([path, init]) => String(path).endsWith('/instances/claude-one') && init?.method === 'PUT')!;
    expect(JSON.parse(String(edit[1]!.body))).toEqual({ command_id: expect.any(String), expected_version: '1', label: '审查实例', runtime: 'claude', model: 'claude-next' });
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '选择模型' })).not.toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: '收起团队与模式' }));
    const bar = await screen.findByRole('region', { name: '审查实例 配置待重启' });
    expect(within(bar).getByText(/需要重启以加载新配置；会恢复同一原生会话，不中断当前轮次/)).toBeVisible();
    fireEvent.click(within(bar).getByRole('button', { name: '立即重启' }));
    await waitFor(() => expect(state.restarts).toHaveLength(1));
    expect(state.restarts[0]).toEqual({ command_id: expect.any(String), expected_instance_version: '2', target_revision: '7', when: 'now' });
  });
  it('edits a model with the keyboard and cancels without a request', async () => {
    const { transport } = chatBackend(project({ project_id: 'project-model-edit', coordinator: { instance_id: 'claude-one', session_id: null } }));
    saveToken('key'); render(<App/>);
    await openTeamSetup();
    const puts = () => transport.mock.calls.filter(([path, init]) => String(path).includes('/instances/') && init?.method === 'PUT');
    const executors = screen.getByRole('group', { name: '执行者' });
    fireEvent.click(within(executors).getByRole('button', { name: '修改模型 分析实例' }));
    let dialog = await screen.findByRole('dialog', { name: '选择模型' });
    fireEvent.click(within(dialog).getByRole('button', { name: '手动输入模型 ID' }));
    expect(within(dialog).getByRole('button', { name: '保存模型配置' })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '关闭对话框' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '选择模型' })).not.toBeInTheDocument());
    expect(puts()).toHaveLength(0);
    fireEvent.click(within(executors).getByRole('button', { name: '修改模型 分析实例' }));
    dialog = await screen.findByRole('dialog', { name: '选择模型' });
    fireEvent.click(within(dialog).getByRole('button', { name: '手动输入模型 ID' }));
    const input = within(dialog).getByLabelText('手动模型 ID');
    fireEvent.submit(input.closest('form')!); expect(puts()).toHaveLength(0);
    fireEvent.change(input, { target: { value: 'codex-next' } }); fireEvent.submit(input.closest('form')!);
    await waitFor(() => expect(puts()).toHaveLength(1));
    expect(JSON.parse(String(puts()[0][1]!.body)).model).toBe('codex-next');
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '选择模型' })).not.toBeInTheDocument());
    const modeGroup = screen.getByRole('radiogroup', { name: '运行模式' });
    expect(within(modeGroup).getByRole('radio', { name: /精细/ })).toBeInTheDocument();
    expect(within(modeGroup).getByRole('radio', { name: /自动/ })).toBeInTheDocument();
  });
  it('explains in the header why opening did not start the coordinator', async () => {
    chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null }, coordinator_process: { state: 'not_started', reason: '尚未授权沿用原生配置与调用模型；授权后发送消息或重新打开项目时启动。', session_id: null, native_confirmed: false } }));
    saveToken('key'); render(<App/>);
    fireEvent.click(await screen.findByLabelText('启动说明'));
    expect(await screen.findByText(/主控未启动 · 尚未授权沿用原生配置与调用模型/)).toBeVisible();
  });
});
