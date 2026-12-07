import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import App from './App';
import { ApiClient, saveToken, type TaskDetail } from './api';
import { chatBackend, project, worker } from './test/chatFixtures';
import { agentConfigBackend } from './test/agentConfigFixtures';
import { task } from './test/fixtures';
import { governedTask, preview } from './execution/testSupport';
import { selectAgent } from './test/agentSelect';
import { chooseContext } from './test/navigation';
import type { NativeProfilePreview } from './chat/types';

beforeAll(async () => {
  if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
  if (!HTMLElement.prototype.scrollTo) HTMLElement.prototype.scrollTo = () => {};
  await Promise.all([import('./task-center/TaskCenterWorkspace'), import('./TaskWorkbench'), import('./settings/ChannelSettings')]);
});

let projectSeq = 0;
function setup(current: TaskDetail = governedTask()) {
  const chat = chatBackend(project({ project_id: `project-dispatch-${++projectSeq}`, mode: 'automatic', coordinator: { instance_id: 'codex-one', session_id: null } }));
  const settings = agentConfigBackend();
  vi.spyOn(ApiClient.prototype, 'tasks').mockResolvedValue({ items: [current], next_after: null });
  vi.spyOn(ApiClient.prototype, 'task').mockResolvedValue(current);
  const readPreview = vi.spyOn(ApiClient.prototype, 'dispatchRulePreview').mockResolvedValue(preview());
  const sourcePreview = vi.spyOn(ApiClient.prototype, 'previewNativeProfile').mockImplementation(async (_project, _instance, selection): Promise<NativeProfilePreview> => ({ runtime: selection.runtime, source_root: selection.source.kind === 'copy_local' ? selection.source.source_root : 'D:\\native', private_native_root: 'D:\\private\\source', files: [], notes: [], capabilities: { automatic: true, fine: false, summary_only: false, reason: null } }));
  const transport = vi.fn<typeof fetch>((input, init) => String(input).includes('/agent-config/') ? settings.transport(input, init) : chat.transport(input, init));
  vi.stubGlobal('fetch', transport); saveToken('key'); render(<App/>);
  return { chat, sourcePreview, readPreview, transport };
}
async function enter() {
  await screen.findByLabelText('发送给主控的消息');
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
}
async function openTaskManagement() {
  fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
  const palette = await screen.findByRole('dialog', { name: '搜索与快速打开' });
  fireEvent.click(within(palette).getByRole('option', { name: /任务管理/ }));
}
async function openTaskDispatch(governed: boolean) {
  await openTaskManagement(); fireEvent.click(await screen.findByRole('button', { name: /比较检索方法的证据质量/ }));
  fireEvent.click(await screen.findByRole('button', { name: '派发当前修订' }));
  if (governed) fireEvent.click(screen.getByLabelText('本次指定助手'));
  await waitFor(() => { selectAgent('本次协作助手', 'codex-one'); });
  fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '保留这次任务的分工说明' } });
  const opener = within(screen.getByRole('dialog')).getByRole('button', { name: '查看配置来源' }); opener.focus(); fireEvent.click(opener);
  await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
  return opener;
}
async function openChannels() {
  fireEvent.click(screen.getByRole('button', { name: '其他配置来源' })); fireEvent.click(screen.getByRole('radio', { name: /复制本机配置/ }));
  fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\dispatch-source-draft' } });
  fireEvent.click(screen.getByRole('button', { name: '管理渠道' }));
  expect(await screen.findByRole('heading', { name: '设置' })).toBeVisible(); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  expect(document.querySelector('[role="dialog"]')).toBeNull(); expect(document.body.style.overflow).not.toBe('hidden');
}
function settingsBackButton() {
  return within(screen.getByRole('complementary', { name: '设置导航' })).getByRole('button', { name: '返回工作台' });
}
async function returnToDispatch(governed: boolean, opener?: HTMLElement, reasonLabel = '派发说明') {
  fireEvent.click(settingsBackButton());
  expect(await screen.findByRole('dialog', { name: '分析实例 · 配置来源' })).toBeVisible(); expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\dispatch-source-draft');
  expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled();
  fireEvent.click(screen.getByRole('button', { name: '返回' }));
  expect(screen.getByRole('dialog', { name: governed ? '预览并派发当前修订' : '派发当前修订' })).toBeVisible();
  expect(screen.getByLabelText(reasonLabel)).toHaveValue('保留这次任务的分工说明'); expect(screen.getByRole('combobox', { name: '本次协作助手' })).toHaveAttribute('data-value', 'codex-one');
  if (opener) await waitFor(() => expect(opener).toHaveFocus());
}
afterEach(() => { vi.unstubAllGlobals(); window.localStorage.clear(); });

