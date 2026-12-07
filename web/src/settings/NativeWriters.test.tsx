import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { agent, agentConfigBackend, applied, channel } from '../test/agentConfigFixtures';
import { json } from '../test/fixtures';
import ChannelSettings from './ChannelSettings';
import type { ConfigRuntime } from './types';

const extra = [['opencode', 'OpenCode'], ['pi', 'Pi'], ['kimi', 'Kimi Code'], ['qwen', 'Qwen Code']] as const;
function setup() {
  const backend = agentConfigBackend();
  for (const [id, name] of extra) {
    backend.state.catalog.agents.push(agent({ id, display_name: name, config_writer: id }));
    backend.state.applied[id] = applied(id, { target_path: `C:/user/${id}/settings.json`, current: { state: 'read', model: 'native-model', provider: 'native-provider', base_host: 'native.example' } });
  }
  backend.state.channels.push(channel({ id: 'chat', name: '兼容 API', protocol: 'openai-chat', auth: 'bearer' }));
  vi.stubGlobal('fetch', backend.transport);
  render(<ChannelSettings token="key" connected/>);
  return backend;
}
function select(name: string) {
  const navBtn = within(screen.getByRole('navigation', { name: '选择要配置的 Agent' })).getByRole('button', { name: new RegExp(`^${name}(?:\\s|$)`) });
  if (navBtn.getAttribute('aria-current') !== 'true') fireEvent.click(navBtn);
  const configTab = screen.getByRole('tab', { name: '配置' });
  if (configTab.getAttribute('aria-selected') !== 'true') fireEvent.click(configTab);
  return screen.getByRole('article', { name: `${name} 渠道` });
}
function openChannelSource(card: HTMLElement) {
  const button = within(card).getByRole('button', { name: '使用 API 渠道' });
  if (button.getAttribute('aria-pressed') !== 'true') fireEvent.click(button);
  return within(card);
}
const nonLoginStatus = (state: ReturnType<typeof agentConfigBackend>['state']) =>
  state.requests.filter(request => request.path !== '/api/v1/agent-runtimes/login-status');
afterEach(() => vi.unstubAllGlobals());

describe('native channel writers', () => {
  it('previews and explicitly confirms rollback of an interrupted Pi write', async () => {
    const backend = setup();
    backend.state.applied.pi.pending_write = true;
    backend.fail('POST /agents/pi/preview', json({ preview_id: 'pi-undo', runtime: 'pi', target_path: 'C:/user/pi/settings.json', additional_paths: ['C:/user/pi/models.json'], expected_version: '0', action: { action: 'rollback' }, changes: [], warnings: [], valid_for_seconds: 120 }));
    backend.fail('POST /agents/pi/rollback', json({ command_id: 'undo', runtime: 'pi', applied_version: '1', status: 'unmanaged', backup_id: 'backup', change: null }));
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
    const pi = select('Pi'); fireEvent.click(within(pi).getByRole('button', { name: '预览撤销' }));
    const dialog = await screen.findByRole('dialog', { name: '撤销 Pi 中断写入' });
    await within(dialog).findByText(/models\.json$/);
    expect(backend.state.requests.some(request => request.path.endsWith('/rollback'))).toBe(false);
    fireEvent.click(within(dialog).getByRole('button', { name: '确认撤销' }));
    expect(await within(dialog).findByText('已撤销中断的写入')).toBeVisible();
    expect(backend.state.requests.find(request => request.path.endsWith('/rollback'))?.body).toMatchObject({ preview_id: 'pi-undo', confirm_native_write: true });
  });

  it('selects any Agent directly inside the unified Agent 管理 workspace', async () => {
    setup(); fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
    expect(select('Qwen Code')).toBeVisible();
    expect(screen.getAllByRole('article')).toHaveLength(1);
  });
  it('loads all six writers and shows one readable configuration at a time', async () => {
    const { state } = setup();
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    const nav = await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
    expect(within(nav).getAllByRole('button')).toHaveLength(8);
    for (const [id, name] of extra) {
      const card = select(name);
      expect(screen.getAllByRole('article')).toHaveLength(1);
      const header = card.querySelector('header')!;
      expect(within(header).getByText('native-model')).toBeVisible();
      expect(within(header).getByText(/native-provider · native\.example/)).toBeVisible();
      expect(state.requests.some(request => request.path === `/agents/${id}/applied`)).toBe(true);
    }
    expect(nonLoginStatus(state).every(request => request.method === 'GET')).toBe(true);
  });

  it('preserves each Agent selection and opens a new chat channel with the matching native defaults', async () => {
    const { state } = setup();
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
    let pi = select('Pi'); fireEvent.change(openChannelSource(pi).getByRole('combobox', { name: '选择渠道' }), { target: { value: 'chat' } });
    const kimi = select('Kimi Code'); expect(openChannelSource(kimi).getByRole('combobox', { name: '选择渠道' })).toHaveValue('chat');
    fireEvent.click(openChannelSource(kimi).getByRole('button', { name: '新建渠道' }));
    const dialog = screen.getByRole('dialog', { name: '为 Kimi Code 新建渠道' });
    expect(within(dialog).getByRole('combobox', { name: '协议', hidden: true })).toHaveValue('openai-chat');
    expect(within(dialog).getByRole('combobox', { name: '认证方式', hidden: true })).toHaveValue('bearer');
    expect(within(dialog).getByText('更多设置').closest('summary')).toHaveTextContent('OpenAI Chat Completions');
    fireEvent.click(within(dialog).getByRole('button', { name: '取消' }));
    pi = select('Pi'); expect(openChannelSource(pi).getByRole('combobox', { name: '选择渠道' })).toHaveValue('chat');
    expect(nonLoginStatus(state).every(request => request.method === 'GET')).toBe(true);
  });

  it('shows both Pi files in the preview without applying the change', async () => {
    const backend = setup();
    backend.fail('POST /agents/pi/preview', json({ preview_id: 'pi-preview', runtime: 'pi' satisfies ConfigRuntime, target_path: 'C:/user/.pi/agent/settings.json', additional_paths: ['C:/user/.pi/agent/models.json'], expected_version: '0', action: { action: 'apply', channel_id: 'chat', channel_version: '1' }, changes: [], warnings: [], valid_for_seconds: 120 }));
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
    const card = select('Pi'); fireEvent.change(openChannelSource(card).getByRole('combobox', { name: '选择渠道' }), { target: { value: 'chat' } });
    fireEvent.click(openChannelSource(card).getByRole('button', { name: '预览应用' }));
    const dialog = await screen.findByRole('dialog', { name: '应用到 Pi' });
    await waitFor(() => expect(within(dialog).getByText(/models\.json$/)).toBeVisible());
    expect(within(dialog).getByText(/settings\.json$/)).toBeVisible();
    expect(backend.state.requests.some(request => request.path.endsWith('/apply'))).toBe(false);
  });
});
