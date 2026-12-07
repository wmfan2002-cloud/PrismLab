import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowRight,
  ArrowUpRight,
  ChevronDown,
  KeyRound,
  RefreshCw,
  Terminal,
} from 'lucide-react';
import { asApiError, type ApiClient } from '../api';
import AgentAvatar from '../chat/AgentAvatar';
import MessageActions from '../chat/MessageActions';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import { LOGIN_METHOD, loginCommand } from '../chat/transcript/presentation';
import type { LoginStatus, NativeRuntimeLogin } from '../chat/types';
import { Button, IconButton, InlineLoading, StatusChip } from '../ui';
import { asConfigError, type AgentConfigApi, type AgentConfigError } from './api';
import { AntigravityAuth } from './AntigravityAuth';
import { ErrorNotice } from './ErrorNotice';
import {
  MagpieAndAccountsApi,
  type ProviderAccountView,
} from './magpieAndAccountsApi';
import { MagpieIcon, isMagpieChannel } from './MagpieIcon';
import NativeLoginTerminal from './NativeLoginTerminal';
import type { AppliedView, Catalog, ChannelView, ConfigRuntime } from './types';

export type ProviderAccountsPanelProps = {
  token: string;
  api: AgentConfigApi;
  runtimeApi: ApiClient;
  catalog: Catalog;
  applied: Partial<Record<ConfigRuntime, AppliedView>>;
  channels: ChannelView[];
  projectId?: string;
  connected: boolean;
  refreshNonce?: number;
  onChanged?: () => void;
  onOpenAgent?: (agentId: string) => void;
  onOpenChannels?: () => void;
  onFailure?: (error: AgentConfigError) => void;
};

type ProviderGroupId = 'subscriptions' | 'vendor-accounts';
type OverrideMode = 'magpie' | 'channel' | 'custom_api' | null;

type OfficialProviderSpec = {
  id: string;
  group: ProviderGroupId;
  runtime: string;
  avatarRuntime?: string;
  providerName: string;
  subtitle: string;
  configWriter?: ConfigRuntime;
  deprecated?: boolean;
  unsupported?: boolean;
};

const PROVIDER_GROUPS: readonly { id: ProviderGroupId; label: string }[] = [
  { id: 'subscriptions', label: '官方订阅与 OAuth 登录' },
  { id: 'vendor-accounts', label: '国产厂商与多提供方 CLI 账户' },
];

/**
 * 1:1 with backend `provider_accounts::ACCOUNTS` (26 native CLI / OAuth runtimes).
 * Pure API-key services (智谱 GLM, 火山方舟, DeepSeek API, third-party relays) belong exclusively in 「API 渠道」.
 */
