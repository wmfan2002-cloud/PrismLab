import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { agentConfigBackend, applied, channel, errorResponse, restartSummary, SECRET } from '../test/agentConfigFixtures';
import ChannelSettings from './ChannelSettings';
import { RESTART_NOTE, RESTART_UNLISTED, TERMINAL_HINT } from './NativeWrite';

function setup(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void) {
  const backend = agentConfigBackend(); prepare?.(backend); vi.stubGlobal('fetch', backend.transport);
  const onFailure = vi.fn(); render(<ChannelSettings token="key" connected onFailure={onFailure}/>); return { ...backend, onFailure };
}
async function openWritersTab() {
  const tab = await screen.findByRole('tab', { name: 'Agent 管理' });
  if (tab.getAttribute('aria-selected') !== 'true') fireEvent.click(tab);
}
const card = async (name: string) => {
  await openWritersTab();
  const nav = await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
  const navBtn = within(nav).getByRole('button', { name: new RegExp(`^${name}(?:\\s|$)`) });
  if (navBtn.getAttribute('aria-current') !== 'true') fireEvent.click(navBtn);
  const configTab = await screen.findByRole('tab', { name: '配置' });
  if (configTab.getAttribute('aria-selected') !== 'true') fireEvent.click(configTab);
  return screen.findByRole('article', { name: `${name} 渠道` });
};
function openChannelSource(element: HTMLElement) {
  const button = within(element).getByRole('button', { name: '使用 API 渠道' });
  if (button.getAttribute('aria-pressed') !== 'true') fireEvent.click(button);
  return within(element);
}
function openDetails(element: HTMLElement) {
  const details = element.querySelector<HTMLDetailsElement>('.settings-writer-details')!;
  if (!details.open) fireEvent.click(within(details).getByText('配置详情与恢复'));
  return within(details);
}
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

describe('service availability', () => {
  it('shows initialization progress and retries on its own until the service is ready', async () => {
    const { state, onFailure } = setup(backend => { backend.state.readiness = 'starting'; });
    await openWritersTab();
    expect(await screen.findByText('渠道配置正在初始化')).toBeVisible(); expect(screen.getByText(/Lab 的任务与聊天等功能可以正常使用/)).toBeVisible();
    state.readiness = 'ready'; expect(await card('Claude Code')).toBeVisible(); expect(state.startingReads).toBeGreaterThan(0); expect(onFailure).not.toHaveBeenCalled();
  });
  it('reports a failed initialization with its reason, once, without retrying', async () => {
    const { state, onFailure } = setup(backend => { backend.state.readiness = 'unavailable'; });
    await openWritersTab();
    expect(await screen.findByText('渠道配置不可用')).toBeVisible(); expect(screen.getByText(/无法为私有配置目录设置仅本人可访问的权限/)).toBeVisible(); expect(screen.getByText(/本次 Lab 进程不会自动重试/)).toBeVisible();
    const reads = state.requests.filter(request => !request.path.startsWith('/api/v1/')).length; await new Promise(resolve => setTimeout(resolve, 1200)); expect(state.requests.filter(request => !request.path.startsWith('/api/v1/')).length).toBe(reads); expect(onFailure).not.toHaveBeenCalled();
  });
  it('explains a launch without the user-level configuration root', async () => {
    setup(backend => { backend.state.readiness = 'not_configured'; });
    await openWritersTab();
    expect(await screen.findByText('本次启动未启用渠道配置')).toBeVisible(); expect(screen.getByText(/scripts\/start-web.ps1/)).toBeVisible();
  });
  it('forwards an unreachable service to the shell and rereads on request', async () => {
    const { fail, onFailure } = setup(backend => backend.fail('GET /catalog', 'network'));
    await openWritersTab();
    expect(await screen.findByText('无法读取渠道配置')).toBeVisible(); expect(onFailure).toHaveBeenCalledWith(expect.objectContaining({ status: 0 }));
    fail('GET /presets', errorResponse('storage_unavailable', 503)); fireEvent.click(screen.getByRole('button', { name: '重新读取' }));
    expect(await screen.findByText('服务错误：storage_unavailable')).toBeInTheDocument(); expect(onFailure).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); expect(await card('Claude Code')).toBeVisible();
  });
});

