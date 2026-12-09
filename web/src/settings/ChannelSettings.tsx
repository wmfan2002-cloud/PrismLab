import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import {
  ArrowLeft,
  ArrowUpRight,
  Bot,
  Check,
  ChevronDown,
  Code2,
  Compass,
  FolderOpen,
  Gauge,
  Info,
  Keyboard,
  KeyRound,
  Languages,
  Network,
  Palette,
  Plus,
  Puzzle,
  RefreshCw,
  Search,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Users,
  Waypoints,
  X,
} from 'lucide-react';
import { ApiClient, newId, type ApiError } from '../api';
import { useLabActivity, useLabNavigationBlocked } from '../labActivity';
import { Button, IconButton, InlineLoading, Notice, ToastHost, publishToast } from '../ui';
import { AgentConfigApi, type AgentConfigError } from './api';
import { AgentManagementView } from './AgentManagementView';
import AppPreferences, { type AppPreferencesSection, type AppPreferencesSystemProps } from './AppPreferences';
import {
  DEVELOPER_SETTINGS_CATALOG,
  SETTINGS_CATALOG,
  SETTING_TAB_LABELS,
  getSettingsNavGroups,
  isDeveloperSettingsTab,
  normalizeSettingsTab,
  resolveSettingId,
  searchSettings,
  type AnySettingsTab,
  type SettingsLocation,
  type SettingsTab,
} from './catalog';
import { ChannelForm } from './ChannelForm';
import { ChannelList, DeleteChannelDialog } from './Channels';
import { CheckDialog } from './CheckDialog';
import { DeveloperRoadmapSettings } from './DeveloperRoadmapSettings';
import { ErrorNotice } from './ErrorNotice';
import { PROTOCOL, RUNTIME, UNAVAILABLE_REASON } from './labels';
import LocalBackups from './LocalBackups';
import { MagpieChannelBanner } from './MagpieChannelBanner';
import type { NativeChannelDraftItem } from './magpieAndAccountsApi';
import { getAppPreferences, useAppPreferences, useIsDesktopShell } from './preferences';
import { ProviderAccountsPanel } from './ProviderAccountsPanel';
import StorageLocations from './StorageLocations';
import TeamCollaborationSettings from './TeamCollaborationSettings';
import type { ChannelModel, ChannelView, ConfigRuntime } from './types';
import { useAgentConfig, writerRuntimes } from './useAgentConfig';
import { AboutSettingsSection, WorkbenchToolsSettings } from './WorkbenchToolsSettings';
import PageActions from '../shell/PageActions';

type Tab = SettingsTab;
type ProvidersSubTab = 'accounts' | 'channels';
type WriterTarget = { runtime: ConfigRuntime; name: string };

const TAB_ICONS: Record<Tab, typeof KeyRound> = {
  general: SlidersHorizontal,
  appearance: Palette,
  shortcuts: Keyboard,
  agents: Bot,
  providers: KeyRound,
  collaboration: Users,
  browser: Compass,
  system: Server,
  about: Info,
  'dev-roadmap': Code2,
  'dev-usage': Gauge,
  'dev-extensions': Puzzle,
  'dev-workspaces': FolderOpen,
  'dev-network': Network,
  'dev-remote': Waypoints,
  'dev-privacy': ShieldCheck,
  'dev-i18n': Languages,
};

const PREFERENCE_ONLY_TABS = new Set<Tab>(['general', 'appearance', 'shortcuts']);

function isEditableElement(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return Boolean(node.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]'));
}

function draftToInitialChannel(draft: NativeChannelDraftItem): ChannelView {
  return {
    id: newId('channel'),
    version: '0',
    name: draft.name,
    preset_id: null,
    provider_label: draft.provider_label,
    protocol: draft.protocol,
    base_url: draft.base_url,
    auth: draft.suggested_auth,
    key_mask: null,
    models: draft.models,
    default_model: draft.default_model,
  };
}

/**
 * Antumi / Orca inspired full-window left-nav takeover Settings workspace:
 * 4 clean groups · 15 cohesive pages:
 * - 通用与界面: 常规与窗口 / 外观与阅读 / 快捷键 / 用量与额度
 * - 智能体与模型: Agent 管理 / 模型与服务商 (AI 提供商账户 + API 渠道) / 协作偏好 / 插件与扩展
 * - 工作区与连接: 工作区与清理 / 网络与代理 / 内置浏览器 / 远程连接与 SSH
 * - 系统与安全: 隐私与安全 / 系统与数据 (本地服务与诊断 + 备份与恢复 + 存储位置) / 关于与更新
 *
 * `onFailure` receives only connection-level failures (401, unreachable service); an unavailable channel service
 * stays scoped to native tabs and never disrupts the rest of Lab.
 */
