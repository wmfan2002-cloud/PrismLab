import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { agent, applied, catalog, channel } from '../test/agentConfigFixtures';
import { json } from '../test/fixtures';
import AppPreferences from './AppPreferences';
import { AgentConfigApi } from './api';
import {
  PLANNED_SETTINGS_TABS,
  SETTINGS_CATALOG,
  SETTINGS_NAV_GROUPS,
  isPlannedSettingsTab,
  normalizeSettingsTab,
  resolveSettingId,
} from './catalog';
import { ChannelList } from './Channels';
import { MagpieChannelBanner } from './MagpieChannelBanner';
import { decodeAgentModelSource } from './magpieAndAccountsApi';
import { WriterCard } from './NativeWrite';
import {
  DEFAULT_PREFERENCES,
  DESKTOP_TRAY_READY,
  getAppPreferences,
  updateAppPreferences,
} from './preferences';
import { ProviderAccountsPanel } from './ProviderAccountsPanel';
import { WorkbenchToolsSettings } from './WorkbenchToolsSettings';

afterEach(() => {
  vi.unstubAllGlobals();
  window.localStorage.clear();
  updateAppPreferences({ ...DEFAULT_PREFERENCES, notifications: { ...DEFAULT_PREFERENCES.notifications } });
  delete window.__PRISMLAB_DESKTOP_TRAY_AVAILABLE__;
  delete window.__PRISMLAB_DESKTOP_PIN_AVAILABLE__;
  delete window.__PRISMLAB_DESKTOP_AWAKE_AVAILABLE__;
  window.dispatchEvent(new Event(DESKTOP_TRAY_READY));
});

describe('settings catalog consolidation', () => {
  it('organizes settings into 3 groups and 9 real sections without planned stub walls', () => {
    expect(SETTINGS_NAV_GROUPS).toHaveLength(3);
    expect(SETTINGS_NAV_GROUPS.flatMap(group => group.tabs)).toEqual([
      'general',
      'appearance',
      'shortcuts',
      'agents',
      'providers',
      'collaboration',
      'browser',
      'system',
      'about',
    ]);
    expect(PLANNED_SETTINGS_TABS.size).toBe(0);
    expect(isPlannedSettingsTab('browser')).toBe(false);
    expect(isPlannedSettingsTab('about')).toBe(false);
    expect(isPlannedSettingsTab('agents')).toBe(false);
    expect(SETTINGS_CATALOG.some(item => item.id === 'project-workbench')).toBe(false);
    expect(SETTINGS_CATALOG.some(item => item.planned)).toBe(false);
    expect(normalizeSettingsTab('writers')).toBe('agents');
    expect(normalizeSettingsTab('channels')).toBe('providers');
    expect(normalizeSettingsTab('team')).toBe('collaboration');
    expect(normalizeSettingsTab('reading')).toBe('appearance');
    expect(normalizeSettingsTab('notifications')).toBe('general');
    expect(normalizeSettingsTab('data')).toBe('system');
    expect(normalizeSettingsTab('usage')).toBe('general');
    expect(normalizeSettingsTab('network')).toBe('system');
    expect(normalizeSettingsTab('remote')).toBe('system');
    expect(normalizeSettingsTab('privacy')).toBe('system');
    expect(normalizeSettingsTab('unknown')).toBe('general');
    expect(resolveSettingId('close-to-tray')).toBe('close-behavior');
    expect(resolveSettingId('agent-directory')).toBe('agent-management');
  });
});