describe('dispatch source settings through the actual shell', () => {
  it.each([true, false])('returns to the original task and source draft (governed=%s)', async governed => {
    const { transport } = setup(governed ? governedTask() : task({ execution_actions: ['dispatch'] })); await enter(); const opener = await openTaskDispatch(governed);
    await openChannels(); const card = await screen.findByRole('article', { name: 'Codex CLI 渠道' });
    if (!within(card).queryByRole('button', { name: '新建渠道' })) {
      fireEvent.click(within(card).getByRole('button', { name: '使用 API 渠道' }));
    }
    fireEvent.click(within(card).getByRole('button', { name: '新建渠道' })); expect(settingsBackButton()).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '取消' })); await waitFor(() => expect(settingsBackButton()).toBeEnabled());
    await returnToDispatch(governed, opener); expect(screen.getAllByRole('dialog')).toHaveLength(1);
    expect(transport.mock.calls.some(([path]) => /\/(authorize|messages|dispatch|dispatch-by-rule)$/.test(String(path)))).toBe(false);
  }, 15000);
  it('keeps task configuration suspended while attending to chat and resumes the same dispatch from its return action', async () => {
    const { chat } = setup(); chat.state.project.pending_questions = [{ id: 'q', task_id: null, question: '先确认范围', answer: null }];
    await enter(); await openTaskDispatch(true); await openChannels(); fireEvent.click(screen.getByRole('button', { name: /查看待处理事项/ }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(screen.getAllByText('先确认范围').length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole('button', { name: '继续派发配置' })); expect(await screen.findByLabelText('本机原生目录')).toHaveValue('D:\\dispatch-source-draft');
    fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(screen.getByLabelText('派发说明')).toHaveValue('保留这次任务的分工说明');
  }, 15000);
  it('resumes retained task configuration when the task-management entry is chosen instead of discarding it for another view', async () => {
    setup(); await enter(); await openTaskDispatch(true); await openChannels(); await openTaskManagement();
    expect(await screen.findByLabelText('本机原生目录')).toHaveValue('D:\\dispatch-source-draft'); fireEvent.click(screen.getByRole('button', { name: '返回' }));
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留这次任务的分工说明');
  }, 15000);
  it('also keeps the ordinary dispatch draft when managing a source through its team editor', async () => {
    setup(task({ execution_actions: ['dispatch'] })); await enter(); await openTaskManagement();
    fireEvent.click(await screen.findByRole('button', { name: /比较检索方法的证据质量/ })); fireEvent.click(await screen.findByRole('button', { name: '派发当前修订' }));
    await waitFor(() => selectAgent('本次协作助手', 'codex-one')); fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '团队配置往返的派发说明' } });
    fireEvent.click(screen.getByRole('button', { name: '配置执行实例' }));
    const teamDialog = await screen.findByRole('dialog', { name: '团队与模式' });
    fireEvent.click(within(teamDialog).getByRole('button', { name: '配置协作助手 分析实例' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled()); await openChannels(); fireEvent.click(settingsBackButton());
    expect(await screen.findByLabelText('本机原生目录')).toHaveValue('D:\\dispatch-source-draft');
    fireEvent.click(within(screen.getByRole('dialog', { name: '分析实例 · 配置来源' })).getByRole('button', { name: '返回' }));
    fireEvent.click(within(screen.getByRole('dialog', { name: '团队与模式' })).getByRole('button', { name: '返回' }));
    expect(screen.getByLabelText('派发说明')).toHaveValue('团队配置往返的派发说明');
  }, 15000);
  it('releases the enclosing worker dialog for settings and preserves its run and message draft', async () => {
    const { chat } = setup(governedTask({ runs: [{ id: 'run-one', instance_id: 'codex-one', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: null, review_closed: false }], run_count: 1 }));
    chat.state.workers = [worker]; await enter(); chooseContext('任务');
    fireEvent.click(await within(await screen.findByRole('region', { name: '任务与运行' })).findByRole('button', { name: /^(?!展开).*比较方法/ }));
    const detail = await screen.findByRole('region', { name: '比较检索方法的证据质量' });
    const input = within(detail).getByRole('textbox', { name: /补充/ }); fireEvent.change(input, { target: { value: '保留运行补充' } });
    fireEvent.click(within(detail).getByRole('button', { name: '派发当前修订' })); fireEvent.click(screen.getByLabelText('本次指定助手')); await waitFor(() => selectAgent('本次协作助手', 'codex-one'));
    fireEvent.change(screen.getByLabelText('重试原因'), { target: { value: '保留这次任务的分工说明' } }); fireEvent.click(screen.getByRole('button', { name: '查看配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled()); await openChannels(); await returnToDispatch(true, undefined, '重试原因');
    fireEvent.click(within(screen.getByRole('dialog', { name: '预览并派发当前修订' })).getByRole('button', { name: '返回' }));
    const restoredDetail = await screen.findByRole('region', { name: '比较检索方法的证据质量' });
    expect(within(restoredDetail).getByRole('textbox', { name: /补充/ })).toHaveValue('保留运行补充');
    expect(within(restoredDetail).getByLabelText(/^查看运行/)).toHaveValue('run-one');
  }, 15000);
});