const OFFICIAL_PROVIDERS: readonly OfficialProviderSpec[] = [
  // Group 1: Official subscriptions & OAuth logins (14)
  { id: 'anthropic', group: 'subscriptions', runtime: 'claude', providerName: 'Anthropic / Claude', subtitle: 'Claude Pro · Max · Team 官方订阅登录', configWriter: 'claude' },
  { id: 'openai', group: 'subscriptions', runtime: 'codex', providerName: 'OpenAI / ChatGPT', subtitle: 'ChatGPT Plus · Pro · Business / Codex 原生登录', configWriter: 'codex' },
  { id: 'antigravity', group: 'subscriptions', runtime: 'antigravity', providerName: 'Google / Antigravity', subtitle: 'Google AI Pro · Ultra / 官方 OAuth 与本机配置' },
  { id: 'github-copilot', group: 'subscriptions', runtime: 'copilot', providerName: 'GitHub Copilot', subtitle: 'GitHub Copilot 官方订阅登录', configWriter: 'copilot' },
  { id: 'cursor', group: 'subscriptions', runtime: 'cursor', providerName: 'Cursor', subtitle: 'Cursor Pro · Ultra · Teams 官方账户' },
  { id: 'xai-grok', group: 'subscriptions', runtime: 'grok-build', providerName: 'xAI / Grok', subtitle: 'SuperGrok · X Premium+ / Grok Build 登录', configWriter: 'grok-build' },
  { id: 'mistral-vibe', group: 'subscriptions', runtime: 'mistral', providerName: 'Mistral Vibe', subtitle: 'Mistral Le Chat / Vibe Plan 订阅登录' },
  { id: 'commandcode', group: 'subscriptions', runtime: 'commandcode', providerName: 'Command Code', subtitle: 'Command Code Go · Pro · Max · Ultra 订阅登录' },
  { id: 'factory-droid', group: 'subscriptions', runtime: 'droid', providerName: 'Factory / Droid', subtitle: 'Factory Pro · Plus · Max 官方账户', configWriter: 'droid' },
  { id: 'cline', group: 'subscriptions', runtime: 'cline', providerName: 'Cline', subtitle: 'Cline / ClinePass 原生账户登录' },
  { id: 'kilocode', group: 'subscriptions', runtime: 'kilocode', providerName: 'Kilo Code', subtitle: 'Kilo Gateway 账号与额度登录' },
  { id: 'amp', group: 'subscriptions', runtime: 'amp', providerName: 'Amp', subtitle: 'Sourcegraph Amp 官方账户登录' },
  { id: 'devin', group: 'subscriptions', runtime: 'devin', providerName: 'Devin', subtitle: 'Devin Pro · Enterprise 账户 · 当前暂不支持协作接入', unsupported: true },
  { id: 'gemini', group: 'subscriptions', runtime: 'gemini', providerName: 'Google Gemini CLI（旧版）', subtitle: '官方已逐步由 Antigravity 替代', deprecated: true },

  // Group 2: Domestic vendors & multi-provider CLI accounts (12)
  { id: 'deepseek', group: 'vendor-accounts', runtime: 'dsh', providerName: 'DeepSeek Harness', subtitle: 'DeepSeek 官方账户与 DeepSeek Harness 原生登录', configWriter: 'dsh' },
  { id: 'moonshot-kimi', group: 'vendor-accounts', runtime: 'kimi', providerName: 'Kimi Code', subtitle: 'Moonshot / Kimi Code 原生账户（国内 / 国际）', configWriter: 'kimi' },
  { id: 'xiaomi-mimo', group: 'vendor-accounts', runtime: 'mimocode', providerName: '小米 MiMo Code', subtitle: 'Xiaomi MiMo Code 订阅与 Token Plan 登录' },
  { id: 'minimax', group: 'vendor-accounts', runtime: 'minimax-code', providerName: 'MiniMax Code', subtitle: 'MiniMax Code 国内 / 国际编码套餐与登录' },
  { id: 'stepfun', group: 'vendor-accounts', runtime: 'stepcode', providerName: '阶跃星辰 Step Code', subtitle: 'Step Code / Step Plan 编码套餐登录' },
  { id: 'alibaba-qwen', group: 'vendor-accounts', runtime: 'qwen', providerName: '阿里云百炼 / Qwen Code', subtitle: '通义千问 Qwen Code / 百炼原生登录', configWriter: 'qwen' },
  { id: 'tencent-codebuddy', group: 'vendor-accounts', runtime: 'codebuddy', providerName: '腾讯 CodeBuddy', subtitle: 'CodeBuddy / WorkBuddy 原生账户（国内版 · 国际版 · iOA）', configWriter: 'codebuddy' },
  { id: 'opencode', group: 'vendor-accounts', runtime: 'opencode', providerName: 'OpenCode', subtitle: 'OpenCode / OpenCode Go 多提供方本机登录', configWriter: 'opencode' },
  { id: 'pi', group: 'vendor-accounts', runtime: 'pi', providerName: 'Pi', subtitle: 'Pi 多提供方原生账户', configWriter: 'pi' },
  { id: 'omp', group: 'vendor-accounts', runtime: 'omp', providerName: 'OMP', subtitle: 'oh-my-pi 多提供方原生账户' },
  { id: 'hermes', group: 'vendor-accounts', runtime: 'hermes', providerName: 'Hermes Agent', subtitle: 'Hermes Agent 原生登录与配置账户' },
  { id: 'snow', group: 'vendor-accounts', runtime: 'snow', providerName: 'Snow CLI', subtitle: 'Snow CLI 本地配置档与原生账户' },
];

const RUNTIME_TO_SPEC_ID = new Map(OFFICIAL_PROVIDERS.map(spec => [spec.runtime, spec.id]));
const SPEC_IDS = new Set(OFFICIAL_PROVIDERS.map(spec => spec.id));