describe('writing a channel into a native configuration', () => {
  it('previews masked field changes for the exact file, then backs up and writes only after confirmation', async () => {
    const { state } = setup();
    const claude = await card('Claude Code');
    const details = openDetails(claude);
    fireEvent.click(details.getByRole('button', { name: '查看完整路径' }));
    expect(details.getByText('C:\\qa\\home\\.claude\\settings.json')).toBeVisible(); expect(details.getByText('未由 Lab 管理')).toBeVisible();
    fireEvent.click(openChannelSource(claude).getByRole('button', { name: '预览应用' }));
    const dialog = await screen.findByRole('dialog', { name: '应用到 Claude Code' });
    expect(await within(dialog).findByRole('region', { name: '字段差异' })).toBeVisible(); expect(within(dialog).getAllByText('C:\\qa\\home\\.claude\\settings.json')[0]).toBeVisible();
    const keyRow = within(dialog).getByText(/env.ANTHROPIC_API_KEY/).closest('li')!; expect(within(keyRow).getByText('已掩码')).toBeVisible(); expect(within(keyRow).getByText('新增')).toBeVisible();
    expect(within(within(dialog).getByText(/CLAUDE_CODE_USE_BEDROCK/).closest('li')!).getByText('true')).toBeVisible();
    expect(within(dialog).getByText(/确认后备份并更新这些字段/)).toBeVisible(); expect(within(dialog).getByText('普通终端也使用此配置；已运行会话不会自动重启。')).toBeVisible(); expect(within(dialog).queryByText(/也会使用这个文件/)).not.toBeInTheDocument();
    expect(state.requests.filter(request => request.path.endsWith('/apply'))).toHaveLength(0);
    fireEvent.click(within(dialog).getByRole('button', { name: '备份并应用' }));
    expect(await within(dialog).findByText('已写入渠道“合成 Anthropic”')).toBeVisible(); expect(within(dialog).getByText(RESTART_NOTE)).toBeVisible();
    await waitFor(() => expect(document.activeElement).toContainElement(within(dialog).getByText('已写入渠道“合成 Anthropic”'))); expect(within(dialog).getByText(/已修改 4 个字段，写入前已备份原文件/)).toBeVisible();
    const preview = state.requests.find(request => request.path === '/agents/claude/preview')!; const apply = state.requests.find(request => request.path === '/agents/claude/apply')!;
    expect(preview.body).toEqual({ action: 'apply', expected_version: '0', channel_id: 'channel-a', channel_version: '1', model: 'synthetic-model' });
    expect(apply.body).toEqual({ command_id: expect.stringMatching(/^command-/), expected_version: '0', preview_id: 'preview-1', confirm_native_write: true });
    fireEvent.click(within(dialog).getByRole('button', { name: '完成' }));
    const updated = screen.getByRole('article', { name: 'Claude Code 渠道' });
    await waitFor(() => expect(openDetails(updated).getByText('Lab 管理中 · 渠道 v1')).toBeVisible());
    expect(within(updated.querySelector('header')!).getByText('合成 Anthropic')).toBeVisible();
    expect(state.requests.every(request => !JSON.stringify(request).includes(SECRET))).toBe(true); expect(document.body.textContent).not.toContain(SECRET);
  });
  it('explains why a channel cannot be written into a runtime and offers only compatible ones', async () => {
    setup(backend => { backend.state.channels = [channel(), channel({ id: 'channel-chat', name: '合成 Chat', protocol: 'openai-chat', auth: 'bearer' })]; });
    const codex = openChannelSource(await card('Codex CLI')); expect(codex.getByRole('combobox', { name: '选择渠道' })).toHaveDisplayValue('合成 Anthropic（需调整）');
    expect(codex.getByText('Codex 只支持 OpenAI Responses 协议。')).toBeVisible(); expect(codex.getByRole('button', { name: '预览应用' })).toBeDisabled();
    fireEvent.change(codex.getByRole('combobox', { name: '选择渠道' }), { target: { value: 'channel-chat' } }); expect(codex.getByText('Codex 只支持 Responses；此渠道是 Chat Completions，不能应用。')).toBeVisible();
  });
  it('reports drift instead of overwriting and lets the user stop managing the fields', async () => {
    const { state } = setup(backend => { backend.state.applied.claude = applied('claude', { status: 'managed', version: '2', channel_id: 'channel-a', channel_version: '1' }); backend.state.drift.claude = true; });
    const claude = await card('Claude Code'); fireEvent.click(openDetails(claude).getByRole('button', { name: '恢复原配置' }));
    const dialog = await screen.findByRole('dialog', { name: '恢复 Claude Code 原配置' }); expect(await within(dialog).findByText('本机配置已在 Lab 外修改')).toBeVisible();
    expect(within(dialog).getByRole('button', { name: '恢复原配置' })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '停止管理…' }));
    const release = await screen.findByRole('dialog', { name: '停止由 Lab 管理 Claude Code 的渠道字段' }); expect(within(release).getByText(/不会读取或修改/)).toBeVisible();
    fireEvent.click(within(release).getByRole('button', { name: '确认停止管理' }));
    const updated = screen.getByRole('article', { name: 'Claude Code 渠道' });
    await waitFor(() => expect(openDetails(updated).getByText('已停止管理')).toBeVisible());
    expect(openDetails(updated).getByText('最后应用').nextElementSibling).toHaveTextContent('合成 Anthropic');
    expect(updated).toHaveFocus();
    expect(state.requests.find(request => request.path === '/agents/claude/release')!.body).toEqual({ command_id: expect.any(String), expected_version: '2', confirm_release: true });
    expect(state.requests.some(request => request.path.endsWith('/restore'))).toBe(false);
  });
  it('does not silently replace a deliberately selected channel when it disappears on refresh', async () => {
    const { state } = setup(backend => { backend.state.channels.push(channel({ id: 'alternate', name: '其他渠道' })); });
    const claude = await card('Claude Code'); fireEvent.change(openChannelSource(claude).getByRole('combobox', { name: '选择渠道' }), { target: { value: 'channel-a' } });
    state.channels = state.channels.filter(item => item.id !== 'channel-a'); fireEvent.click(screen.getByRole('button', { name: '刷新设置' }));
    expect(await within(claude).findByText('所选渠道已不存在，请重新选择。')).toBeVisible(); expect(within(claude).getByRole('button', { name: '预览应用' })).toBeDisabled();
    expect(state.requests.some(request => request.path.endsWith('/preview'))).toBe(false);
  });
  it('restores the original configuration after its own preview and confirmation', async () => {
    const { state } = setup(backend => { backend.state.applied.codex = applied('codex', { status: 'managed', version: '3', channel_id: 'channel-r', channel_version: '1' }); backend.state.channels = [channel({ id: 'channel-r', name: '合成 Responses', protocol: 'openai-responses', auth: 'bearer' })]; });
    const codex = await card('Codex CLI'); fireEvent.click(openDetails(codex).getByRole('button', { name: '恢复原配置' }));
    const dialog = await screen.findByRole('dialog', { name: '恢复 Codex CLI 原配置' }); expect(await within(dialog).findByText(/依赖 prismlab 提供方创建的 Codex 会话/)).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '恢复原配置' })); expect(await within(dialog).findByText('已恢复原配置')).toBeVisible();
    expect(state.requests.find(request => request.path === '/agents/codex/restore')!.body).toMatchObject({ expected_version: '3', confirm_native_write: true });
    fireEvent.click(within(dialog).getByRole('button', { name: '完成' }));
    const updated = screen.getByRole('article', { name: 'Codex CLI 渠道' });
    await waitFor(() => expect(openDetails(updated).getByText('已恢复原配置')).toBeVisible());
    expect(within(updated).getByText('使用本机已有的登录、模型与工具设置。')).toBeVisible();
    expect(updated).toHaveFocus();
  });
  it('retries a failed preview in place with current channel versions without writing any configuration', async () => {
    const { state } = setup(backend => backend.fail('POST /agents/claude/preview', 'network'));
    fireEvent.click(openChannelSource(await card('Claude Code')).getByRole('button', { name: '预览应用' })); const dialog = await screen.findByRole('dialog', { name: '应用到 Claude Code' });
    const retry = await within(dialog).findByRole('button', { name: '重新载入并预览' });
    expect(within(dialog).getByRole('button', { name: '备份并应用' })).toBeDisabled();
    state.channels = [channel({ version: '2' })]; fireEvent.click(retry);
    expect(await within(dialog).findByRole('region', { name: '字段差异' })).toBeVisible();
    expect(state.requests.filter(request => request.path === '/agents/claude/preview').at(-1)!.body).toMatchObject({ channel_version: '2', expected_version: '0' });
    expect(state.requests.some(request => request.path.endsWith('/apply') || request.path.endsWith('/restore'))).toBe(false);
  });
  it('re-previews an expired or changed target and keeps an unknown write reconcilable', async () => {
    const { state, fail } = setup();
    fail('POST /agents/claude/apply', errorResponse('preview_stale', 409));
    fireEvent.click(openChannelSource(await card('Claude Code')).getByRole('button', { name: '预览应用' })); const dialog = await screen.findByRole('dialog', { name: '应用到 Claude Code' });
    fireEvent.click(await within(dialog).findByRole('button', { name: '备份并应用' })); expect(await within(dialog).findByText('服务错误：preview_stale')).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: '备份并应用' })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '重新载入并预览' })); await waitFor(() => expect(state.requests.filter(request => request.path === '/agents/claude/preview')).toHaveLength(2));
    fail('POST /agents/claude/apply', (_, forward) => { forward(); return 'network'; });
    fireEvent.click(await within(dialog).findByRole('button', { name: '备份并应用' })); expect(await within(dialog).findByText('提交结果尚未确认')).toBeVisible();
    expect(within(dialog).getByRole('button', { name: '取消' })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '核对结果' })); expect(await within(dialog).findByText('已写入渠道“合成 Anthropic”')).toBeVisible();
    // The recorded receipt has no per-instance list: say where the prompt appears instead of inventing one.
    expect(within(dialog).getByText(RESTART_UNLISTED)).toBeVisible(); expect(within(dialog).getByText(TERMINAL_HINT)).toBeVisible(); expect(within(dialog).queryByRole('list', { name: '受影响的实例' })).not.toBeInTheDocument();
    const command = state.requests.filter(request => request.path === '/agents/claude/apply').at(-1)!.body as { command_id: string };
    expect(state.requests.at(-1)?.path).not.toBe('/agents/claude/apply'); expect(state.requests.some(request => request.path === `/operations/${command.command_id}`)).toBe(true);
  });
  it('retries the same unknown write unchanged, or drops it once the service has no record', async () => {
    const { state, fail } = setup(); fail('POST /agents/claude/apply', 'network', 'network');
    fireEvent.click(openChannelSource(await card('Claude Code')).getByRole('button', { name: '预览应用' })); const dialog = await screen.findByRole('dialog', { name: '应用到 Claude Code' });
    fireEvent.click(await within(dialog).findByRole('button', { name: '备份并应用' })); await within(dialog).findByText('提交结果尚未确认');
    fireEvent.click(within(dialog).getByRole('button', { name: '核对结果' })); expect(await within(dialog).findByText(/服务中没有这个命令的记录/)).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '重试同一请求' })); await waitFor(() => expect(state.requests.filter(request => request.path === '/agents/claude/apply')).toHaveLength(2));
    await within(dialog).findByText('提交结果尚未确认'); const [first, second] = state.requests.filter(request => request.path === '/agents/claude/apply'); expect(second.body).toEqual(first.body);
    fireEvent.click(within(dialog).getByRole('button', { name: '核对结果' })); fireEvent.click(await within(dialog).findByRole('button', { name: '放弃此请求' }));
    expect(within(dialog).queryByText('提交结果尚未确认')).not.toBeInTheDocument(); expect(within(dialog).getByRole('button', { name: '取消' })).toBeEnabled();
  });
  it.each([
    { operation: 'apply', entry: '预览应用', confirm: '备份并应用', status: 'Lab 管理中' },
    { operation: 'restore', entry: '恢复原配置', confirm: '恢复原配置', status: '已恢复原配置' },
    { operation: 'release', entry: '停止管理', confirm: '确认停止管理', status: '已停止管理' },
  ])('refreshes the native card after a lost $operation request is retried with a renewed connection', async ({ operation, entry, confirm, status }) => {
    const backend = agentConfigBackend(); const credentials: string[] = [];
    if (operation !== 'apply') backend.state.applied.claude = applied('claude', { status: 'managed', version: '1', channel_id: 'channel-a', channel_version: '1' });
    backend.fail(`POST /agents/claude/${operation}`, 'network');
    vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit) => { if (String(input).endsWith(`/agents/claude/${operation}`)) credentials.push(new Headers(init?.headers).get('Authorization')!); return backend.transport(input, init); });
    const { rerender } = render(<ChannelSettings token="old" connected/>);
    const claude = await card('Claude Code');
    openDetails(claude);
    if (operation === 'apply') openChannelSource(claude);
    fireEvent.click(within(claude).getByRole('button', { name: entry }));
    const dialog = await screen.findByRole('dialog'); if (operation !== 'release') await within(dialog).findByRole('region', { name: '字段差异' });
    fireEvent.click(within(dialog).getByRole('button', { name: confirm })); await within(dialog).findByText('提交结果尚未确认');
    rerender(<ChannelSettings token="new" connected/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '刷新设置' })).toBeEnabled());
    fireEvent.click(within(dialog).getByRole('button', { name: '重试同一请求' }));
    const statusDetails = screen.getByRole('article', { name: 'Claude Code 渠道' }).querySelector<HTMLElement>('.settings-writer-details')!;
    expect(await within(statusDetails).findByText(new RegExp(status))).toBeVisible();
    expect(credentials).toEqual(['Bearer old', 'Bearer new']);
    const attempts = backend.state.requests.filter(request => request.path === `/agents/claude/${operation}`);
    expect(attempts).toHaveLength(2); expect(attempts[1].body).toEqual(attempts[0].body);
  });
  it('shows an interrupted write, an outdated channel and disables write controls while pending reconciliation', async () => {
    const { fail } = setup(backend => {
      backend.state.applied.claude = applied('claude', { status: 'managed', version: '4', channel_id: 'channel-a', channel_version: '1', pending_write: true });
      backend.state.applied.codex = applied('codex', { status: 'managed', version: '2', channel_id: 'channel-a', channel_version: '1', pending_write: false });
      backend.state.channels = [channel({ version: '3' })];
    });
    const claude = await card('Claude Code'); expect(within(claude).getByText('渠道有更新，重新应用后生效。')).toBeVisible(); expect(within(claude).getByText(/上次写入尚未完成核对/)).toBeVisible();
    expect(within(claude).getByRole('button', { name: '预览应用' })).toBeDisabled();
    const claudeDetails = openDetails(claude);
    expect(claudeDetails.getByRole('button', { name: '恢复原配置' })).toBeDisabled();
    expect(claudeDetails.getByRole('button', { name: '停止管理' })).toBeDisabled();
    const codex = await card('Codex CLI');
    fail('POST /agents/codex/preview', errorResponse('busy', 503)); fireEvent.click(openDetails(codex).getByRole('button', { name: '恢复原配置' }));
    const dialog = await screen.findByRole('dialog', { name: '恢复 Codex CLI 原配置' }); expect(await within(dialog).findByText('上次写入尚未完成核对，暂时不能生成新的预览。')).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '取消' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('explains an invalid preview and a pending write found by reconciliation', async () => {
    const { fail } = setup(); fail('POST /agents/claude/preview', errorResponse('invalid_config', 400));
    fireEvent.click(openChannelSource(await card('Claude Code')).getByRole('button', { name: '预览应用' })); const dialog = await screen.findByRole('dialog', { name: '应用到 Claude Code' });
    expect(await within(dialog).findByText('服务错误：invalid_config')).toBeInTheDocument(); fireEvent.click(within(dialog).getByRole('button', { name: '关闭对话框' }));
    fail('POST /agents/claude/apply', 'network'); fail('GET /operations/', new Response(JSON.stringify({ kind: 'native_pending', receipt: { command_id: 'x', runtime: 'claude', applied_version: '1' } }), { status: 200 }));
    fireEvent.click(openChannelSource(await card('Claude Code')).getByRole('button', { name: '预览应用' })); const next = await screen.findByRole('dialog', { name: '应用到 Claude Code' });
    fireEvent.click(await within(next).findByRole('button', { name: '备份并应用' })); fireEvent.click(await within(next).findByRole('button', { name: '核对结果' }));
    expect(await within(next).findByText(/写入已开始但尚未完成核对/)).toBeVisible();
  });
  it('offers one-click restore when switching a managed Agent back to native account without countdown lockout', async () => {
    const { state } = setup(backend => {
      backend.state.applied.claude = applied('claude', { status: 'managed', version: '2', channel_id: 'channel-a', channel_version: '1' });
    });
    const claude = await card('Claude Code');
    fireEvent.click(within(claude).getByRole('button', { name: '使用 AI 提供商账户（原生登录）' }));
    fireEvent.click(within(claude).getByRole('button', { name: '切回原生账号（恢复配置）' }));
    const dialog = await screen.findByRole('dialog', { name: '恢复 Claude Code 原配置' });
    expect(await within(dialog).findByRole('region', { name: '字段差异' })).toBeVisible();
    expect(within(dialog).queryByText(/预览已过期/)).not.toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: '恢复原配置' })).toBeEnabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '恢复原配置' }));
    expect(await within(dialog).findByText('已恢复原配置')).toBeVisible();
    expect(state.requests.some(request => request.path === '/agents/claude/restore')).toBe(true);
  });
});