describe('AppPreferences sections', () => {
  it('renders 3-way closeBehavior control in general desktop settings alongside notifications and status bar', () => {
    window.__PRISMLAB_DESKTOP_TRAY_AVAILABLE__ = true;
    window.dispatchEvent(new Event(DESKTOP_TRAY_READY));
    render(<AppPreferences section="general"/>);

    expect(screen.getByRole('heading', { name: '常规与窗口' })).toBeVisible();
    const closeGroup = screen.getByRole('group', { name: '关闭窗口时' });
    const ask = within(closeGroup).getByRole('button', { name: '每次询问' });
    const tray = within(closeGroup).getByRole('button', { name: '最小化到托盘' });
    const quit = within(closeGroup).getByRole('button', { name: '直接退出' });

    expect(ask).toHaveAttribute('aria-pressed', 'true');
    expect(getAppPreferences().closeBehavior).toBe(DEFAULT_PREFERENCES.closeBehavior);

    fireEvent.click(tray);
    expect(tray).toHaveAttribute('aria-pressed', 'true');
    expect(getAppPreferences().closeBehavior).toBe('tray');
    expect(getAppPreferences().closeToTray).toBe(true);

    fireEvent.click(quit);
    expect(quit).toHaveAttribute('aria-pressed', 'true');
    expect(getAppPreferences().closeBehavior).toBe('quit');
    expect(getAppPreferences().closeToTray).toBe(false);

    expect(screen.getByRole('heading', { name: '通知与提示音' })).toBeVisible();
    expect(screen.getByRole('heading', { name: '工作台栏位' })).toBeVisible();
  });

  it('combines appearance, visual FX, and reading controls into the appearance section', () => {
    render(<AppPreferences section="appearance"/>);
    expect(screen.getByRole('heading', { name: '外观与阅读' })).toBeVisible();
    expect(screen.getByRole('heading', { name: '外观与显示' })).toBeVisible();
    expect(screen.getByRole('heading', { name: '视觉与动效' })).toBeVisible();
    expect(screen.getByRole('heading', { name: '阅读与对话' })).toBeVisible();

    fireEvent.click(within(screen.getByRole('group', { name: '输入框皮肤' })).getByRole('button', { name: '棱镜微光' }));
    expect(getAppPreferences().composerSkin).toBe('prism');
    expect(screen.getByRole('group', { name: '流光色板' })).toBeVisible();

    fireEvent.click(within(screen.getByRole('group', { name: '流光色板' })).getByRole('button', { name: '极光青紫' }));
    expect(getAppPreferences().visualFxPalette).toBe('aurora');

    fireEvent.click(screen.getByRole('switch', { name: '3D 任务粒子球' }));
    expect(getAppPreferences().progressOrb).toBe(true);

    fireEvent.click(screen.getByRole('switch', { name: '思考深度光谱渐变' }));
    expect(getAppPreferences().effortSpectrum).toBe(false);

    const visualFxSection = screen.getByRole('heading', { name: '视觉与动效' }).closest('.preference-section') as HTMLElement;
    fireEvent.click(within(visualFxSection).getByRole('button', { name: '恢复默认' }));
    expect(getAppPreferences().composerSkin).toBe(DEFAULT_PREFERENCES.composerSkin);
    expect(getAppPreferences().visualFxPalette).toBe(DEFAULT_PREFERENCES.visualFxPalette);
    expect(getAppPreferences().progressOrb).toBe(DEFAULT_PREFERENCES.progressOrb);
    expect(getAppPreferences().effortSpectrum).toBe(DEFAULT_PREFERENCES.effortSpectrum);
  });

  it('renders live built-in workbench tools status without planned stubs', async () => {
    const api = new AgentConfigApi('key', vi.fn<typeof fetch>().mockResolvedValue(json({
      detected: true,
      executable_name: 'msedge.exe',
      executable_path: 'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
      custom_path_override: false,
      allowed_origins_configured: true,
      tool_count: 12,
    })));
    render(<WorkbenchToolsSettings api={api} connected/>);
    expect(screen.getByRole('heading', { name: '内置浏览器与工具' })).toBeVisible();
    expect((await screen.findAllByText(/msedge\.exe/)).length).toBeGreaterThan(0);
    expect(screen.getByText(/12\s*个 Agent 浏览器工具随时就绪/)).toBeVisible();
    expect(screen.getByText('内置画板（Draw.io 无损画布 + Mermaid）')).toBeVisible();
    expect(screen.getByText('PDF 阅读、图表框选与证据标注')).toBeVisible();
    expect(screen.getByText('精选科研技能与实验协作')).toBeVisible();
    expect(screen.queryByText('即将支持')).not.toBeInTheDocument();
  });

  it('keeps system section focused on service and diagnostics without the removed project-workbench grid', () => {
    vi.stubGlobal('fetch', vi.fn(async () => json({ error: { code: 'not_found', message: 'not found' } }, 404)));
    const api = new ApiClient('key');
    render(
      <AppPreferences
        section="system"
        system={{
          api,
          connectionStatus: 'connected',
          active: true,
          hasActiveProject: true,
          onNavigateWorkbench: vi.fn(),
          onManageProjects: vi.fn(),
        }}
      />,
    );
    expect(screen.getByRole('heading', { name: '本地服务与诊断' })).toBeVisible();
    expect(screen.getByText('本地服务已连接')).toBeVisible();
    expect(screen.queryByRole('heading', { name: '工作台入口' })).not.toBeInTheDocument();
    expect(document.querySelector('[data-setting-id="project-workbench"]')).toBeNull();
  });
});

