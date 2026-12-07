import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import App from './App';
import { ApiClient, saveToken } from './api';
import { chatBackend, project } from './test/chatFixtures';
import { agentConfigBackend } from './test/agentConfigFixtures';
import { clickChatTool } from './test/navigation';
import type { NativeProfilePreview } from './chat/types';

beforeAll(async () => {
  if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
  if (!HTMLElement.prototype.scrollTo) HTMLElement.prototype.scrollTo = () => {};
  await import('./settings/ChannelSettings');
});

let projectSeq = 0;
function setup(withCoordinator = false) {
  const chat = chatBackend(project({ project_id: `project-return-${++projectSeq}`, mode: 'automatic', coordinator: withCoordinator ? { instance_id: 'codex-one', session_id: null } : null }));
  const settings = agentConfigBackend();
  const preview = vi.spyOn(ApiClient.prototype, 'previewNativeProfile').mockImplementation(async (_project, _instance, selection): Promise<NativeProfilePreview> => ({
    runtime: selection.runtime, source_root: selection.source.kind === 'copy_local' ? selection.source.source_root : 'D:\\native', private_native_root: 'D:\\private\\source', files: [], notes: [], capabilities: { automatic: true, fine: false, summary_only: false, reason: null },
  }));
  const transport = vi.fn<typeof fetch>((input, init) => String(input).includes('/agent-config/') ? settings.transport(input, init) : chat.transport(input, init));
  vi.stubGlobal('fetch', transport); saveToken('key'); render(<App/>);
  return { chat, settings, preview, transport };
}
async function enter() {
  await screen.findByLabelText('发送给主控的消息');
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
}
async function openTeamSetup() {
  clickChatTool('团队与模式');
  const summary = screen.queryByText('手动指定主控、成员与运行模式', { selector: 'summary' });
  if (summary) {
    const details = summary.parentElement as HTMLDetailsElement;
    if (!details.open) {
      fireEvent.click(summary);
      fireEvent(details, new Event('toggle'));
    }
  }
  return await screen.findByRole('region', { name: '团队与模式' });
}
function openChatSource() {
  const source = screen.getByRole('button', { name: '配置来源' }); expect(source).toBeVisible(); fireEvent.click(source);
}
function settingsBackButton() {
  return within(screen.getByRole('complementary', { name: '设置导航' })).getByRole('button', { name: '返回工作台' });
}
async function goToSettings() {
  await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: '其他配置来源' }));
  fireEvent.click(screen.getByRole('radio', { name: /复制本机配置/ }));
  fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\draft-source' } });
  fireEvent.click(screen.getByRole('button', { name: '管理渠道' }));
  expect(await screen.findByRole('heading', { name: '设置' })).toBeVisible();
  expect(await screen.findByRole('tab', { name: 'Agent 管理' })).toHaveAttribute('aria-selected', 'true');
  expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  const card = await screen.findByRole('article', { name: 'Codex CLI 渠道' });
  await waitFor(() => expect(card.contains(document.activeElement)).toBe(true));
  if (!within(card).queryByRole('button', { name: '新建渠道' })) {
    fireEvent.click(within(card).getByRole('button', { name: '使用 API 渠道' }));
  }
  fireEvent.click(within(card).getByRole('button', { name: '新建渠道' }));
  expect(settingsBackButton()).toBeDisabled();
  fireEvent.click(screen.getByRole('button', { name: '取消' }));
  await waitFor(() => expect(settingsBackButton()).toBeEnabled());
  fireEvent.click(settingsBackButton());
  expect(await screen.findByLabelText('本机原生目录')).toHaveValue('D:\\draft-source');
  expect(screen.getByRole('radio', { name: /复制本机配置/ })).toBeChecked();
  expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled();
}
afterEach(() => { vi.unstubAllGlobals(); window.localStorage.clear(); });
describe('settings round trip from assistant configuration', () => {
  it('returns a newly created assistant to its source step without creating it again', async () => {
    const { chat, transport } = setup(); await enter();
    const callout = (await screen.findByText('设置主控后即可开始对话。')).closest('.callout') as HTMLElement;
    fireEvent.click(within(callout).getByRole('button', { name: '设置主控' }));
    fireEvent.click(await screen.findByRole('button', { name: '添加新的助手' }));
    fireEvent.click(await screen.findByRole('radio', { name: /Codex/ }));
    const advancedSummary = screen.getByText('高级选项（模型与团队）').closest('summary')!;
    if (!(advancedSummary.parentElement as HTMLDetailsElement).open) fireEvent.click(advancedSummary);
    fireEvent.click(screen.getByRole('combobox', { name: /^模型/ }));
    const modelDialog = await screen.findByRole('dialog', { name: '选择模型' });
    fireEvent.click(within(modelDialog).getByRole('button', { name: '自定义模型 ID' }));
    fireEvent.change(screen.getByLabelText('模型 ID'), { target: { value: 'draft-model' } });
    fireEvent.click(screen.getByRole('button', { name: '采用此模型' }));
    fireEvent.change(screen.getByLabelText(/助手名称/), { target: { value: '新研究助手' } });
    await waitFor(() => expect(screen.getByRole('button', { name: '调整配置来源' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '调整配置来源' }));
    await goToSettings(); expect(screen.getByRole('dialog', { name: '新研究助手 · 配置来源' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回' }));
    expect(screen.getByRole('combobox', { name: '主控' })).toHaveTextContent('新研究助手');
    expect(chat.state.instances.filter(item => item.label === '新研究助手')).toHaveLength(1);
    expect(chat.state.instances.find(item => item.label === '新研究助手')?.model).toBe('draft-model');
    expect(transport.mock.calls.filter(([, init]) => init?.method === 'PUT')).toHaveLength(1);
    expect(transport.mock.calls.some(([path]) => /\/(authorize|messages)$/.test(String(path)))).toBe(false);
  }, 15000);
  it('preserves the unsubmitted team selection and its nested source form', async () => {
    setup(); await enter(); await openTeamSetup();
    fireEvent.click(screen.getByRole('switch', { name: /分析实例/ }));
    fireEvent.click(screen.getByRole('button', { name: '配置协作助手 分析实例' }));
    await goToSettings(); const source = screen.getByRole('region', { name: '分析实例 · 配置来源' }); expect(source).toBeVisible();
    fireEvent.click(within(source).getByRole('button', { name: '返回' }));
    expect(screen.getByRole('switch', { name: /分析实例/ })).toBeChecked();
    expect(screen.getByRole('region', { name: '团队与模式' })).toBeVisible();
  }, 15000);
  it.each(['主控', '协作助手'])('returns from the %s assistant configuration action with member filters and focus intact', async role => {
    const { chat } = setup(true);
    chat.state.instances.push(...Array.from({ length: 4 }, (_, index) => ({ ...chat.state.instances[0], instance_id: `extra-${index}`, label: `其他实例 ${index}` })));
    await enter(); await openTeamSetup();
    fireEvent.click(screen.getByRole('switch', { name: /分析实例/ }));
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索协作助手' }), { target: { value: '分析实例' } });
    fireEvent.click(screen.getByRole('button', { name: '只看已选' }));
    const action = screen.getByRole('button', { name: `配置${role} 分析实例` }); action.focus(); fireEvent.click(action);
    await goToSettings(); const source = screen.getByRole('region', { name: '分析实例 · 配置来源' });
    fireEvent.click(within(source).getByRole('button', { name: '返回' }));
    expect(screen.getByRole('searchbox', { name: '搜索协作助手' })).toHaveValue('分析实例');
    expect(screen.getByRole('button', { name: '查看全部' })).toHaveAttribute('aria-pressed', 'true');
    const executorsGroup = screen.getByRole('group', { name: '执行者' });
    expect(within(executorsGroup).getAllByRole('switch')).toHaveLength(1); expect(within(executorsGroup).getByRole('switch')).toBeChecked();
    const restored = screen.getByRole('button', { name: `配置${role} 分析实例` });
    await waitFor(() => expect(restored).toHaveFocus()); expect(restored).toBeVisible();
  }, 15000);
  it('returns a standalone source dialog to the same instance and keeps the chat draft', async () => {
    setup(true); await enter(); fireEvent.change(screen.getByRole('textbox', { name: '发送给主控的消息' }), { target: { value: '继续核对实验记录' } });
    openChatSource();
    await goToSettings(); expect(screen.getByRole('dialog', { name: '分析实例 · 配置来源' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回' }));
    expect(screen.getByRole('textbox', { name: '发送给主控的消息' })).toHaveValue('继续核对实验记录');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('lets attention return to the chat without interrupting it with the retained setup dialog', async () => {
    const { chat } = setup(true);
    chat.state.project.pending_questions = [{ id: 'question-1', task_id: null, question: '先确认实验范围', answer: null }];
    await enter(); openChatSource();
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '管理渠道' }));
    await screen.findByRole('heading', { name: '设置' });
    fireEvent.click(screen.getByRole('button', { name: /查看待处理事项/ }));
    expect(screen.queryByRole('dialog', { name: '分析实例 · 配置来源' })).not.toBeInTheDocument();
    expect(await screen.findByRole('button', { name: '继续助手配置' })).toBeVisible();
    // Attention is still reachable before resuming configuration.
    expect(screen.getAllByText('先确认实验范围').length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole('button', { name: '继续助手配置' }));
    expect(await screen.findByRole('dialog', { name: '分析实例 · 配置来源' })).toBeVisible();
  });
  it.each(['配置来源', '协作模式：自动模式', '选择模型配置', '选择主控'])('resumes the retained configuration through %s after handling attention', async entry => {
    const { chat } = setup(true);
    chat.state.project.pending_questions = [{ id: 'question-1', task_id: null, question: '先确认实验范围', answer: null }];
    await enter(); openChatSource();
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '其他配置来源' }));
    fireEvent.click(screen.getByRole('radio', { name: /复制本机配置/ }));
    fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\retained-source' } });
    fireEvent.click(screen.getByRole('button', { name: '管理渠道' }));
    await screen.findByRole('heading', { name: '设置' });
    fireEvent.click(screen.getByRole('button', { name: /查看待处理事项/ }));
    if (entry === '配置来源') openChatSource();
    else if (entry === '协作模式：自动模式') {
      fireEvent.click(await screen.findByRole('button', { name: entry }));
      fireEvent.click(await screen.findByRole('button', { name: '团队与规则' }));
    } else fireEvent.click(await screen.findByRole('button', { name: new RegExp(`^${entry}`) }));
    expect(await screen.findByRole('dialog', { name: '分析实例 · 配置来源' })).toBeVisible();
    expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\retained-source');
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
  });
});