const FULL_PAGE_SETTING_IDS = new Set([
  'agent-management',
  'provider-accounts',
  'channels',
  'collaboration-team',
  'builtin-browser',
  'about-updates',
  'shortcuts',
  'dev-roadmap',
  'dev-usage',
  'dev-extensions',
  'dev-workspaces',
  'dev-network',
  'dev-remote',
  'dev-privacy',
  'dev-i18n',
]);

export default function ChannelSettings({
  token,
  connected,
  onFailure,
  initialRuntime,
  initialTab,
  projectId,
  onOpenResources,
  onClose,
  location,
  systemProps,
}: {
  token: string;
  connected: boolean;
  onFailure?: (error: ApiError) => void;
  initialRuntime?: ConfigRuntime;
  initialTab?: AnySettingsTab;
  projectId?: string;
  onOpenResources?: () => void;
  onClose?: () => void;
  location?: SettingsLocation;
  systemProps?: AppPreferencesSystemProps;
}) {
  const active = useLabActivity();
  const api = useMemo(() => new AgentConfigApi(token), [token]);
  const runtimeApi = useMemo(() => new ApiClient(token), [token]);
  const forward = useMemo(
    () => (error: AgentConfigError) => {
      if (error.status === 401 || error.status === 0) onFailure?.(error);
    },
    [onFailure],
  );
  const config = useAgentConfig(api, active, forward);
  const { state, data } = config;

  const { preferences, update: updatePreferences } = useAppPreferences();
  const developerMode = preferences.developerMode;
  const navGroups = useMemo(() => getSettingsNavGroups(developerMode), [developerMode]);
  const visibleTabs = useMemo(() => navGroups.flatMap(group => group.tabs), [navGroups]);

  const [tab, setTab] = useState<Tab>(() => (
    initialTab ? normalizeSettingsTab(initialTab, getAppPreferences().developerMode) : initialRuntime ? 'agents' : 'general'
  ));
  const [providersSubTab, setProvidersSubTab] = useState<ProvidersSubTab>(() => (
    initialTab === 'channels' ? 'channels' : 'accounts'
  ));
  const [nativeWriteBusy, setNativeWriteBusy] = useState(false);
  const navigationBlocked = useLabNavigationBlocked();
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const tabs = useRef<Partial<Record<Tab, HTMLButtonElement | null>>>({});
  const mobileNavRef = useRef<HTMLDivElement>(null);
  const mobileNavTriggerRef = useRef<HTMLButtonElement>(null);
  const page = useRef<HTMLElement>(null);
  const [settingsQuery, setSettingsQuery] = useState('');
  const [target, setTarget] = useState<SettingsLocation>();
  const targetSequence = useRef(0);
  const requestedLocation = useRef<number | undefined>(undefined);
  const isDesktop = useIsDesktopShell();
  const settingsMatches = searchSettings(settingsQuery, undefined, developerMode);
  const activeGroup = navGroups.find(group => group.tabs.includes(tab)) ?? navGroups[0];
  const ActiveTabIcon = TAB_ICONS[tab];

  useEffect(() => {
    if (!developerMode && isDeveloperSettingsTab(tab)) {
      setTab('about');
    }
  }, [developerMode, tab]);

  function locateSetting(rawId: string) {
    if (nativeWriteBusy) return;
    const id = resolveSettingId(rawId);
    const catalog = developerMode ? [...SETTINGS_CATALOG, ...DEVELOPER_SETTINGS_CATALOG] : SETTINGS_CATALOG;
    const item = (id === 'lab-exit' && isDesktop)
      ? undefined
      : catalog.find(entry => entry.id === id);
    if (!item) return;
    setSettingsQuery('');
    setMobileNavOpen(false);
    setTab(item.tab);
    if (id === 'channels') setProvidersSubTab('channels');
    else if (id === 'provider-accounts') setProvidersSubTab('accounts');
    setTarget({ id, request: ++targetSequence.current });
  }

  useEffect(() => {
    if (!location || requestedLocation.current === location.request || nativeWriteBusy) return;
    requestedLocation.current = location.request;
    locateSetting(location.id);
  }, [location, nativeWriteBusy]);

  const [form, setForm] = useState<{ initial?: ChannelView; imported?: ChannelModel[]; writer?: WriterTarget } | null>(null);
  const [removing, setRemoving] = useState<ChannelView | null>(null);
  const [testing, setTesting] = useState<ChannelView | null>(null);
  const [search, setSearch] = useState('');
  const [protocol, setProtocol] = useState('');
  const [requestedChannel, setRequestedChannel] = useState<{ channel: ChannelView; runtime?: ConfigRuntime } | null>(null);
  const [selectedChannel, setSelectedChannel] = useState<string | null>(null);
  const [selectedWriter, setSelectedWriter] = useState<string | null>(initialRuntime ?? null);
  const [openConfigRequest, setOpenConfigRequest] = useState<number>(() => (initialRuntime ? 1 : 0));
  const [liveRefreshNonce, setLiveRefreshNonce] = useState(0);
  const consumeOpenConfigRequest = useCallback(() => setOpenConfigRequest(0), []);
  const dismissRequestedChannel = useCallback(() => setRequestedChannel(null), []);

  const channelList = useRef<HTMLDivElement>(null);
  const focusChannel = useRef<string | null>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const returnFromForm = useRef(false);
  const writerList = useRef<HTMLDivElement>(null);
  const writersPane = useRef<HTMLDivElement>(null);
  const focusWriter = useRef<ConfigRuntime | null>(initialRuntime ?? null);

  useEffect(() => {
    if (!target) return;
    const element = page.current?.querySelector<HTMLElement>(`[data-setting-id="${target.id}"]`);
    if (!element) return;
    if (target.id === 'agent-management' || target.id === 'channels') {
      writersPane.current?.scrollTo?.(0, 0);
    } else {
      element.scrollIntoView({ block: 'nearest' });
    }
    element.focus({ preventScroll: true });
    if (FULL_PAGE_SETTING_IDS.has(target.id)) {
      setTarget(previous => (previous?.request === target.request ? undefined : previous));
      return;
    }
    element.classList.add('setting-highlight');
    const timer = window.setTimeout(() => {
      element.classList.remove('setting-highlight');
      setTarget(previous => (previous?.request === target.request ? undefined : previous));
    }, 2600);
    return () => {
      window.clearTimeout(timer);
      element.classList.remove('setting-highlight');
    };
  }, [tab, providersSubTab, !!data, target]);

  useEffect(() => {
    if (form || testing || removing || !data) return;
    if (tab === 'agents' && focusWriter.current) {
      const targetNode = writerList.current?.querySelector<HTMLElement>(`[data-runtime="${focusWriter.current}"]`);
      if (!returnFromForm.current || document.activeElement === document.body) {
        (targetNode?.querySelector<HTMLSelectElement>('select:not(:disabled)') ?? targetNode ?? tabs.current.agents)?.focus();
      }
      writersPane.current?.scrollTo?.(0, 0);
      focusWriter.current = null;
    } else if (tab === 'providers' && providersSubTab === 'channels' && focusChannel.current) {
      const targetNode = [...channelList.current?.querySelectorAll<HTMLButtonElement>('button[data-channel-id]') ?? []]
        .find(button => button.dataset.channelId === focusChannel.current);
      if (!returnFromForm.current || document.activeElement === document.body) {
        (targetNode ?? searchInput.current)?.focus();
      }
      focusChannel.current = null;
    } else if (returnFromForm.current && document.activeElement === document.body) {
      tabs.current[tab]?.focus();
    }
    returnFromForm.current = false;
  }, [form, testing, removing, tab, providersSubTab, data?.channels]);

  useEffect(() => {
    if (!onClose) return;
    function onKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (nativeWriteBusy || navigationBlocked || mobileNavOpen || settingsQuery.trim() || form || removing || testing) return;
      if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
      if (isEditableElement(event.target)) return;
      event.preventDefault();
      onClose?.();
    }
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [onClose, nativeWriteBusy, navigationBlocked, mobileNavOpen, settingsQuery, form, removing, testing]);

  const online = connected && active;
  const writers = data ? data.catalog.agents.flatMap(agent => agent.config_writer === 'none' ? [] : [{ runtime: agent.config_writer, name: agent.display_name, id: agent.id }]) : [];
  const usage = (id: string) => writers.filter(writer => data?.applied[writer.runtime]?.status === 'managed' && data.applied[writer.runtime]?.channel_id === id).map(writer => writer.name);

  function switchTab(next: Tab, options?: { focusTab?: boolean }) {
    if (nativeWriteBusy) return;
    setMobileNavOpen(false);
    setTarget(undefined);
    if (next !== 'agents') {
      setRequestedChannel(null);
      setOpenConfigRequest(0);
    }
    setTab(next);
    if (options?.focusTab !== false) {
      tabs.current[next]?.focus();
    }
  }

  useEffect(() => {
    if (!mobileNavOpen) return;
    function onPointerDown(event: PointerEvent) {
      if (event.target instanceof Node && !mobileNavRef.current?.contains(event.target)) {
        setMobileNavOpen(false);
      }
    }
    function onKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setMobileNavOpen(false);
        mobileNavTriggerRef.current?.focus();
      }
    }
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [mobileNavOpen]);

  useEffect(() => {
    if (nativeWriteBusy && mobileNavOpen) setMobileNavOpen(false);
  }, [nativeWriteBusy, mobileNavOpen]);

  useEffect(() => {
    const node = tabs.current[tab];
    if (node && typeof node.scrollIntoView === 'function') {
      node.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }
  }, [tab]);

  function tabKey(event: KeyboardEvent, tabId: Tab) {
    const index = visibleTabs.indexOf(tabId);
    if (index < 0) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowRight') {
      event.preventDefault();
      switchTab(visibleTabs[(index + 1) % visibleTabs.length]);
    } else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') {
      event.preventDefault();
      switchTab(visibleTabs[(index + visibleTabs.length - 1) % visibleTabs.length]);
    } else if (event.key === 'Home') {
      event.preventDefault();
      switchTab(visibleTabs[0]);
    } else if (event.key === 'End') {
      event.preventDefault();
      switchTab(visibleTabs[visibleTabs.length - 1]);
    }
  }

  function refreshWriters() {
    for (const runtime of data ? writerRuntimes(data.catalog) : []) void config.refreshApplied(runtime);
    void config.refreshChannels();
    setLiveRefreshNonce(value => value + 1);
  }

  const query = search.trim().toLocaleLowerCase();
  const matches = (channel: ChannelView) => (!protocol || channel.protocol === protocol)
    && `${channel.name}\n${channel.provider_label}\n${channel.base_url}\n${channel.models.map(model => model.id).join('\n')}`.toLocaleLowerCase().includes(query);
  const visibleChannels = data?.channels.filter(matches) ?? [];
  function useChannel(channel: ChannelView) {
    setRequestedChannel({ channel });
    switchTab('agents');
  }

  const nativeTab = tab === 'agents' || tab === 'providers' || tab === 'collaboration';
  const isPreferenceOnlyTab = PREFERENCE_ONLY_TABS.has(tab);
  const isWideTab = tab === 'agents' || (tab === 'providers' && providersSubTab === 'channels');

  return (
    <section
      ref={page}
      className="page-content settings-page settings-takeover"
      data-tab={tab}
      data-takeover={onClose ? 'true' : undefined}
      aria-labelledby="settings-title"
    >
      {data && nativeTab && (
        <PageActions>
          <IconButton
            size="sm"
            label="刷新设置"
            icon={<RefreshCw size={16} />}
            busy={config.reading}
            disabled={config.reading || !online}
            onClick={() => { void config.reload(); setLiveRefreshNonce(value => value + 1); }}
          />
          {tab === 'providers' && providersSubTab === 'channels' && (
            <Button size="sm" icon={<Plus size={16} />} disabled={!online} onClick={() => setForm({})}>新建渠道</Button>
          )}
        </PageActions>
      )}

      <aside className="settings-rail" aria-label="设置导航">
        <div className="settings-rail-top">
          {onClose && (
            <button
              type="button"
              className="settings-rail-back"
              disabled={nativeWriteBusy || navigationBlocked}
              onClick={onClose}
            >
              <ArrowLeft size={14} aria-hidden="true" />
              <span>返回工作台</span>
            </button>
          )}
          <div className="settings-rail-heading-row">
            <h1 id="settings-title">设置</h1>
          </div>
        </div>

        <div className="settings-rail-controls">
          <div className="settings-search settings-rail-search">
            <label className="search-box">
              <Search size={14} aria-hidden="true" />
              <input
                type="search"
                aria-label="搜索设置"
                placeholder="搜索设置…"
                value={settingsQuery}
                onChange={event => setSettingsQuery(event.target.value)}
                onKeyDown={event => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing && event.keyCode !== 229 && settingsMatches.length === 1) {
                    event.preventDefault();
                    locateSetting(settingsMatches[0].id);
                  } else if (event.key === 'Escape' && settingsQuery && !event.nativeEvent.isComposing && event.keyCode !== 229) {
                    event.preventDefault();
                    event.stopPropagation();
                    setSettingsQuery('');
                  }
                }}
              />
              {settingsQuery && (
                <IconButton size="sm" label="清空设置搜索" icon={<X size={14} />} onClick={() => setSettingsQuery('')} />
              )}
            </label>
            {settingsQuery.trim() && (
              <div className="settings-search-results" aria-label="设置搜索结果">
                {settingsMatches.length ? settingsMatches.map(item => (
                  <button key={item.id} type="button" disabled={nativeWriteBusy} onClick={() => locateSetting(item.id)}>
                    <span>
                      <strong>{item.label}</strong>
                      <small>{SETTING_TAB_LABELS[item.tab]} · {item.description}</small>
                    </span>
                    <ArrowUpRight size={14} aria-hidden="true" />
                  </button>
                )) : <p role="status">没有匹配的设置。</p>}
              </div>
            )}
          </div>

          <div ref={mobileNavRef} className="settings-mobile-nav">
            <button
              ref={mobileNavTriggerRef}
              type="button"
              className="settings-mobile-nav-trigger"
              aria-label={`设置分类：${SETTING_TAB_LABELS[tab]}`}
              aria-haspopup="menu"
              aria-expanded={mobileNavOpen}
              aria-controls={mobileNavOpen ? 'settings-mobile-nav-menu' : undefined}
              disabled={nativeWriteBusy}
              onClick={() => setMobileNavOpen(open => !open)}
            >
              <ActiveTabIcon size={14} aria-hidden="true" />
              <span className="settings-mobile-nav-current">
                <small>{activeGroup.label}</small>
                <strong>{SETTING_TAB_LABELS[tab]}</strong>
              </span>
              <ChevronDown size={14} aria-hidden="true" className="settings-mobile-nav-chevron" />
            </button>
            {mobileNavOpen && (
              <div id="settings-mobile-nav-menu" className="settings-mobile-nav-popover" role="menu" aria-label="全部设置分类">
                {navGroups.map(group => (
                  <div key={group.id} className="settings-mobile-nav-group" role="group" aria-label={group.label}>
                    <span className="settings-mobile-nav-group-label" aria-hidden="true">{group.label}</span>
                    {group.tabs.map(id => {
                      const Icon = TAB_ICONS[id];
                      const selected = tab === id;
                      return (
                        <button
                          key={id}
                          type="button"
                          role="menuitemradio"
                          aria-checked={selected}
                          disabled={nativeWriteBusy}
                          onClick={() => {
                            switchTab(id, { focusTab: false });
                            mobileNavTriggerRef.current?.focus();
                          }}
                        >
                          <Icon size={14} aria-hidden="true" />
                          <span>{SETTING_TAB_LABELS[id]}</span>
                          {selected && <Check size={14} aria-hidden="true" className="settings-mobile-nav-check" />}
                        </button>
                      );
                    })}
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>

        <div className="settings-rail-nav" role="tablist" aria-orientation="vertical" aria-label="设置分类">
          {navGroups.map(group => (
            <div key={group.id} className="settings-rail-group" data-developer={group.developerOnly ? 'true' : undefined} role="none">
              <span className="settings-rail-group-label" aria-hidden="true">{group.label}</span>
              {group.tabs.map(id => {
                const Icon = TAB_ICONS[id];
                return (
                  <button
                    key={id}
                    ref={element => { tabs.current[id] = element; }}
                    id={`settings-tab-${id}`}
                    type="button"
                    role="tab"
                    className="settings-rail-item"
                    aria-selected={tab === id}
                    aria-controls={`settings-panel-${id}`}
                    tabIndex={tab === id ? 0 : -1}
                    disabled={nativeWriteBusy}
                    onClick={() => switchTab(id)}
                    onKeyDown={event => tabKey(event, id)}
                  >
                    <Icon size={14} aria-hidden="true" />
                    <span className="settings-rail-item-label">{SETTING_TAB_LABELS[id]}</span>
                  </button>
                );
              })}
            </div>
          ))}
        </div>
      </aside>

      <div className="settings-main" data-wide={isWideTab ? 'true' : undefined}>
        <div className="settings-main-inner">
          {nativeTab && (
            <>
              {state.kind === 'loading' && <InlineLoading>正在读取渠道配置…</InlineLoading>}
              {state.kind === 'starting' && (
                <Notice tone="info" role="status" title="渠道配置正在初始化">
                  <p>后台正在准备用户级私有配置目录，页面会自动重试（已重试 {state.attempts} 次）；Lab 的任务与聊天等功能可以正常使用。</p>
                </Notice>
              )}
              {state.kind === 'unavailable' && (
                <ErrorNotice
                  tone="error"
                  role="alert"
                  title="渠道配置不可用"
                  detail={state.message}
                  summary={`${(state.reason && UNAVAILABLE_REASON[state.reason]) || '渠道配置不可用'}；本次 Lab 进程不会自动重试，修复后重启 Lab。`}
                />
              )}
              {state.kind === 'not_configured' && (
                <ErrorNotice
                  tone="warning"
                  role="status"
                  title="本次启动未启用渠道配置"
                  summary="使用配套启动器（scripts/start-web.ps1）重新启动 Lab。"
                  detail={state.message}
                />
              )}
              {state.kind === 'failed' && (
                <ErrorNotice
                  tone="error"
                  role="alert"
                  title="无法读取渠道配置"
                  summary={data ? '已保留上次读取的配置与未提交的填写，请重试。' : '请重试。'}
                  detail={state.error}
                  action={
                    <Button size="sm" icon={<RefreshCw size={14} />} busy={config.reading} disabled={config.reading} onClick={() => void config.reload()}>
                      重新读取
                    </Button>
                  }
                />
              )}
            </>
          )}

          {isPreferenceOnlyTab && (
            <div id={`settings-panel-${tab}`} role="tabpanel" aria-labelledby={`settings-tab-${tab}`} className="settings-panel">
              <AppPreferences disabled={nativeWriteBusy} section={tab as AppPreferencesSection} system={systemProps} />
            </div>
          )}

          {tab === 'browser' && (
            <div id="settings-panel-browser" role="tabpanel" aria-labelledby="settings-tab-browser" className="settings-panel">
              <WorkbenchToolsSettings
                api={api}
                connected={online}
                onOpenResources={onOpenResources}
                onFailure={forward}
              />
            </div>
          )}

          {tab === 'about' && (
            <div id="settings-panel-about" role="tabpanel" aria-labelledby="settings-tab-about" className="settings-panel">
              <AboutSettingsSection
                disabled={nativeWriteBusy}
                system={systemProps}
                onOpenSystem={() => switchTab('system')}
                onOpenDeveloperRoadmap={() => switchTab('dev-roadmap')}
              />
            </div>
          )}

          {developerMode && isDeveloperSettingsTab(tab) && (
            <div id={`settings-panel-${tab}`} role="tabpanel" aria-labelledby={`settings-tab-${tab}`} className="settings-panel">
              <DeveloperRoadmapSettings
                tab={tab}
                onNavigateTab={next => switchTab(next)}
                onOpenResources={onOpenResources}
                onDisableDeveloperMode={() => {
                  updatePreferences({ developerMode: false });
                  publishToast({
                    tone: 'info',
                    id: 'developer-mode-status',
                    message: '已关闭开发者模式，设置已恢复为面向用户的简洁视图。',
                  });
                }}
              />
            </div>
          )}

          {data && nativeTab && (
            <>
              {Object.values(config.refreshErrors).some(Boolean) && (
                <ErrorNotice
                  tone="warning"
                  title="部分配置尚未刷新"
                  role="status"
                  summary="已保存的结果保留；未刷新的设置沿用上次记录。"
                  detail={Object.entries(config.refreshErrors)
                    .filter(([, error]) => error)
                    .map(([area, error]) => `${area === 'channels' ? '渠道列表' : RUNTIME[area as keyof typeof RUNTIME]}：${error!.message}`)
                    .join('\n')}
                  action={<Button size="sm" onClick={() => void config.reload()} disabled={config.reading}>重新读取配置</Button>}
                />
              )}

              <div id={`settings-panel-${tab}`} role="tabpanel" aria-labelledby={`settings-tab-${tab}`} className="settings-panel">
                {tab === 'agents' ? (
                  <AgentManagementView
                    token={token}
                    api={api}
                    runtimeApi={runtimeApi}
                    catalog={data.catalog}
                    detections={data.detections}
                    applied={data.applied}
                    channels={data.channels}
                    presets={data.presets}
                    projectId={projectId}
                    connected={online}
                    selectedAgentId={selectedWriter}
                    onSelectAgent={setSelectedWriter}
                    openConfigRequest={openConfigRequest}
                    onConsumeOpenConfigRequest={consumeOpenConfigRequest}
                    requestedChannel={requestedChannel}
                    onDismissRequestedChannel={dismissRequestedChannel}
                    onAppliedChannel={dismissRequestedChannel}
                    liveRefreshNonce={liveRefreshNonce}
                    writerListRef={writerList}
                    writersPaneRef={writersPane}
                    onDetections={config.setDetections}
                    onCreateChannel={writer => setForm({ writer })}
                    onEditChannel={(channel, writer) => setForm({ initial: channel, writer })}
                    onChannelSaved={config.acceptChannel}
                    onRefreshWriters={refreshWriters}
                    onOpenProviders={() => switchTab('providers')}
                    onWriteBusyChange={setNativeWriteBusy}
                    onFailure={forward}
                  />
                ) : tab === 'providers' ? (
                  <section className="settings-section settings-providers-page" aria-labelledby="settings-providers-title">
                    <header className="preferences-heading settings-tab-heading">
                      <div>
                        <h2 id="settings-providers-title">模型与服务商</h2>
                        <p className="settings-scope">官方订阅账户与 API 渠道分离管理；每个 Agent 可在“Agent 管理”中按需二选一。</p>
                      </div>
                    </header>

                    <div className="settings-providers-tabs" role="tablist" aria-label="模型与服务商分区">
                      <button
                        id="providers-subtab-accounts"
                        type="button"
                        role="tab"
                        aria-selected={providersSubTab === 'accounts'}
                        aria-controls="providers-panel-accounts"
                        onClick={() => setProvidersSubTab('accounts')}
                      >
                        AI 提供商账户
                      </button>
                      <button
                        id="providers-subtab-channels"
                        type="button"
                        role="tab"
                        aria-selected={providersSubTab === 'channels'}
                        aria-controls="providers-panel-channels"
                        onClick={() => setProvidersSubTab('channels')}
                      >
                        <span>API 渠道</span>
                        <span className="settings-subtab-count tabular-nums" aria-hidden="true">{data.channels.length}</span>
                      </button>
                    </div>

                    {providersSubTab === 'accounts' ? (
                      <div id="providers-panel-accounts" role="tabpanel" aria-labelledby="providers-subtab-accounts" data-setting-id="provider-accounts" tabIndex={-1}>
                        <ProviderAccountsPanel
                          token={token}
                          api={api}
                          runtimeApi={runtimeApi}
                          catalog={data.catalog}
                          applied={data.applied}
                          channels={data.channels}
                          projectId={projectId}
                          connected={online}
                          refreshNonce={liveRefreshNonce}
                          onChanged={refreshWriters}
                          onOpenAgent={agentId => {
                            setSelectedWriter(agentId);
                            setOpenConfigRequest(value => value + 1);
                            const writer = writers.find(item => item.id === agentId || item.runtime === agentId);
                            focusWriter.current = writer?.runtime ?? null;
                            switchTab('agents');
                          }}
                          onOpenChannels={() => setProvidersSubTab('channels')}
                          onFailure={forward}
                        />
                      </div>
                    ) : (
                      <div id="providers-panel-channels" role="tabpanel" aria-labelledby="providers-subtab-channels" data-setting-id="channels" tabIndex={-1}>
                        <MagpieChannelBanner
                          token={token}
                          connected={online}
                          channels={data.channels}
                          onImported={result => {
                            if (result.channel) {
                              config.acceptChannel({ command_id: '', channel: result.channel });
                            }
                            void config.refreshChannels();
                            setLiveRefreshNonce(value => value + 1);
                            if (result.channel_id) {
                              setSelectedChannel(result.channel_id);
                              focusChannel.current = result.channel_id;
                            }
                          }}
                          onAdoptDraft={draft => {
                            setForm({ initial: draftToInitialChannel(draft) });
                          }}
                          onFailure={onFailure}
                        />

                        <div className="settings-channel-tools">
                          <label className="search-box">
                            <Search size={14} aria-hidden="true" />
                            <input
                              ref={searchInput}
                              aria-label="搜索渠道"
                              placeholder="搜索名称、端点或模型"
                              value={search}
                              onChange={event => setSearch(event.target.value)}
                            />
                            {search && (
                              <IconButton size="sm" label="清空渠道搜索" icon={<X size={14} />} onClick={() => { setSearch(''); searchInput.current?.focus(); }} />
                            )}
                          </label>
                          <select className="select" aria-label="按协议筛选渠道" value={protocol} onChange={event => setProtocol(event.target.value)}>
                            <option value="">全部协议</option>
                            {Object.entries(PROTOCOL).map(([id, name]) => <option value={id} key={id}>{name}</option>)}
                          </select>
                          <Button size="sm" variant="primary" icon={<Plus size={14} />} disabled={!online} onClick={() => setForm({})}>新建渠道</Button>
                          <IconButton label="刷新渠道" icon={<RefreshCw size={16} />} busy={config.reading} disabled={config.reading} onClick={() => void config.reload()} />
                        </div>

                        {data.channels.length > 0 && !visibleChannels.length ? (
                          <p className="settings-empty-line">没有匹配的渠道，请调整关键词或协议筛选。</p>
                        ) : (
                          <div ref={channelList} className="settings-channel-list-host">
                            <ChannelList
                              channels={visibleChannels}
                              usage={usage}
                              connected={online}
                              selectedId={selectedChannel}
                              onSelect={setSelectedChannel}
                              onCreate={() => setForm({})}
                              onUse={useChannel}
                              onEdit={channel => setForm({ initial: channel })}
                              onDelete={setRemoving}
                              onTest={setTesting}
                            />
                          </div>
                        )}
                      </div>
                    )}
                  </section>
                ) : (
                  <div data-setting-id="collaboration-team" tabIndex={-1}>
                    <TeamCollaborationSettings
                      api={api}
                      runtimeApi={runtimeApi}
                      catalog={data.catalog}
                      detections={data.detections}
                      connected={online}
                      disabled={nativeWriteBusy}
                      refreshNonce={liveRefreshNonce}
                      onFailure={forward}
                      onOpenDirectory={() => switchTab('agents')}
                    />
                  </div>
                )}
              </div>

              {form && (
                <ChannelForm
                  api={api}
                  nativeSources={writers.map(writer => ({ runtime: writer.runtime, name: writer.name }))}
                  presets={data.presets}
                  initial={form.initial}
                  importedModels={form.imported}
                  targetAgent={form.writer}
                  usedBy={form.initial && form.initial.version !== '0' ? usage(form.initial.id) : []}
                  connected={online}
                  onClose={() => {
                    if (form.writer) focusWriter.current = form.writer.runtime;
                    else if (tab === 'providers' && providersSubTab === 'channels') focusChannel.current = form.initial?.id ?? null;
                    returnFromForm.current = true;
                    setForm(null);
                  }}
                  onFailure={forward}
                  onLoadLatest={async id => {
                    const items = await config.refreshChannels();
                    return items && (items.find(item => item.id === id) ?? null);
                  }}
                  onSaved={receipt => {
                    config.acceptChannel(receipt);
                    if (form.writer) {
                      setRequestedChannel({ channel: receipt.channel, runtime: form.writer.runtime });
                      setSelectedWriter(form.writer.runtime);
                      focusWriter.current = form.writer.runtime;
                    } else {
                      if (!matches(receipt.channel)) { setSearch(''); setProtocol(''); }
                      setSelectedChannel(receipt.channel.id);
                      focusChannel.current = receipt.channel.id;
                      setTab('providers');
                      setProvidersSubTab('channels');
                    }
                    setForm(null);
                    void config.refreshChannels();
                    setLiveRefreshNonce(value => value + 1);
                    const used = usage(receipt.channel.id);
                    publishToast({
                      id: 'channel-settings-saved',
                      message: `已保存“${receipt.channel.name}”${used.length ? `，${used.join('、')} 重新应用后生效。` : form.writer ? `，可继续应用到 ${form.writer.name}。` : '。'}`,
                      tone: 'success',
                      durationMs: 6000,
                    });
                  }}
                />
              )}

              {removing && (
                <DeleteChannelDialog
                  api={api}
                  channel={removing}
                  usedBy={usage(removing.id)}
                  connected={online}
                  onClose={() => setRemoving(null)}
                  onFailure={forward}
                  onDone={receipt => {
                    config.acceptDelete(receipt);
                    const name = removing.name;
                    focusChannel.current = removing.id;
                    setRemoving(null);
                    void config.refreshChannels();
                    publishToast({ id: 'channel-settings-saved', message: `渠道“${name}”已删除；本机 Agent 配置未改变。`, tone: 'success', durationMs: 6000 });
                  }}
                />
              )}

              {testing && (
                <CheckDialog
                  api={api}
                  channel={testing}
                  writers={writers.map(writer => writer.runtime)}
                  connected={online}
                  onClose={() => setTesting(null)}
                  onFailure={forward}
                  onImportModels={models => {
                    const channel = testing;
                    setTesting(null);
                    setForm({ initial: channel, imported: models });
                  }}
                />
              )}
            </>
          )}

          {tab === 'system' && (
            <div id="settings-panel-system" role="tabpanel" aria-labelledby="settings-tab-system" className="settings-panel settings-system-panel">
              <AppPreferences disabled={nativeWriteBusy} section="system" system={systemProps} />
              <div className="settings-system-data-stack">
                <div data-setting-id="backups" tabIndex={-1}>
                  <LocalBackups
                    api={runtimeApi}
                    connected={online}
                    disabled={nativeWriteBusy}
                    onFailure={onFailure}
                    onOpenChannels={() => {
                      setProvidersSubTab('channels');
                      switchTab('providers');
                    }}
                    onOpenResources={onOpenResources}
                  />
                </div>
                <div data-setting-id="storage" tabIndex={-1}>
                  <StorageLocations
                    api={runtimeApi}
                    projectId={projectId}
                    connected={online}
                    disabled={nativeWriteBusy}
                    onFailure={onFailure}
                    openRequest={target?.id === 'storage' ? target.request : 0}
                  />
                </div>
              </div>
            </div>
          )}
        </div>
      </div>

      <ToastHost fallback />
    </section>
  );
}