describe('restart effect of a confirmed write', () => {
  async function write(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void) {
    setup(prepare); fireEvent.click(openChannelSource(await card('Claude Code')).getByRole('button', { name: '预览应用' }));
    const dialog = await screen.findByRole('dialog', { name: '应用到 Claude Code' }); fireEvent.click(await within(dialog).findByRole('button', { name: '备份并应用' }));
    await within(dialog).findByText('已写入渠道“合成 Anthropic”'); return dialog;
  }
  it('lists the instances that need a restart or read the new configuration at their next start', async () => {
    const dialog = await write(); const list = within(dialog).getByRole('list', { name: '受影响的实例' });
    expect(within(within(list).getByText('研究项目 · Claude 主控').closest('li')!).getByText('需要重启')).toBeVisible();
    expect(within(within(list).getByText('研究项目 · Claude 备用').closest('li')!).getByText('下次启动生效')).toBeVisible();
    expect(within(dialog).getByText('相关实例需要重启')).toBeVisible(); expect(within(dialog).getByText(RESTART_NOTE)).toBeVisible();
    expect(within(dialog).getByText('未确认读取此次配置：研究项目 · Claude 私有登录')).toBeVisible(); expect(within(dialog).getByText(TERMINAL_HINT)).toBeVisible();
  });
  it('says when no open instance reads the file and names Projects that could not be told', async () => {
    const dialog = await write(backend => { backend.state.restart = restartSummary({ affected: [], unaffected: [], unavailable_projects: [{ project_id: 'p2', project_name: '另一个项目' }] }); });
    expect(within(dialog).getByText('已打开的项目中没有直接读取此配置的 Claude Code 实例。')).toBeVisible(); expect(within(dialog).queryByText(RESTART_NOTE)).not.toBeInTheDocument();
    expect(within(dialog).getByText('未能通知：另一个项目。请在相应对话中核对相关实例。')).toBeVisible(); expect(within(dialog).getByText('Lab 实例')).toBeVisible();
  });
  it('distinguishes identical instance IDs in two independent conversations of one Project', async () => {
    const dialog = await write(backend => { backend.state.restart = restartSummary({ affected: [
      { project_id: 'p', project_name: '研究项目', conversation_id: 'a', conversation_name: '实验', instance_id: 'same', instance_label: '协作助手', effect: 'restart_required' },
      { project_id: 'p', project_name: '研究项目', conversation_id: 'b', conversation_name: '写作', instance_id: 'same', instance_label: '协作助手', effect: 'next_start' },
    ] }); });
    const list = within(dialog).getByRole('list', { name: '受影响的实例' });
    expect(within(list).getAllByRole('listitem')).toHaveLength(2);
    expect(within(within(list).getByText('研究项目 · 实验 · 协作助手').closest('li')!).getByText('需要重启')).toBeVisible();
    expect(within(within(list).getByText('研究项目 · 写作 · 协作助手').closest('li')!).getByText('下次启动生效')).toBeVisible();
  });
});

