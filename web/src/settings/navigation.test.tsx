import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { selectAgent } from '../test/agentSelect';
import { saveToken } from '../api';
import { chatBackend, project } from '../test/chatFixtures';
import { agentConfigBackend } from '../test/agentConfigFixtures';
import { CHANNEL_SETTINGS, requestNavigation } from '../shell/Navigation';
import { AgentConfigApi } from './api';
import { clickChatTool, navigateTo } from '../test/navigation';

beforeAll(async () => {
  if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
  if (!HTMLElement.prototype.scrollTo) HTMLElement.prototype.scrollTo = () => {};
  await Promise.all([import('./ChannelSettings'), import('../TaskWorkbench'), import('../chat/ProjectEntry')]);
});

let projectSeq = 0;
function setup(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void, initial = project()) {
  const scoped = { ...initial, project_id: `${initial.project_id}-nav-${++projectSeq}` };
  const chat = chatBackend(scoped); const config = agentConfigBackend(); prepare?.(config);
  vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit) => String(input).startsWith('/api/v1/agent-config') ? config.transport(input, init) : chat.transport(input, init));
  saveToken('key'); render(<App/>); return { chat, config };
}
const settingsNav = () => within(screen.getByRole('navigation', { name: /工作台与(设置|全局入口)/ })).getByRole('button', { name: '设置' });
const returnFromSettings = () => within(screen.getByRole('complementary', { name: '设置导航' })).getByRole('button', { name: '返回工作台' });
async function waitForChat() {
  await screen.findByLabelText('发送给主控的消息');
}
async function openTaskManagement() {
  fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
  const palette = await screen.findByRole('dialog', { name: '搜索与快速打开' });
  fireEvent.click(within(palette).getByRole('option', { name: /任务管理/ }));
}
async function openChatSource() {
  const direct = screen.queryByRole('button', { name: '配置来源' });
  if (direct) { fireEvent.click(direct); return; }
  const modelPickerBtn = await screen.findByRole('button', { name: /^选择模型配置/ });
  await waitFor(() => expect(modelPickerBtn).toBeEnabled());
  fireEvent.click(modelPickerBtn);
  const picker = await screen.findByRole('dialog', { name: '选择主控与模型' });
  fireEvent.click(within(picker).getByRole('button', { name: '配置来源' }));
}
afterEach(() => { vi.unstubAllGlobals(); window.localStorage.clear(); });