describe('MagpieChannelBanner', () => {
  it('renders official Magpie icon, gateway URL/key form, live model strip, and imports or syncs ONE selected protocol channel', async () => {
    const requests: { url: string; method: string; body?: unknown }[] = [];
    const tenModels = Array.from({ length: 10 }, (_, index) => ({
      id: index < 5 ? `claude-sonnet-4-${index}` : `gpt-5.${index}`,
      label: null,
      origin: 'remote' as const,
      observed_at: null,
    }));

    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? 'GET';
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      requests.push({ url, method, body });
      if (url.endsWith('/magpie/detect')) {
        return json({
          detected: true,
          running: true,
          config_dir: 'C:\\Users\\qa\\.config\\magpie',
          gateway_url: 'http://127.0.0.1:3425',
          anthropic_base_url: 'http://127.0.0.1:3425',
          openai_base_url: 'http://127.0.0.1:3425/v1',
          version: '0.9.2',
          models: tenModels,
          existing_channel_ids: ['channel-magpie-openai'],
          existing_protocols: ['openai-responses'],
          caller_key_configured: true,
          gateway_auth_hint: '已在 Magpie 设置调用密钥，请填写以同步模型列表。',
          detail: '本机 Magpie 网关已就绪。',
        });
      }
      if (url.endsWith('/magpie/import')) {
        return json({
          created: true,
          channel: channel({
            id: 'channel-magpie-1',
            name: '本机 Magpie (Anthropic)',
            preset_id: 'magpie-local',
            provider_label: '本机 Magpie',
            protocol: body.protocol,
            base_url: body.protocol === 'anthropic-messages' ? 'http://127.0.0.1:3435' : 'http://127.0.0.1:3435/v1',
            models: tenModels,
            default_model: tenModels[0].id,
          }),
        });
      }
      return json({ error: { code: 'not_found', message: 'not found' } }, 404);
    }));

    const onImported = vi.fn();
    const { container } = render(
      <MagpieChannelBanner
        token="key"
        connected
        onImported={onImported}
        onAdoptDraft={vi.fn()}
      />,
    );

    expect(await screen.findByText('运行中')).toBeVisible();
    expect(container.querySelector('[data-brand="magpie"] img[data-monochrome="true"]')).toBeTruthy();
    expect(screen.getByText('10 个模型')).toBeVisible();
    expect(screen.getByText('+2')).toBeVisible();

    const urlInput = screen.getByRole('textbox', { name: '网关地址' });
    expect(urlInput).toHaveValue('http://127.0.0.1:3425');

    const keyInput = screen.getByLabelText('网关密钥');
    expect(keyInput).toHaveAttribute('type', 'password');
    expect(keyInput).toHaveAttribute('autocomplete', 'off');
    expect(keyInput).toHaveAttribute('placeholder', '检测到 Magpie 调用密钥，请填入网关 API Key');

    // Default protocol is Anthropic (not yet synced) -> shows 导入为 Magpie 渠道
    expect(screen.getByRole('button', { name: '导入为 Magpie 渠道' })).toBeVisible();
    expect(screen.getByText('实际端点：')).toBeVisible();

    // Switching to OpenAI Responses (already in existing_protocols) switches CTA to 同步 Magpie 渠道 and updates endpoint preview
    const protocolGroup = screen.getByRole('group', { name: 'Magpie 接口协议' });
    fireEvent.click(within(protocolGroup).getByRole('button', { name: 'OpenAI Responses' }));
    expect(screen.getByRole('button', { name: '同步 Magpie 渠道' })).toBeVisible();
    expect(screen.getByText('http://127.0.0.1:3425/v1')).toBeVisible();

    // Switch back to Anthropic, edit gateway URL and enter API Key, then import
    fireEvent.click(within(protocolGroup).getByRole('button', { name: 'Anthropic' }));
    fireEvent.change(urlInput, { target: { value: 'http://127.0.0.1:3435' } });
    fireEvent.change(keyInput, { target: { value: 'mp-secret-token' } });
    fireEvent.click(screen.getByRole('button', { name: '导入为 Magpie 渠道' }));

    await waitFor(() => expect(onImported).toHaveBeenCalledWith(expect.objectContaining({
      imported: true,
      channel_id: 'channel-magpie-1',
      protocol: 'anthropic-messages',
    })));
    expect(requests.find(item => item.url.endsWith('/magpie/import'))?.body).toMatchObject({
      protocol: 'anthropic-messages',
      api_key: 'mp-secret-token',
      base_url: 'http://127.0.0.1:3435',
      command_id: expect.stringMatching(/^command-/),
    });
    expect(keyInput).toHaveValue('');
    expect(screen.getByRole('button', { name: '同步 Magpie 渠道' })).toBeVisible();
  });

  it('tracks live channel deletion, blocks empty URL submission, and translates raw magpie-prismlab hint', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith('/magpie/detect')) {
        return json({
          detected: true,
          running: true,
          gateway_url: 'http://127.0.0.1:3425',
          existing_channel_ids: ['channel-magpie-live'],
          existing_protocols: ['anthropic-messages'],
          gateway_auth_hint: 'magpie-prismlab',
          models: [{ id: 'claude-sonnet-4-6', label: 'Claude Sonnet 4.6' }],
          notices: [],
        });
      }
      return json({ error: { code: 'not_found', message: 'not found' } }, 404);
    }));
    const magpieChannel = channel({
      id: 'channel-magpie-live',
      name: '本机 Magpie (Anthropic)',
      preset_id: 'magpie-local',
      provider_label: '本机 Magpie',
      protocol: 'anthropic-messages',
      base_url: 'http://127.0.0.1:3425',
    });
    const { rerender } = render(
      <MagpieChannelBanner
        token="key"
        connected
        channels={[magpieChannel]}
        onImported={vi.fn()}
        onAdoptDraft={vi.fn()}
      />,
    );
    expect(await screen.findByText('运行中')).toBeVisible();
    expect(screen.queryByText('magpie-prismlab')).not.toBeInTheDocument();
    expect(screen.getByText('留空时自动使用本机默认调用令牌。')).toBeVisible();
    expect(screen.getByRole('button', { name: '同步 Magpie 渠道' })).toBeVisible();

    rerender(
      <MagpieChannelBanner
        token="key"
        connected
        channels={[]}
        onImported={vi.fn()}
        onAdoptDraft={vi.fn()}
      />,
    );
    expect(screen.getByRole('button', { name: '导入为 Magpie 渠道' })).toBeEnabled();

    fireEvent.change(screen.getByRole('textbox', { name: '网关地址' }), { target: { value: '   ' } });
    expect(screen.getByRole('button', { name: '导入为 Magpie 渠道' })).toBeDisabled();
  });

  it('filters out Magpie drafts in secondary native import and deduplicates non-Magpie endpoints', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith('/magpie/detect')) {
        return json({
          detected: true,
          running: true,
          gateway_url: 'http://127.0.0.1:3425',
          models: [],
          notices: [],
        });
      }
      if (url.endsWith('/native-drafts')) {
        return json({
          items: [
            {
              runtime: 'claude',
              drafts: [
                {
                  source_id: 'claude-magpie',
                  name: 'Claude Magpie',
                  provider_label: 'Anthropic',
                  protocol: 'anthropic-messages',
                  base_url: 'http://127.0.0.1:3425',
                  suggested_auth: 'x-api-key',
                  models: [],
                  default_model: null,
                },
                {
                  source_id: 'claude-proxy',
                  name: '独立代理',
                  provider_label: 'Anthropic',
                  protocol: 'anthropic-messages',
                  base_url: 'https://proxy.example/anthropic/',
                  suggested_auth: 'x-api-key',
                  models: [{ id: 'claude-sonnet-4-5', label: null, origin: 'manual', observed_at: null }],
                  default_model: 'claude-sonnet-4-5',
                  key_mask: 'sk-••••',
                },
              ],
              notices: [],
            },
            {
              runtime: 'codex',
              drafts: [
                {
                  source_id: 'codex-magpie',
                  name: 'Codex Magpie',
                  provider_label: 'OpenAI',
                  protocol: 'openai-responses',
                  base_url: 'http://localhost:3425/v1',
                  suggested_auth: 'bearer',
                  models: [],
                  default_model: null,
                },
                {
                  source_id: 'claude-proxy-dup',
                  name: '重复代理条目',
                  provider_label: 'Anthropic',
                  protocol: 'anthropic-messages',
                  base_url: 'https://proxy.example/anthropic',
                  suggested_auth: 'x-api-key',
                  models: [{ id: 'claude-opus-4', label: null, origin: 'manual', observed_at: null }],
                  default_model: null,
                },
              ],
              notices: [],
            },
          ],
          notices: [],
        });
      }
      return json({ error: { code: 'not_found', message: 'not found' } }, 404);
    }));

    const onAdoptDraft = vi.fn();
    render(
      <MagpieChannelBanner
        token="key"
        connected
        onImported={vi.fn()}
        onAdoptDraft={onAdoptDraft}
      />,
    );

    expect(await screen.findByText('运行中')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /从其他本机配置导入/ }));
    expect(await screen.findByText('独立代理')).toBeVisible();
    expect(screen.queryByText('Claude Magpie')).not.toBeInTheDocument();
    expect(screen.queryByText('Codex Magpie')).not.toBeInTheDocument();
    expect(screen.queryByText('重复代理条目')).not.toBeInTheDocument();
    expect(screen.getByText(/2 个模型/)).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '填入新建渠道' }));
    expect(onAdoptDraft).toHaveBeenCalledWith(expect.objectContaining({
      source_id: 'claude-proxy',
      name: '独立代理',
    }));
  });

  it('shows calm hint when all local agent drafts point to local Magpie or backend returns magpie_drafts_collapsed', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith('/magpie/detect')) {
        return json({
          detected: true,
          running: false,
          config_dir: 'C:\\Users\\qa\\.config\\magpie',
          gateway_url: 'http://127.0.0.1:3425',
          models: [],
          notices: [],
        });
      }
      if (url.endsWith('/native-drafts')) {
        return json({
          items: [],
          notices: ['magpie_drafts_collapsed'],
        });
      }
      return json({ error: { code: 'not_found', message: 'not found' } }, 404);
    }));

    render(
      <MagpieChannelBanner
        token="key"
        connected
        onImported={vi.fn()}
        onAdoptDraft={vi.fn()}
      />,
    );

    expect(await screen.findByText('已检测到本机 Magpie 配置，启动 Magpie 网关后即可一键接入。')).toBeVisible();
    expect(screen.getByRole('button', { name: '导入为 Magpie 渠道' })).toBeDisabled();

    fireEvent.click(screen.getByRole('button', { name: /从其他本机配置导入/ }));
    expect(await screen.findByText('检测到本机 Agent 配置均指向本机 Magpie 网关，直接使用上方一键接入即可。')).toBeVisible();
    expect(screen.queryByText('magpie_drafts_collapsed')).not.toBeInTheDocument();
  });
});