describe('drift check', () => {
  it('runs a local check for the applied channel and reads its recorded result', async () => {
    const { state } = setup(backend => {
      backend.state.applied.claude = applied('claude', { status: 'managed', version: '2', channel_id: 'channel-a', channel_version: '1' });
      backend.state.checkOutcome = view => ({ ...view, state: 'failed', code: 'conditions_unknown', local_conditions: [{ code: 'native_configuration_and_drift', status: 'passed' }] });
    });
    const claude = await card('Claude Code'); const button = openDetails(claude).getByRole('button', { name: '检查外部修改' }); button.focus(); fireEvent.click(button);
    await waitFor(() => expect(button).toHaveAttribute('aria-disabled', 'true')); expect(button).toBeEnabled(); expect(button).toHaveFocus(); fireEvent.click(button);
    expect(await within(claude).findByText('本机配置与工作台记录一致。', {}, { timeout: 3000 })).toBeVisible();
    expect(state.requests.filter(request => request.path === '/checks')).toHaveLength(1); expect(button).not.toHaveAttribute('aria-disabled');
    expect(state.requests.find(request => request.path === '/checks')!.body).toMatchObject({ preview_id: null, confirm_network: false, request: { kind: 'local_conditions', runtime: 'claude', source: 'direct_local', channel_id: 'channel-a', channel_version: '1' } });
    state.checkOutcome = view => ({ ...view, state: 'failed', code: 'config_drift', local_conditions: [{ code: 'native_configuration_and_drift', status: 'blocked' }] });
    fireEvent.click(openDetails(claude).getByRole('button', { name: '检查外部修改' })); expect(await within(claude).findByText(/本机配置已被外部修改/, {}, { timeout: 3000 })).toBeVisible();
    state.checkOutcome = view => ({ ...view, state: 'failed', code: 'conditions_unknown', local_conditions: [{ code: 'native_configuration_and_drift', status: 'unknown' }] });
    fireEvent.click(openDetails(claude).getByRole('button', { name: '检查外部修改' })); expect(await within(claude).findByText(/暂时无法核对/, {}, { timeout: 3000 })).toBeVisible();
    state.checkOutcome = view => ({ ...view, state: 'failed', code: 'native_configuration_invalid', local_conditions: [{ code: 'native_configuration_and_drift', status: 'blocked' }] });
    fireEvent.click(openDetails(claude).getByRole('button', { name: '检查外部修改' })); expect(await within(claude).findByText(/本机配置损坏/, {}, { timeout: 3000 })).toBeVisible();
  });
});