describe('channel settings navigation', () => {
  it('opens unified Agent management with both status and channel configuration in one screen', async () => {
    const { config } = setup(); await waitForChat();
    fireEvent.click(settingsNav());
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    expect(await screen.findByRole('region', { name: 'Claude Code 状态与安装' })).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '配置' }));
    expect(screen.getByRole('article', { name: 'Claude Code 渠道' })).toBeVisible();
    expect(screen.getByRole('tab', { name: '模型与服务商' })).toBeEnabled();
    fireEvent.click(within(screen.getByRole('navigation', { name: '选择要配置的 Agent' })).getByRole('button', { name: /^Codex CLI(?:\s|$)/ }));
    expect(screen.getByRole('region', { name: 'Codex CLI 状态与安装' })).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '配置' }));
    expect(screen.getByRole('article', { name: 'Codex CLI 渠道' })).toBeVisible();
    expect(config.state.requests.every(request => request.method === 'GET')).toBe(true);
  });
  it('keeps pending and uncertain inline detection locked from leaving settings while allowing read-only tabs', async () => {
    setup(); await screen.findByRole('heading', { name: '告诉我目标，剩下的交给团队。' }); fireEvent.click(settingsNav());
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    let reject!: (failure: unknown) => void;
    const scan = vi.spyOn(AgentConfigApi.prototype, 'scan').mockImplementationOnce(() => new Promise((_yes, no) => { reject = no; }));
    fireEvent.click(screen.getByRole('button', { name: '重新检测' }));
    for (const button of screen.getAllByRole('button', { name: '返回工作台' })) expect(button).toBeDisabled();
    let followed = true; act(() => { followed = requestNavigation('resource-library'); }); expect(followed).toBe(false);
    await act(async () => reject(new TypeError('network')));
    await screen.findByRole('button', { name: '重试同一请求' });
    for (const button of screen.getAllByRole('button', { name: '返回工作台' })) expect(button).toBeDisabled();
    // Read-only settings tabs are no longer greyed out on navigationBlocked.
    expect(screen.getByRole('tab', { name: '常规与窗口' })).toBeEnabled();
    expect(screen.getByRole('tab', { name: '模型与服务商' })).toBeEnabled();
    fireEvent.click(returnFromSettings()); expect(screen.getByRole('heading', { name: '设置', level: 1 })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重试同一请求' }));
    await waitFor(() => expect(returnFromSettings()).toBeEnabled());
    expect(scan.mock.calls[1]).toEqual(scan.mock.calls[0]);
    fireEvent.click(returnFromSettings()); expect(screen.getByLabelText('发送给主控的消息')).toBeVisible();
  });
  it('opens the user-level page from the project entry and returns to it', async () => {
    setup(); await waitForChat();
    navigateTo('项目入口');
    expect(await within(await screen.findByRole('region', { name: '项目列表' })).findByRole('button', { name: /^(?!置顶).*研究项目/ })).toBeVisible();
    fireEvent.click(settingsNav()); expect(await screen.findByRole('heading', { name: '设置', level: 1 })).toBeVisible();
    expect(screen.getByText('设置', { selector: '.breadcrumb strong' })).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '模型与服务商' }));
    fireEvent.click(await screen.findByRole('tab', { name: 'API 渠道' }));
    expect(await screen.findByRole('article', { name: '渠道 合成 Anthropic' })).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: 'Agent 管理' }));
    fireEvent.click(await screen.findByRole('tab', { name: '配置' }));
    expect(screen.getByRole('article', { name: 'Claude Code 渠道' })).toBeVisible();
    fireEvent.click(returnFromSettings());
    expect(await within(await screen.findByRole('region', { name: '项目列表' })).findByRole('button', { name: /^(?!置顶).*研究项目/ })).toBeVisible();
  });
  it('opens on a navigation request from another view and ignores unknown ids', async () => {
    setup(); await waitForChat();
    act(() => requestNavigation('unknown-page')); expect(screen.queryByRole('heading', { name: '设置', level: 1 })).not.toBeInTheDocument();
    let followed = false; act(() => { followed = requestNavigation(CHANNEL_SETTINGS); }); expect(followed).toBe(true);
    expect(await screen.findByRole('heading', { name: '设置', level: 1 })).toBeVisible();
    const agentSection = await waitFor(() => {
      const section = document.querySelector<HTMLElement>('[data-setting-id="agent-management"]');
      expect(section).not.toBeNull();
      return section!;
    });
    expect(agentSection).not.toHaveClass('setting-highlight');
    fireEvent.click(screen.getByRole('tab', { name: '常规与窗口' }));
    fireEvent.click(screen.getByRole('tab', { name: 'Agent 管理' }));
    await waitFor(() => {
      const revisited = document.querySelector<HTMLElement>('[data-setting-id="agent-management"]');
      expect(revisited).not.toBeNull();
      expect(revisited).not.toHaveClass('setting-highlight');
    });
  });
  it('opens the page from the coordinator source dialog once that dialog has closed', async () => {
    setup(undefined, project({ coordinator: { instance_id: 'claude-one', session_id: null }, mode: 'automatic' }));
    await waitForChat(); await openChatSource();
    const dialog = await screen.findByRole('dialog', { name: /· 配置来源/ }); await waitFor(() => expect(within(dialog).getByRole('button', { name: '管理渠道' })).toBeEnabled());
    // The open dialog locks navigation; a direct request is ignored while it is open.
    let followed = true; act(() => { followed = requestNavigation(CHANNEL_SETTINGS); }); expect(followed).toBe(false);
    fireEvent.click(within(dialog).getByRole('button', { name: '管理渠道' }));
    expect(await screen.findByRole('heading', { name: '设置', level: 1 })).toBeVisible(); expect(screen.queryByRole('dialog', { name: /· 配置来源/ })).not.toBeInTheDocument();
  });
  it('closes the first-coordinator flow before opening its channel settings link', async () => {
    setup(); await waitForChat();
    const callout = (await screen.findByText('设置主控后即可开始对话。')).closest('.callout') as HTMLElement;
    fireEvent.click(within(callout).getByRole('button', { name: '设置主控' }));
    const startDialog = await screen.findByRole('dialog', { name: '开始对话' });
    await within(startDialog).findByLabelText('主控'); selectAgent('主控', 'claude-one');
    await waitFor(() => expect(within(startDialog).getByRole('button', { name: '调整配置来源' })).toBeEnabled());
    fireEvent.click(within(startDialog).getByRole('button', { name: '调整配置来源' }));
    const dialog = await screen.findByRole('dialog', { name: /· 配置来源/ }); await waitFor(() => expect(within(dialog).getByRole('button', { name: '管理渠道' })).toBeEnabled());
    fireEvent.click(within(dialog).getByRole('button', { name: '管理渠道' }));
    expect(await screen.findByRole('heading', { name: '设置', level: 1 })).toBeVisible();
    expect(screen.queryByRole('dialog', { name: '开始对话' })).not.toBeInTheDocument();
  });
  it('closes both collaboration settings and its nested source dialog before navigating', async () => {
    setup(undefined, project({ coordinator: { instance_id: 'claude-one', session_id: null }, mode: 'automatic' }));
    await waitForChat();
    await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled()); clickChatTool('团队与模式');
    const manualSummary = screen.queryByText('手动指定主控、成员与运行模式', { selector: 'summary' });
    if (manualSummary && !(manualSummary.parentElement as HTMLDetailsElement).open) fireEvent.click(manualSummary);
    const teamPanel = await screen.findByRole('region', { name: '团队与模式' });
    fireEvent.click(within(teamPanel).getByRole('button', { name: '配置主控 审查实例' }));
    const source = await screen.findByRole('region', { name: /· 配置来源/ });
    fireEvent.click(within(source).getByRole('button', { name: '管理渠道' }));
    expect(await screen.findByRole('heading', { name: '设置', level: 1 })).toBeVisible();
    expect(screen.queryByRole('region', { name: /· 配置来源/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('keeps the rest of Lab connected while the channel service is unavailable', async () => {
    setup(backend => { backend.state.readiness = 'unavailable'; }); await waitForChat();
    fireEvent.click(settingsNav()); fireEvent.click(await screen.findByRole('tab', { name: '模型与服务商' }));
    expect(await screen.findByText('渠道配置不可用')).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '系统与数据' }));
    expect(screen.getByText('本地服务已连接')).toBeVisible(); expect(screen.queryByText(/本地服务连接中断/)).not.toBeInTheDocument();
  });
  it('switches between the open Project chat and the settings page', async () => {
    setup(); await screen.findByRole('heading', { name: '告诉我目标，剩下的交给团队。' });
    fireEvent.click(settingsNav()); expect(await screen.findByRole('heading', { name: '设置', level: 1 })).toBeVisible(); expect(screen.queryByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).not.toBeInTheDocument();
    fireEvent.click(returnFromSettings()); await waitFor(() => expect(screen.getByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).toBeVisible());
    fireEvent.click(settingsNav()); await screen.findByRole('heading', { name: '设置', level: 1 });
    await openTaskManagement(); expect(await screen.findByRole('heading', { name: '任务管理' }, { timeout: 3000 })).toBeVisible();
    fireEvent.click(screen.getAllByRole('button', { name: '返回对话' })[0]); expect(await screen.findByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).toBeVisible();
  });
});