describe('ChannelList brand icons and reusable store display', () => {
  it('renders official Magpie icon for Magpie channels, vendor brand icons for model channels, and usage chips', () => {
    const magpieChan = channel({
      id: 'ch-magpie',
      name: '本机 Magpie',
      preset_id: 'magpie-local',
      provider_label: '本机 Magpie',
      protocol: 'anthropic-messages',
      base_url: 'http://127.0.0.1:3425',
      models: [{ id: 'claude-sonnet-4-5', label: null, origin: 'remote', observed_at: null }],
      default_model: 'claude-sonnet-4-5',
    });
    const deepseekChan = channel({
      id: 'ch-ds',
      name: 'DeepSeek 官方',
      preset_id: null,
      provider_label: 'DeepSeek',
      protocol: 'openai-chat',
      base_url: 'https://api.deepseek.com/v1',
      auth: 'bearer',
      key_mask: 'sk-••••',
      models: [{ id: 'deepseek-chat', label: null, origin: 'manual', observed_at: null }],
      default_model: 'deepseek-chat',
    });
    const customChan = channel({
      id: 'ch-custom',
      name: '自建中转',
      preset_id: null,
      provider_label: '内部网关',
      protocol: 'openai-responses',
      base_url: 'https://relay.internal/v1',
      auth: 'bearer',
      key_mask: null,
      models: [],
      default_model: null,
    });

    const { container } = render(
      <ChannelList
        channels={[magpieChan, deepseekChan, customChan]}
        usage={id => (id === 'ch-magpie' ? ['Claude Code'] : [])}
        connected
        selectedId="ch-magpie"
        onSelect={vi.fn()}
        onCreate={vi.fn()}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onTest={vi.fn()}
        onUse={vi.fn()}
      />,
    );

    const magpieRow = screen.getByRole('article', { name: '渠道 本机 Magpie' });
    expect(magpieRow.querySelector('[data-brand="magpie"]')).toBeTruthy();
    expect(within(magpieRow).getByText('已保存密钥')).toBeVisible();
    expect(within(magpieRow).getByText('使用中')).toBeVisible();
    expect(within(magpieRow).getByText('Claude Code')).toBeVisible();
    const detail = screen.getByRole('region', { name: '渠道详情 本机 Magpie' });
    expect(within(detail).getByText('Claude Code 使用中')).toBeVisible();

    const dsRow = screen.getByRole('article', { name: '渠道 DeepSeek 官方' });
    expect(dsRow.querySelector('[data-brand="deepseek"]')).toBeTruthy();

    const customRow = screen.getByRole('article', { name: '渠道 自建中转' });
    expect(customRow.querySelector('[data-brand]')).toBeNull();
    expect(within(customRow).getByText('未保存密钥')).toBeVisible();
    expect(container.querySelector('.channel-detail [data-brand="magpie"]')).toBeTruthy();
  });
});