type MergedAccountRow = {
  id: string;
  specId: string;
  group: ProviderGroupId;
  runtime: string;
  avatarRuntime: string;
  providerName: string;
  subtitle: string;
  configWriter: ConfigRuntime | null;
  deprecated: boolean;
  unsupported: boolean;
  account: ProviderAccountView | null;
  nativeLogin: NativeRuntimeLogin | null;
};

function matchKeyForAccount(account: ProviderAccountView): string | null {
  for (const rt of account.runtimes ?? []) {
    const exact = RUNTIME_TO_SPEC_ID.get(rt);
    if (exact) return exact;
  }
  const byRuntimeId = RUNTIME_TO_SPEC_ID.get(account.id);
  if (byRuntimeId) return byRuntimeId;
  if (SPEC_IDS.has(account.id)) return account.id;

  const runtimes = (account.runtimes ?? []).join(' ');
  const key = `${account.id} ${account.provider} ${account.provider_id ?? ''} ${account.display_name} ${runtimes}`.toLowerCase();
  if (key.includes('antigravity')) return 'antigravity';
  if (key.includes('claude') || key.includes('anthropic')) return 'anthropic';
  if (key.includes('codex') || key.includes('openai') || key.includes('chatgpt')) return 'openai';
  if (key.includes('copilot') || key.includes('github')) return 'github-copilot';
  if (key.includes('cursor')) return 'cursor';
  if (key.includes('grok') || key.includes('xai')) return 'xai-grok';
  if (key.includes('mistral') || /\bvibe\b/.test(key) || key.includes('vibe-acp')) return 'mistral-vibe';
  if (key.includes('commandcode') || key.includes('command-code') || key.includes('command code') || /\bcmdc\b/.test(key)) return 'commandcode';
  if (key.includes('droid') || key.includes('factory')) return 'factory-droid';
  if (key.includes('cline')) return 'cline';
  if (key.includes('kilocode') || key.includes('kilo-code') || key.includes('kilo code') || /\bkilo\b/.test(key)) return 'kilocode';
  if (/\bamp\b/.test(key)) return 'amp';
  if (key.includes('devin')) return 'devin';
  if (key.includes('gemini')) return 'gemini';
  if (key.includes('deepseek') || /\bdsh\b/.test(key)) return 'deepseek';
  if (key.includes('kimi') || key.includes('moonshot')) return 'moonshot-kimi';
  if (key.includes('mimocode') || key.includes('mimo-code') || key.includes('xiaomi') || /\bmimo\b/.test(key)) return 'xiaomi-mimo';
  if (key.includes('minimax-code') || key.includes('minimax') || /\bmcode\b/.test(key)) return 'minimax';
  if (key.includes('stepcode') || key.includes('step-code') || key.includes('stepfun') || key.includes('step code') || key.includes('阶跃')) return 'stepfun';
  if (key.includes('qwen') || key.includes('dashscope') || key.includes('bailian') || key.includes('alibaba')) return 'alibaba-qwen';
  if (key.includes('codebuddy') || key.includes('workbuddy') || key.includes('tencent')) return 'tencent-codebuddy';
  if (key.includes('opencode')) return 'opencode';
  if (/\bomp\b/.test(key) || key.includes('oh-my-pi')) return 'omp';
  if (/\bhermes\b/.test(key)) return 'hermes';
  if (/\bsnow\b/.test(key) || key.includes('snow-cli') || key.includes('snowcli')) return 'snow';
  if (/\bpi\b/.test(key)) return 'pi';
  return null;
}

function isExternalMagpieOverride(account: ProviderAccountView | null): boolean {
  if (!account) return false;
  if (account.active_source === 'magpie') return true;
  if (account.native_status !== 'overridden_by_channel') return false;
  return Boolean(
    (account.active_channel_name && /magpie/i.test(account.active_channel_name))
    || (account.active_base_url && /127\.0\.0\.1:3425|localhost:3425|\[::1\]:3425/i.test(account.active_base_url))
    || (account.detail && /magpie/i.test(account.detail)),
  );
}