describe('ProviderAccountsPanel', () => {
  it('separates native CLI/OAuth provider accounts from API-only vendors, covers all 26 runtimes, and links to API channels', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith('/provider-accounts')) {
        return json({
          items: [
            {
              id: 'claude',
              provider_id: 'anthropic',
              provider_label: 'Anthropic / Claude',
              runtimes: ['claude'],
              auth_kind: 'native_cli',
              status: 'signed_in',
              active_source: 'channel',
              active_channel_id: 'channel-a',
              active_channel_name: '合成 Anthropic',
              active_base_url: 'https://synthetic.example/anthropic',
              active_model: 'claude-sonnet-4-5',
              can_use_api_channel: true,
              login_command: 'claude auth login',
              detail: '当前使用 API 渠道。',
            },
            {
              id: 'codex',
              provider_id: 'openai',
              provider_label: 'OpenAI / ChatGPT',
              runtimes: ['codex'],
              auth_kind: 'native_cli',
              status: 'signed_out',
              active_source: 'native_account',
              active_channel_id: null,
              active_channel_name: null,
              active_base_url: null,
              active_model: null,
              can_use_api_channel: true,
              login_command: 'codex login',
              detail: '未登录。',
            },
            {
              id: 'hermes',
              provider_id: 'hermes',
              provider_label: 'Hermes Agent 账户',
              runtimes: ['hermes'],
              auth_kind: 'native_cli',
              status: 'signed_in',
              active_source: 'native_account',
              login_command: null,
              detail: '已登录。',
            },
            {
              id: 'omp',
              provider_id: 'omp',
              provider_label: 'OMP 原生提供商账户',
              runtimes: ['omp'],
              auth_kind: 'native_cli',
              status: 'unknown',
              login_command: null,
              detail: '本机默认。',
            },
            {
              id: 'snow',
              provider_id: 'snow',
              provider_label: 'Snow CLI 本地配置档',
              runtimes: ['snow'],
              auth_kind: 'native_cli',
              status: 'unknown',
              login_command: null,
              detail: '本机默认。',
            },
            {
              id: 'amp',
              provider_id: 'amp',
              provider_label: 'Amp 账户',
              runtimes: ['amp'],
              auth_kind: 'native_cli',
              status: 'unknown',
              login_command: null,
              detail: '本机默认。',
            },
          ],
        });
      }
      if (url.endsWith('/api/v1/agent-runtimes/login-status')) {
        return json({ items: [] });
      }
      if (url.includes('/antigravity/auth')) {
        return json({
          runtime: 'antigravity',
          version: '1',
          mode: 'google_account',
          resolved: 'google_account',
          resolution: 'native_login',
          local_config: {
            source: 'none',
            model: null,
            models: 0,
            endpoint: null,
            endpoint_reason: 'none',
            key_mask: null,
          },
          hot_reload: 'requires_restart',
        });
      }
      if (url.includes('/antigravity/oauth')) {
        return json({
          flow_id: null,
          phase: 'idle',
          authorization_url: null,
          error_code: null,
          message: null,
        });
      }
      return json({ error: { code: 'not_found', message: 'not found' } }, 404);
    }));

    const cat = catalog();
    cat.agents.push(agent({ id: 'antigravity', display_name: 'Antigravity', config_writer: 'none' }));
    const onOpenChannels = vi.fn();
    const onOpenAgent = vi.fn();

    render(
      <ProviderAccountsPanel
        token="key"
        api={new AgentConfigApi('key')}
        runtimeApi={new ApiClient('key')}
        catalog={cat}
        applied={{
          claude: applied('claude', { status: 'managed', version: '2', channel_id: 'channel-a', channel_version: '1' }),
          codex: applied('codex'),
        }}
        channels={[channel()]}
        connected
        onOpenChannels={onOpenChannels}
        onOpenAgent={onOpenAgent}
      />,
    );

    const claudeCard = await screen.findByRole('article', { name: 'Anthropic / Claude' });
    expect(within(claudeCard).getByText('API 渠道接管')).toBeVisible();
    expect(within(claudeCard).queryByText('已登录')).not.toBeInTheDocument();
    expect(await within(claudeCard).findByText('https://synthetic.example/anthropic')).toBeVisible();
    expect(await within(claudeCard).findByText('claude-sonnet-4-5')).toBeVisible();
    fireEvent.click(within(claudeCard).getByRole('button', { name: '管理 Agent 路由' }));
    expect(onOpenAgent).toHaveBeenCalledWith('claude');

    const openaiCard = screen.getByRole('article', { name: 'OpenAI / ChatGPT' });
    expect(await within(openaiCard).findByText('未登录')).toBeVisible();

    // All 4 previously uncategorized backend runtimes map cleanly into the two groups
    expect(screen.getByRole('article', { name: 'Hermes Agent 账户' })).toBeVisible();
    expect(screen.getByRole('article', { name: 'OMP 原生提供商账户' })).toBeVisible();
    expect(screen.getByRole('article', { name: 'Snow CLI 本地配置档' })).toBeVisible();
    expect(screen.getByRole('article', { name: 'Amp 账户' })).toBeVisible();

    // API-only vendors are removed from provider rows and redirected via the calm footer callout
    expect(screen.queryByRole('article', { name: /智谱 GLM/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('article', { name: /火山引擎/ })).not.toBeInTheDocument();
    const callout = screen.getByLabelText('纯 API Key 服务说明');
    expect(within(callout).getByText(/智谱 GLM、火山方舟、DeepSeek API 或第三方中转站等纯 API Key 服务/)).toBeVisible();
    fireEvent.click(within(callout).getByRole('button', { name: '前往 API 渠道' }));
    expect(onOpenChannels).toHaveBeenCalledTimes(1);

    const agCard = screen.getByRole('article', { name: 'Google / Antigravity' });
    expect(agCard).toBeVisible();
    expect(within(agCard).getByRole('heading', { name: 'Google / Antigravity' })).toBeVisible();
  });

  it('shows external Magpie override with official bird icon and never treats API-key login probes as official subscription sign-in', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith('/provider-accounts')) {
        return json({
          items: [
            {
              id: 'claude',
              provider_id: 'anthropic',
              provider_label: 'Anthropic / Claude 账户',
              runtimes: ['claude'],
              auth_kind: 'native_cli',
              status: 'overridden_by_channel',
              active_source: 'magpie',
              active_channel_id: null,
              active_channel_name: '本机 Magpie',
              active_base_url: 'http://127.0.0.1:3425',
              active_model: 'claude-sonnet-4-5',
              login_command: 'claude auth login',
              detail: '当前本机配置正通过本机 Magpie 网关提供模型，未使用官方订阅账户。',
            },
            {
              id: 'codex',
              provider_id: 'openai',
              provider_label: 'OpenAI / ChatGPT 账户',
              runtimes: ['codex'],
              auth_kind: 'native_cli',
              status: 'signed_out',
              active_source: 'native_account',
              active_channel_id: null,
              active_channel_name: null,
              login_command: 'codex login',
              detail: '未检测到本机原生登录记录。',
            },
          ],
        });
      }
      if (url.includes('/api/v1/agent-runtimes/login')) {
        return json({
          items: [
            { runtime: 'claude', login: { state: 'unknown' } },
            { runtime: 'codex', login: { state: 'logged_in', method: 'key' } },
          ],
        });
      }
      if (url.includes('/antigravity/auth')) {
        return json({
          runtime: 'antigravity',
          version: '1',
          mode: 'google_account',
          resolved: 'google_account',
          resolution: 'native_login',
          local_config: { source: 'none', model: null, models: 0, endpoint: null, endpoint_reason: 'none', key_mask: null },
          hot_reload: 'requires_restart',
        });
      }
      if (url.includes('/antigravity/oauth')) {
        return json({ flow_id: null, phase: 'idle', authorization_url: null, error_code: null, message: null });
      }
      return json({ error: { code: 'not_found', message: 'not found' } }, 404);
    }));

    const cat = catalog();
    render(
      <ProviderAccountsPanel
        token="key"
        api={new AgentConfigApi('key')}
        runtimeApi={new ApiClient('key')}
        catalog={cat}
        applied={{ claude: applied('claude'), codex: applied('codex') }}
        channels={[]}
        connected
        onOpenAgent={vi.fn()}
        onOpenChannels={vi.fn()}
      />,
    );

    const claudeCard = await screen.findByRole('article', { name: 'Anthropic / Claude 账户' });
    expect(within(claudeCard).getByText('本机 Magpie 接管')).toBeVisible();
    expect(claudeCard.querySelector('[data-brand="magpie"]')).toBeTruthy();
    expect(within(claudeCard).queryByText('已登录')).not.toBeInTheDocument();
    expect(within(claudeCard).getByText('http://127.0.0.1:3425')).toBeVisible();
    expect(within(claudeCard).getByText('claude-sonnet-4-5')).toBeVisible();
    expect(within(claudeCard).getAllByText('当前本机配置正通过本机 Magpie 网关提供模型，未使用官方订阅账户。')).toHaveLength(1);

    // Even when CLI login probe reports `state: 'logged_in'` via API key (`method: 'key'`),
    // the official provider account row must not misreport official subscription sign-in.
    const codexCard = await screen.findByRole('article', { name: 'OpenAI / ChatGPT 账户' });
    expect(within(codexCard).getByText('未登录')).toBeVisible();
    expect(within(codexCard).queryByText('已登录')).not.toBeInTheDocument();
  });
});

describe('Claude external Magpie and custom API WriterCard display', () => {
  it('selects API channel mode and labels external Magpie / custom API accurately instead of 原生账号 / Anthropic', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith('/agents/claude/models')) {
        return json({
          runtime: 'claude',
          display_name: 'Claude Code',
          config_writer: 'claude',
          default_model: 'txy-magpie/auto/deepseek-v4.1-flash[1m]',
          default_thinking: null,
          notices: [],
          controls: null,
          items: [],
        });
      }
      if (url.endsWith('/agents/claude/native-channel-drafts')) {
        return json({
          runtime: 'claude',
          target_path: 'C:\\Users\\test\\.claude\\settings.json',
          additional_paths: [],
          drafts: [
            {
              source_id: 'native-claude-1',
              name: 'Anthropic',
              provider_label: 'Anthropic',
              protocol: 'anthropic-messages',
              base_url: 'http://127.0.0.1:3435',
              suggested_auth: 'x-api-key',
              auth_observed: 'present',
              key_mask: '••••3435',
              models: [],
              default_model: 'txy-magpie/auto/deepseek-v4.1-flash[1m]',
            },
          ],
          notices: [],
        });
      }
      return json({ error: { code: 'not_found', message: 'not found' } }, 404);
    }));

    const magpieSource = decodeAgentModelSource({
      runtime: 'claude',
      mode: 'api_channel',
      source: 'magpie',
      provider_account_id: null,
      channel_id: null,
      channel_name: '本机 Magpie',
      base_url: 'http://127.0.0.1:3435',
      active_model: 'txy-magpie/auto/deepseek-v4.1-flash[1m]',
      detail: '当前本机配置正通过本机 Magpie 网关提供模型，未使用官方订阅账户。',
    }, 'claude');

    const { rerender } = render(
      <WriterCard
        api={new AgentConfigApi('key')}
        runtime="claude"
        agentName="Claude Code"
        applied={applied('claude', {
          current: { state: 'read', model: 'txy-magpie/auto/deepseek-v4.1-flash[1m]', provider: 'anthropic-messages', base_host: '127.0.0.1' },
        })}
        channels={[]}
        modelSource={magpieSource}
        connected
        onChanged={vi.fn()}
      />,
    );

    const card = screen.getByRole('article', { name: 'Claude Code 渠道' });
    expect(within(card).getAllByText('本机 Magpie').length).toBeGreaterThanOrEqual(1);
    expect(card.querySelector('[data-brand="magpie"]')).toBeTruthy();
    expect(within(card).queryByText('原生账号')).not.toBeInTheDocument();
    expect(within(card).getByRole('button', { name: '使用 API 渠道' })).toHaveAttribute('aria-pressed', 'true');
    await waitFor(() => expect(within(card).getByText('http://127.0.0.1:3435')).toBeVisible());
    expect(within(card).queryByText('Anthropic')).not.toBeInTheDocument();

    const customSource = decodeAgentModelSource({
      runtime: 'claude',
      mode: 'api_channel',
      source: 'custom_api',
      provider_account_id: null,
      channel_id: null,
      channel_name: null,
      base_url: 'https://native.example',
      active_model: 'custom-claude',
      detail: '当前本机配置正通过自定义 API（native.example）提供模型，未使用官方订阅账户。',
    }, 'claude');

    rerender(
      <WriterCard
        api={new AgentConfigApi('key')}
        runtime="claude"
        agentName="Claude Code"
        applied={applied('claude', {
          current: { state: 'read', model: 'custom-claude', provider: 'anthropic-messages', base_host: 'native.example' },
        })}
        channels={[]}
        modelSource={customSource}
        connected
        onChanged={vi.fn()}
      />,
    );

    expect(within(card).getAllByText('自定义 API').length).toBeGreaterThanOrEqual(1);
    expect(within(card).queryByText('原生账号')).not.toBeInTheDocument();
    expect(within(card).queryByText('Anthropic')).not.toBeInTheDocument();
  });
});