function resolveOverrideMode(
  managed: boolean,
  managedChannel: ChannelView | undefined,
  account: ProviderAccountView | null,
): OverrideMode {
  const accountOverridden = Boolean(
    account?.native_status === 'overridden_by_channel'
    || account?.active_source === 'magpie'
    || account?.active_source === 'channel'
    || account?.active_source === 'custom_api',
  );
  if (!managed && !accountOverridden) return null;
  if (
    account?.active_source === 'magpie'
    || (managed && managedChannel && isMagpieChannel(managedChannel))
    || isExternalMagpieOverride(account)
  ) {
    return 'magpie';
  }
  if (managed || account?.active_source === 'channel' || Boolean(account?.active_channel_id)) {
    return 'channel';
  }
  return 'custom_api';
}

function nativeAccountStatusChip(
  unsupported: boolean,
  account: ProviderAccountView | null,
  login: LoginStatus | undefined,
): { label: string; tone: 'green' | 'amber' | 'neutral' | 'muted'; dot?: boolean } {
  if (unsupported) {
    return { label: '暂不支持', tone: 'muted' };
  }
  // Only an official account/OAuth login counts as signed-in on a native provider account row;
  // API-key or cloud-credential probes must never display as official subscription sign-in.
  const officialAccountLoggedIn = login?.state === 'logged_in' && (!login.method || login.method === 'account');
  if (account?.status === 'connected' || officialAccountLoggedIn) {
    return { label: '已登录', tone: 'green', dot: true };
  }
  if (account?.status === 'expired') {
    return { label: '登录已过期', tone: 'amber' };
  }
  if (account?.status === 'not_configured' || login?.state === 'logged_out') {
    return { label: '未登录', tone: 'amber' };
  }
  return { label: '本机默认', tone: 'neutral' };
}

/**
 * Settings → 模型与服务商 → AI 提供商账户.
 * Strictly manages native CLI & OAuth provider accounts (1:1 with backend `ACCOUNTS`),
 * cleanly separated from reusable API Key channels in 「API 渠道」.
 */
export function ProviderAccountsPanel({
  token,
  api,
  runtimeApi,
  catalog,
  applied,
  channels,
  projectId,
  connected,
  refreshNonce = 0,
  onChanged,
  onOpenAgent,
  onOpenChannels,
  onFailure,
}: ProviderAccountsPanelProps) {
  const accountsApi = useMemo(() => new MagpieAndAccountsApi(token), [token]);
  const [accounts, setAccounts] = useState<ProviderAccountView[]>([]);
  const [loginsByRuntime, setLoginsByRuntime] = useState<Record<string, NativeRuntimeLogin>>({});
  const [loading, setLoading] = useState(false);
  const [readError, setReadError] = useState('');
  const [localRefresh, setLocalRefresh] = useState(0);
  const [expandedTerminals, setExpandedTerminals] = useState<Record<string, boolean>>({});

  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const loadAll = useCallback((signal?: AbortSignal) => {
    if (!connected) {
      setLoading(false);
      return;
    }
    setLoading(true);
    setReadError('');

    const catalogRuntimes = [...new Set([
      ...OFFICIAL_PROVIDERS.map(item => item.runtime),
      ...catalog.agents.map(agent => agent.id),
    ])];

    const accountsPromise = accountsApi.providerAccounts(signal)
      .then(res => ({ ok: true as const, items: res.items }))
      .catch(error => {
        const next = asApiError(error);
        if (next.status === 404 || next.status === 501) {
          return { ok: true as const, items: [] as ProviderAccountView[] };
        }
        return { ok: false as const, error: next };
      });

    const loginPromise = runtimeApi.agentRuntimeLogin({
      runtimes: catalogRuntimes,
      ...(projectId ? { project_id: projectId } : {}),
    })
      .then(res => Object.fromEntries(res.items.map(item => [item.runtime, item])))
      .catch(() => ({} as Record<string, NativeRuntimeLogin>));

    Promise.all([accountsPromise, loginPromise]).then(([accountsResult, loginMap]) => {
      if (!mountedRef.current || signal?.aborted) return;
      setLoginsByRuntime(loginMap);
      if (accountsResult.ok) {
        setAccounts(accountsResult.items);
      } else {
        if (accountsResult.error.status === 401 || accountsResult.error.status === 0) {
          failureRef.current?.(asConfigError(accountsResult.error));
        }
        setReadError(accountsResult.error.message);
      }
    }).finally(() => {
      if (mountedRef.current && !signal?.aborted) setLoading(false);
    });
  }, [accountsApi, runtimeApi, catalog.agents, projectId, connected]);

  useEffect(() => {
    const controller = new AbortController();
    loadAll(controller.signal);
    return () => controller.abort();
  }, [loadAll, refreshNonce, localRefresh]);

  const rows = useMemo<MergedAccountRow[]>(() => {
    const catalogById = new Map(catalog.agents.map(agent => [agent.id, agent]));
    const matchedAccountIds = new Set<string>();
    const matchedKeys = new Set<string>();
    const result: MergedAccountRow[] = [];

    for (const spec of OFFICIAL_PROVIDERS) {
      matchedKeys.add(spec.id);
      const catalogAgent = catalogById.get(spec.runtime);
      const account = accounts.find(item => !matchedAccountIds.has(item.id) && matchKeyForAccount(item) === spec.id) ?? null;
      if (account) matchedAccountIds.add(account.id);
      const writer = catalogAgent && catalogAgent.config_writer !== 'none'
        ? catalogAgent.config_writer
        : spec.configWriter ?? null;
      result.push({
        id: account?.id ?? spec.id,
        specId: spec.id,
        group: spec.group,
        runtime: spec.runtime,
        avatarRuntime: spec.avatarRuntime ?? spec.runtime,
        providerName: (spec.deprecated || spec.unsupported) ? spec.providerName : (account?.display_name || spec.providerName),
        subtitle: spec.subtitle,
        configWriter: writer,
        deprecated: Boolean(spec.deprecated),
        unsupported: Boolean(spec.unsupported),
        account,
        nativeLogin: loginsByRuntime[spec.runtime] ?? null,
      });
    }

    for (const account of accounts) {
      if (matchedAccountIds.has(account.id)) continue;
      const matchedSpecId = matchKeyForAccount(account);
      if (matchedSpecId && matchedKeys.has(matchedSpecId)) continue;
      const runtime = account.runtimes?.[0] ?? account.id;
      const catalogAgent = catalogById.get(runtime);
      result.push({
        id: account.id,
        specId: matchedSpecId ?? account.id,
        group: 'vendor-accounts',
        runtime,
        avatarRuntime: runtime,
        providerName: account.display_name || account.provider,
        subtitle: '原生 CLI 账户与本机配置',
        configWriter: catalogAgent && catalogAgent.config_writer !== 'none' ? catalogAgent.config_writer : null,
        deprecated: false,
        unsupported: catalogAgent?.integration_status === 'not_integrated',
        account,
        nativeLogin: loginsByRuntime[runtime] ?? null,
      });
    }

    return result;
  }, [accounts, catalog.agents, loginsByRuntime]);

  const groupedRows = useMemo(
    () => PROVIDER_GROUPS.map(group => ({
      ...group,
      items: rows.filter(row => row.group === group.id),
    })),
    [rows],
  );

  return (
    <section className="provider-accounts-panel" aria-label="AI 提供商账户">
      <div className="provider-accounts-toolbar">
        <p className="provider-accounts-intro">
          管理各 Agent 原生 CLI 与官方 OAuth 订阅账户；当 Agent 被 API 渠道或本机 Magpie 接管时，原生订阅登录处于暂停状态。
        </p>
        <IconButton
          size="sm"
          label="刷新提供商账户状态"
          icon={<RefreshCw size={14} className={loading ? 'spin' : undefined} />}
          busy={loading}
          disabled={!connected || loading}
          onClick={() => setLocalRefresh(value => value + 1)}
        />
      </div>

      {loading && rows.length === 0 && <InlineLoading>正在读取 AI 提供商账户…</InlineLoading>}
      {readError && (
        <ErrorNotice tone="warning" compact summary="部分账户状态未能从服务读取，已回退至本机登录检测。" detail={readError} />
      )}

      <div className="provider-accounts-groups">
        {groupedRows.map(group => (
          <div key={group.id} className="provider-accounts-group">
            <div className="provider-accounts-group-head">
              <h3>{group.label}</h3>
              <span className="provider-accounts-group-count tabular-nums">{group.items.length}</span>
            </div>

            <ul className="provider-accounts-card-group" aria-label={group.label}>
              {group.items.map(row => {
                const targetApplied = row.configWriter ? applied[row.configWriter] : undefined;
                const managed = targetApplied?.status === 'managed';
                const managedChannel = managed && targetApplied?.channel_id
                  ? channels.find(channel => channel.id === targetApplied.channel_id)
                  : undefined;
                const managedChannelName = managed
                  ? (managedChannel?.name ?? row.account?.active_channel_name ?? 'API 渠道')
                  : null;
                const overrideMode = resolveOverrideMode(managed, managedChannel, row.account);
                const isOverridden = overrideMode !== null;

                const nativeStatus = !isOverridden
                  ? nativeAccountStatusChip(row.unsupported, row.account, row.nativeLogin?.login)
                  : null;
                const isAntigravity = row.runtime === 'antigravity';
                const command = row.account?.login_command || loginCommand(row.runtime);
                const terminalOpen = Boolean(expandedTerminals[row.specId]);
                const loginMethod = !isOverridden
                  && row.nativeLogin?.login.state === 'logged_in'
                  && row.nativeLogin.login.method === 'account'
                  ? LOGIN_METHOD[row.nativeLogin.login.method]
                  : null;

                const activeChannelLabel = isOverridden
                  ? (managedChannelName || row.account?.active_channel_name || null)
                  : null;
                const activeBaseUrl = isOverridden
                  ? (managedChannel?.base_url || row.account?.active_base_url || null)
                  : null;
                const activeModel = row.account?.active_model
                  || (managed ? (targetApplied?.current?.model ?? managedChannel?.default_model ?? null) : null);

                const extraNotices = (row.account?.notices ?? []).filter(
                  notice => !(isOverridden && notice === row.account?.detail),
                );

                return (
                  <li
                    key={row.specId}
                    className="provider-account-item"
                    data-deprecated={row.deprecated ? 'true' : undefined}
                    data-unsupported={row.unsupported ? 'true' : undefined}
                    data-overridden={isOverridden ? overrideMode : undefined}
                  >
                    <article className="provider-account-row" aria-label={row.providerName}>
                      <header className="provider-account-head">
                        <div className="provider-account-identity">
                          <AgentAvatar runtime={row.avatarRuntime} className="provider-account-avatar" />
                          <div className="provider-account-copy">
                            <div className="provider-account-title-row">
                              <h3>{row.providerName}</h3>
                              {loginMethod && (
                                <span className="provider-account-method">{loginMethod}</span>
                              )}
                            </div>
                            <p className="provider-account-subtitle">
                              {managedChannelName
                                ? `当前已写入 API 渠道“${managedChannelName}”，可在 Agent 管理中随时切回原生账号。`
                                : isOverridden
                                  ? (row.account?.detail
                                    || (overrideMode === 'magpie'
                                      ? '当前本机配置正通过本机 Magpie 网关提供模型，未使用官方订阅账户。'
                                      : overrideMode === 'channel'
                                        ? '当前本机配置正通过 API 渠道提供模型，未使用官方订阅账户。'
                                        : '当前本机配置正通过自定义 API 提供模型，未使用官方订阅账户。'))
                                  : row.subtitle}
                            </p>
                          </div>
                        </div>

                        <div className="provider-account-right">
                          {overrideMode === 'magpie' ? (
                            <StatusChip tone="teal">
                              <MagpieIcon size={11} />
                              <span>本机 Magpie 接管</span>
                            </StatusChip>
                          ) : overrideMode === 'channel' ? (
                            <StatusChip tone="teal">API 渠道接管</StatusChip>
                          ) : overrideMode === 'custom_api' ? (
                            <StatusChip tone="teal">自定义 API 接管</StatusChip>
                          ) : nativeStatus ? (
                            <StatusChip tone={nativeStatus.tone} dot={nativeStatus.dot}>{nativeStatus.label}</StatusChip>
                          ) : null}

                          <div className="provider-account-actions">
                            {isOverridden ? (
                              <>
                                {onOpenAgent && (
                                  <Button
                                    size="sm"
                                    variant="secondary"
                                    onClick={() => onOpenAgent(row.runtime)}
                                  >
                                    <span>管理 Agent 路由</span>
                                    <ArrowUpRight size={13} aria-hidden="true" />
                                  </Button>
                                )}
                                {onOpenChannels && (
                                  <Button
                                    size="sm"
                                    variant="quiet"
                                    onClick={onOpenChannels}
                                  >
                                    查看 API 渠道
                                  </Button>
                                )}
                              </>
                            ) : (
                              <>
                                {!isAntigravity && !row.unsupported && (
                                  <Button
                                    size="sm"
                                    variant="secondary"
                                    icon={<Terminal size={13} aria-hidden="true" />}
                                    aria-expanded={terminalOpen}
                                    onClick={() => setExpandedTerminals(current => ({ ...current, [row.specId]: !current[row.specId] }))}
                                  >
                                    原生登录
                                    <ChevronDown size={13} aria-hidden="true" className={terminalOpen ? 'magpie-chevron is-open' : 'magpie-chevron'} />
                                  </Button>
                                )}
                                {onOpenAgent && (
                                  <Button
                                    size="sm"
                                    variant="quiet"
                                    onClick={() => onOpenAgent(row.runtime)}
                                  >
                                    {row.unsupported ? '查看详情' : '配置 Agent'}
                                    <ArrowUpRight size={13} aria-hidden="true" />
                                  </Button>
                                )}
                              </>
                            )}
                          </div>
                        </div>
                      </header>

                      {(activeChannelLabel || activeBaseUrl || activeModel) && (
                        <div className="provider-account-route-meta">
                          {activeChannelLabel && (
                            <span className="provider-account-route-chip">
                              {overrideMode === 'magpie'
                                ? <MagpieIcon size={11} />
                                : <KeyRound size={11} aria-hidden="true" />}
                              <span>{activeChannelLabel}</span>
                            </span>
                          )}
                          {activeBaseUrl && (
                            <span className="provider-account-route-chip">
                              <code>{activeBaseUrl}</code>
                            </span>
                          )}
                          {activeModel && (
                            <span className="provider-account-route-chip">
                              <ModelBrandIcon model={activeModel} size={12} />
                              <code>{activeModel}</code>
                            </span>
                          )}
                        </div>
                      )}

                      {extraNotices.length > 0 && (
                        <div className="provider-account-notices">
                          {extraNotices.map((notice, index) => (
                            <p key={index} className="choice-help">{notice}</p>
                          ))}
                        </div>
                      )}

                      {isAntigravity && (
                        <div className="provider-account-embed">
                          <AntigravityAuth
                            api={api}
                            runtimeApi={runtimeApi}
                            projectId={projectId}
                            connected={connected}
                            onChanged={() => {
                              setLocalRefresh(value => value + 1);
                              onChanged?.();
                            }}
                            onFailure={onFailure}
                          />
                        </div>
                      )}

                      {!isAntigravity && !isOverridden && !row.unsupported && terminalOpen && (
                        <div className="provider-account-login-drawer">
                          {command && (
                            <div className="native-login-command">
                              <code>{command}</code>
                              <MessageActions text={command} label={`复制 ${row.providerName} 登录命令`} />
                            </div>
                          )}
                          <NativeLoginTerminal
                            api={runtimeApi}
                            runtime={row.runtime}
                            projectId={projectId}
                            connected={connected}
                            revision={refreshNonce + localRefresh}
                          />
                        </div>
                      )}
                    </article>
                  </li>
                );
              })}
            </ul>
          </div>
        ))}
      </div>

      <aside className="provider-accounts-api-callout" aria-label="纯 API Key 服务说明">
        <span className="provider-accounts-api-callout-icon" aria-hidden="true">
          <KeyRound size={15} />
        </span>
        <p className="provider-accounts-api-callout-copy">
          智谱 GLM、火山方舟、DeepSeek API 或第三方中转站等纯 API Key 服务，请前往「API 渠道」统一管理。
        </p>
        {onOpenChannels && (
          <Button size="sm" variant="secondary" onClick={onOpenChannels}>
            <span>前往 API 渠道</span>
            <ArrowRight size={13} aria-hidden="true" />
          </Button>
        )}
      </aside>
    </section>
  );
}
