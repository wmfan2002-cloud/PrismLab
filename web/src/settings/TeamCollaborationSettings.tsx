import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { Check, ChevronRight, RefreshCw, Search, Users, X } from 'lucide-react';
import type { ApiClient } from '../api';
import AgentAvatar from '../chat/AgentAvatar';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import type { RuntimeOption } from '../chat/types';
import { Button, EmptyState, IconButton, publishToast } from '../ui';
import { ErrorNotice } from './ErrorNotice';
import { asConfigError, type AgentConfigApi, type AgentConfigError } from './api';
import type {
  AgentEntry,
  AgentModelsView,
  Catalog,
  Detections,
  DiscoveryItem,
  TeamMemberPreference,
  TeamPreferences,
} from './types';

const MAX_ROLE_CHARS = 500;
const ROLE_SAVE_DEBOUNCE_MS = 600;
const AUTO_MODEL_LABEL = '自动';
const CUSTOM_MODEL_SENTINEL = '__custom__';
const VERSION_PLACEHOLDERS = new Set(['版本未读取', '版本读取失败', '未能识别版本号']);
/** After this long the first local scan is called out as slow instead of looking stuck. */
const SLOW_DETECTION_MS = 4000;
const SKELETON_ROWS = 5;

type SaveState = 'idle' | 'saving' | 'saved' | 'error';
type FilterTab = 'all' | 'enabled';
const FILTER_TABS: readonly (readonly [FilterTab, string])[] = [
  ['all', '全部'],
  ['enabled', '已启用'],
];

type AgentRowItem = {
  id: string;
  displayName: string;
  installed: boolean;
  version: string | null;
  integrationStatus: AgentEntry['integration_status'] | string;
};

type ModelCacheEntry = {
  loading: boolean;
  loaded: boolean;
  error: string;
  view: AgentModelsView | null;
};

function cleanVersionTag(raw?: string | null): string | null {
  const trimmed = raw?.trim();
  if (!trimmed || VERSION_PLACEHOLDERS.has(trimmed)) return null;
  return /^v\d/i.test(trimmed) ? trimmed.slice(1) : trimmed;
}

function discoveryVersion(item?: DiscoveryItem, runtime?: RuntimeOption): string | null {
  if (item?.executables.length) {
    for (const executable of item.executables) {
      const probe = item.versions.find(version => version.executable === executable.executable);
      if (probe?.version && !probe.code) {
        const clean = cleanVersionTag(probe.version);
        if (clean) return clean;
      }
      if (executable.package_version) {
        const clean = cleanVersionTag(executable.package_version);
        if (clean) return clean;
      }
    }
  }
  return cleanVersionTag(runtime?.detection.version);
}

function normalizePreferences(raw?: Partial<TeamPreferences> | null): TeamPreferences {
  const members: Record<string, TeamMemberPreference> = {};
  if (raw?.members && typeof raw.members === 'object') {
    for (const [id, entry] of Object.entries(raw.members)) {
      if (!entry || typeof entry !== 'object') continue;
      const defaultModel = typeof entry.default_model === 'string' && entry.default_model.trim()
        ? entry.default_model.trim()
        : null;
      const roleDescription = typeof entry.role_description === 'string' && entry.role_description.trim()
        ? entry.role_description.trim().slice(0, MAX_ROLE_CHARS)
        : null;
      members[id] = {
        enabled: entry.enabled !== false,
        default_model: defaultModel,
        role_description: roleDescription,
      };
    }
  }
  return {
    mode: raw?.mode === 'all_installed' ? 'all_installed' : 'selected',
    members,
  };
}

function isAgentEnabled(prefs: TeamPreferences, agentId: string, installed = true): boolean {
  const entry = prefs.members[agentId];
  if (prefs.mode === 'all_installed') {
    if (!installed) return entry?.enabled === true;
    return entry ? entry.enabled !== false : true;
  }
  return entry?.enabled === true;
}

function matchesTab(_agent: AgentRowItem, tab: FilterTab, enabled: boolean): boolean {
  if (tab === 'enabled') return enabled;
  return true;
}

export type TeamCollaborationSettingsProps = {
  api: AgentConfigApi;
  runtimeApi: ApiClient;
  catalog: Catalog;
  detections: Detections;
  connected: boolean;
  disabled?: boolean;
  refreshNonce?: number;
  onFailure?: (error: AgentConfigError) => void;
  onOpenDirectory?: () => void;
};

/**
 * Global default team collaboration settings.
 * New conversations and conversations without a custom override inherit this configuration.
 */
export default function TeamCollaborationSettings({
  api,
  runtimeApi,
  catalog,
  detections,
  connected,
  disabled = false,
  refreshNonce = 0,
  onFailure,
  onOpenDirectory,
}: TeamCollaborationSettingsProps) {
  const [prefs, setPrefs] = useState<TeamPreferences>(() => ({ mode: 'selected', members: {} }));
  const prefsRef = useRef(prefs);
  prefsRef.current = prefs;

  const [prefsLoading, setPrefsLoading] = useState(true);
  const [loadError, setLoadError] = useState('');
  const [saveState, setSaveState] = useState<SaveState>('idle');
  const [saveError, setSaveError] = useState('');
  const [reloadNonce, setReloadNonce] = useState(0);

  const [runtimesById, setRuntimesById] = useState<Record<string, RuntimeOption> | null>(null);
  const [runtimesLoading, setRuntimesLoading] = useState(false);

  const [activeTab, setActiveTab] = useState<FilterTab>('all');
  const [query, setQuery] = useState('');
  const [modelCache, setModelCache] = useState<Record<string, ModelCacheEntry>>({});
  const modelCacheRef = useRef(modelCache);
  modelCacheRef.current = modelCache;

  const [customModelOpen, setCustomModelOpen] = useState<Record<string, boolean>>({});
  const [customModelDrafts, setCustomModelDrafts] = useState<Record<string, string>>({});
  const [roleDrafts, setRoleDrafts] = useState<Record<string, string>>({});

  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;
  const saveSeqRef = useRef(0);
  const savedTimerRef = useRef(0);
  const roleDebounceTimersRef = useRef<Record<string, number>>({});
  const forceRuntimeRefreshRef = useRef(false);

  useEffect(() => () => {
    window.clearTimeout(savedTimerRef.current);
    for (const timer of Object.values(roleDebounceTimersRef.current)) {
      window.clearTimeout(timer);
    }
  }, []);

  useEffect(() => {
    if (!connected) {
      setPrefsLoading(false);
      return;
    }
    let active = true;
    setPrefsLoading(true);
    setLoadError('');
    api.getTeamPreferences()
      .then(result => {
        if (!active) return;
        const normalized = normalizePreferences(result);
        setPrefs(normalized);
        prefsRef.current = normalized;
        setRoleDrafts(Object.fromEntries(
          Object.entries(normalized.members)
            .filter(([, entry]) => Boolean(entry.role_description))
            .map(([id, entry]) => [id, entry.role_description ?? '']),
        ));
      })
      .catch(error => {
        if (!active) return;
        const next = asConfigError(error);
        if (next.status === 401 || next.status === 0) failureRef.current?.(next);
        setLoadError(next.message);
      })
      .finally(() => {
        if (active) setPrefsLoading(false);
      });
    return () => { active = false; };
  }, [api, connected, refreshNonce, reloadNonce]);

  useEffect(() => {
    if (!connected) return;
    let active = true;
    setRuntimesLoading(true);
    const refresh = forceRuntimeRefreshRef.current;
    forceRuntimeRefreshRef.current = false;
    runtimeApi.agentRuntimes(refresh ? { refresh: true } : undefined)
      .then(result => {
        if (!active) return;
        setRuntimesById(Object.fromEntries(result.items.map(item => [item.runtime, item])));
      })
      .catch(() => { /* Fall back cleanly to catalog + scan detections. */ })
      .finally(() => {
        if (active) setRuntimesLoading(false);
      });
    return () => { active = false; };
  }, [runtimeApi, connected, refreshNonce, reloadNonce]);

  const discoveryById = useMemo(() => {
    if (detections.state !== 'succeeded' || !detections.result) return new Map<string, DiscoveryItem>();
    return new Map(detections.result.items.map(item => [item.agent_id, item]));
  }, [detections]);

  const allAgents = useMemo<AgentRowItem[]>(() => {
    const items: AgentRowItem[] = [];
    const seen = new Set<string>();
    const integrationOrder: Record<string, number> = {
      integrated: 0,
      experimental: 1,
      driver_pending: 2,
      not_integrated: 3,
    };

    for (const agent of catalog.agents) {
      seen.add(agent.id);
      const discovery = discoveryById.get(agent.id);
      const runtime = runtimesById?.[agent.id];
      const installed = discovery
        ? discovery.status === 'executable_found'
        : runtime?.detection.status === 'found';
      items.push({
        id: agent.id,
        displayName: agent.display_name,
        installed,
        version: discoveryVersion(discovery, runtime),
        integrationStatus: agent.integration_status,
      });
    }

    if (runtimesById) {
      for (const runtime of Object.values(runtimesById)) {
        if (seen.has(runtime.runtime)) continue;
        seen.add(runtime.runtime);
        const discovery = discoveryById.get(runtime.runtime);
        const installed = discovery
          ? discovery.status === 'executable_found'
          : runtime.detection.status === 'found';
        items.push({
          id: runtime.runtime,
          displayName: runtime.display_name,
          installed,
          version: discoveryVersion(discovery, runtime),
          integrationStatus: runtime.integration_status,
        });
      }
    }

    return items.sort((left, right) => {
      if (left.installed !== right.installed) return Number(right.installed) - Number(left.installed);
      const leftOrder = integrationOrder[left.integrationStatus] ?? 9;
      const rightOrder = integrationOrder[right.integrationStatus] ?? 9;
      if (leftOrder !== rightOrder) return leftOrder - rightOrder;
      return 0;
    });
  }, [catalog.agents, discoveryById, runtimesById]);

  const installedAgents = useMemo(() => allAgents.filter(agent => agent.installed), [allAgents]);
  const uninstalledAgents = useMemo(() => allAgents.filter(agent => !agent.installed), [allAgents]);

  const enabledCount = useMemo(
    () => installedAgents.filter(agent => isAgentEnabled(prefs, agent.id)).length,
    [installedAgents, prefs],
  );
  const tabCounts = useMemo(() => ({
    all: installedAgents.length,
    enabled: enabledCount,
  }), [installedAgents, enabledCount]);

  const needle = query.trim().toLocaleLowerCase();
  const visibleInstalled = useMemo(
    () => installedAgents.filter(agent => {
      const enabled = isAgentEnabled(prefs, agent.id, true);
      if (!matchesTab(agent, activeTab, enabled)) return false;
      if (!needle) return true;
      return `${agent.displayName} ${agent.id}`.toLocaleLowerCase().includes(needle);
    }),
    [installedAgents, prefs, activeTab, needle],
  );
  const visibleUninstalled = useMemo(
    () => uninstalledAgents.filter(agent => {
      const enabled = isAgentEnabled(prefs, agent.id, false);
      if (!matchesTab(agent, activeTab, enabled)) return false;
      if (!needle) return true;
      return `${agent.displayName} ${agent.id}`.toLocaleLowerCase().includes(needle);
    }),
    [uninstalledAgents, prefs, activeTab, needle],
  );

  const controlsDisabled = disabled || !connected || prefsLoading || Boolean(loadError);

  const commitPreferences = useCallback(async (nextPrefs: TeamPreferences, previousPrefs: TeamPreferences) => {
    const seq = ++saveSeqRef.current;
    window.clearTimeout(savedTimerRef.current);
    setPrefs(nextPrefs);
    prefsRef.current = nextPrefs;
    setSaveState('saving');
    setSaveError('');
    try {
      const saved = normalizePreferences(await api.saveTeamPreferences(nextPrefs));
      if (seq !== saveSeqRef.current) return;
      setPrefs(saved);
      prefsRef.current = saved;
      setSaveState('saved');
      savedTimerRef.current = window.setTimeout(() => {
        setSaveState(current => (current === 'saved' ? 'idle' : current));
      }, 2400);
    } catch (error) {
      if (seq !== saveSeqRef.current) return;
      const next = asConfigError(error);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setPrefs(previousPrefs);
      prefsRef.current = previousPrefs;
      setSaveState('error');
      setSaveError(next.message);
      publishToast({
        id: 'team-preferences-save-error',
        message: '保存协作团队配置失败，已还原更改。',
        tone: 'error',
        durationMs: 5000,
      });
    }
  }, [api]);

  const ensureModelsLoaded = useCallback((agentId: string, force = false) => {
    if (!connected) return;
    const current = modelCacheRef.current[agentId];
    if (!force && (current?.loading || current?.loaded)) return;
    setModelCache(previous => ({
      ...previous,
      [agentId]: {
        loading: true,
        loaded: previous[agentId]?.loaded ?? false,
        error: '',
        view: previous[agentId]?.view ?? null,
      },
    }));
    api.agentModels(agentId)
      .then(view => {
        setModelCache(previous => ({
          ...previous,
          [agentId]: { loading: false, loaded: true, error: '', view },
        }));
      })
      .catch(error => {
        const next = asConfigError(error);
        if (next.status === 401 || next.status === 0) failureRef.current?.(next);
        setModelCache(previous => ({
          ...previous,
          [agentId]: {
            loading: false,
            loaded: false,
            error: next.message,
            view: previous[agentId]?.view ?? null,
          },
        }));
      });
  }, [api, connected]);

  function toggleMember(agentId: string, nextEnabled: boolean) {
    if (controlsDisabled) return;
    const prev = prefsRef.current;
    const nextMembers: Record<string, TeamMemberPreference> = { ...prev.members };
    let nextMode: TeamPreferences['mode'] = prev.mode;

    if (prev.mode === 'all_installed' && !nextEnabled) {
      nextMode = 'selected';
      for (const agent of installedAgents) {
        const existing = nextMembers[agent.id];
        nextMembers[agent.id] = {
          enabled: agent.id === agentId ? false : (existing ? existing.enabled !== false : true),
          default_model: existing?.default_model ?? null,
          role_description: existing?.role_description ?? null,
        };
      }
    } else {
      const existing = nextMembers[agentId];
      nextMembers[agentId] = {
        enabled: nextEnabled,
        default_model: existing?.default_model ?? null,
        role_description: existing?.role_description ?? null,
      };
    }

    void commitPreferences({ mode: nextMode, members: nextMembers }, prev);
  }

  function enableAll() {
    if (controlsDisabled || installedAgents.length === 0) return;
    const prev = prefsRef.current;
    const nextMembers: Record<string, TeamMemberPreference> = { ...prev.members };
    for (const agent of installedAgents) {
      const existing = nextMembers[agent.id];
      nextMembers[agent.id] = {
        enabled: true,
        default_model: existing?.default_model ?? null,
        role_description: existing?.role_description ?? null,
      };
    }
    void commitPreferences({ mode: 'all_installed', members: nextMembers }, prev);
  }

  function disableAll() {
    if (controlsDisabled || enabledCount === 0) return;
    const prev = prefsRef.current;
    const nextMembers: Record<string, TeamMemberPreference> = { ...prev.members };
    for (const agent of installedAgents) {
      const existing = nextMembers[agent.id];
      nextMembers[agent.id] = {
        enabled: false,
        default_model: existing?.default_model ?? null,
        role_description: existing?.role_description ?? null,
      };
    }
    void commitPreferences({ mode: 'selected', members: nextMembers }, prev);
  }

  function updateDefaultModel(agentId: string, model: string | null) {
    if (controlsDisabled) return;
    const prev = prefsRef.current;
    const normalizedModel = model?.trim() || null;
    const existing = prev.members[agentId];
    const currentModel = existing?.default_model ?? null;
    if (normalizedModel === currentModel) return;

    const nextPrefs: TeamPreferences = {
      mode: prev.mode,
      members: {
        ...prev.members,
        [agentId]: {
          enabled: existing ? existing.enabled : isAgentEnabled(prev, agentId),
          default_model: normalizedModel,
          role_description: existing?.role_description ?? null,
        },
      },
    };
    void commitPreferences(nextPrefs, prev);
  }

  function clearRoleDebounce(agentId: string) {
    const timer = roleDebounceTimersRef.current[agentId];
    if (timer) {
      window.clearTimeout(timer);
      delete roleDebounceTimersRef.current[agentId];
    }
  }

  const updateRoleDescription = useCallback((agentId: string, rawDescription: string | null) => {
    clearRoleDebounce(agentId);
    if (controlsDisabled) return;
    const prev = prefsRef.current;
    const normalized = rawDescription?.trim().slice(0, MAX_ROLE_CHARS) || null;
    const existing = prev.members[agentId];
    const currentDescription = existing?.role_description ?? null;

    setRoleDrafts(current => {
      if (!normalized) {
        if (!(agentId in current)) return current;
        const copy = { ...current };
        delete copy[agentId];
        return copy;
      }
      return { ...current, [agentId]: normalized };
    });

    if (normalized === currentDescription) return;
    const nextPrefs: TeamPreferences = {
      mode: prev.mode,
      members: {
        ...prev.members,
        [agentId]: {
          enabled: existing ? existing.enabled : isAgentEnabled(prev, agentId),
          default_model: existing?.default_model ?? null,
          role_description: normalized,
        },
      },
    };
    void commitPreferences(nextPrefs, prev);
  }, [commitPreferences, controlsDisabled]);

  function handleRoleInputChange(agentId: string, value: string) {
    setRoleDrafts(current => ({ ...current, [agentId]: value }));
    clearRoleDebounce(agentId);
    roleDebounceTimersRef.current[agentId] = window.setTimeout(() => {
      updateRoleDescription(agentId, value);
    }, ROLE_SAVE_DEBOUNCE_MS);
  }

  function handleRoleKeyDown(event: KeyboardEvent<HTMLInputElement>, agentId: string, currentValue: string) {
    if (event.key === 'Enter' && !event.nativeEvent.isComposing && event.keyCode !== 229) {
      event.preventDefault();
      updateRoleDescription(agentId, currentValue);
    }
  }

  function commitCustomModel(agentId: string) {
    const draft = (customModelDrafts[agentId] ?? '').trim();
    setCustomModelOpen(current => ({ ...current, [agentId]: false }));
    updateDefaultModel(agentId, draft || null);
  }

  function handleCustomModelKey(event: KeyboardEvent<HTMLInputElement>, agentId: string) {
    if (event.key === 'Enter' && !event.nativeEvent.isComposing && event.keyCode !== 229) {
      event.preventDefault();
      commitCustomModel(agentId);
    } else if (event.key === 'Escape') {
      event.preventDefault();
      setCustomModelOpen(current => ({ ...current, [agentId]: false }));
    }
  }

  const detectionPending = detections.state !== 'succeeded' && runtimesById === null && runtimesLoading;
  const [slowDetection, setSlowDetection] = useState(false);
  useEffect(() => {
    if (!detectionPending) {
      setSlowDetection(false);
      return;
    }
    const timer = window.setTimeout(() => setSlowDetection(true), SLOW_DETECTION_MS);
    return () => window.clearTimeout(timer);
  }, [detectionPending]);

  const statusBadgeText = saveState === 'saving'
    ? '正在保存…'
    : saveState === 'saved'
      ? '已保存'
      : saveState === 'error'
        ? '保存失败'
        : '自动保存';
  const allEnabled = installedAgents.length > 0 && enabledCount === installedAgents.length;
  const summaryText = detectionPending
    ? (slowDetection ? '仍在检测本机 Agent，首次检测可能需要几十秒…' : '正在检测本机 Agent…')
    : prefsLoading
      ? `已安装 ${installedAgents.length} · 正在读取团队配置…`
      : `已安装 ${installedAgents.length} · 已接入 ${enabledCount}`;

  function retryDetection() {
    forceRuntimeRefreshRef.current = true;
    setReloadNonce(value => value + 1);
  }

  function renderStatus(_agent: AgentRowItem) {
    return null;
  }

  function renderDetail(agent: AgentRowItem) {
    const member = prefs.members[agent.id];
    const savedModel = member?.default_model ?? null;
    const savedRole = member?.role_description ?? null;
    const modelState = modelCache[agent.id];
    const modelItems = modelState?.view?.items ?? [];
    const nativeDefaultModel = modelState?.view?.default_model?.trim() || null;
    const autoOptionLabel = nativeDefaultModel ? `${nativeDefaultModel}（默认）` : AUTO_MODEL_LABEL;
    const hasCustomSavedModel = Boolean(savedModel && !modelItems.some(item => item.id === savedModel));
    const isCustomOpen = Boolean(customModelOpen[agent.id]);
    const effectiveModel = savedModel || nativeDefaultModel;
    const roleDraft = agent.id in roleDrafts ? roleDrafts[agent.id] : (savedRole ?? '');

    return (
      <div className="team-roster-detail">
        <div className="team-roster-field">
          <label className="team-roster-field-label" htmlFor={`team-model-${agent.id}`}>默认模型</label>
          {!isCustomOpen ? (
            <div className="team-roster-model-select-wrap">
              <span className="team-roster-model-prefix" aria-hidden="true">
                <ModelBrandIcon model={effectiveModel} size={13} />
              </span>
              <select
                id={`team-model-${agent.id}`}
                className="select team-roster-select has-model-icon"
                value={savedModel ?? ''}
                disabled={controlsDisabled}
                title={savedModel ?? autoOptionLabel}
                onPointerEnter={() => ensureModelsLoaded(agent.id)}
                onFocus={() => ensureModelsLoaded(agent.id)}
                onMouseDown={() => ensureModelsLoaded(agent.id)}
                onChange={event => {
                  const value = event.target.value;
                  if (value === CUSTOM_MODEL_SENTINEL) {
                    setCustomModelDrafts(current => ({ ...current, [agent.id]: savedModel ?? '' }));
                    setCustomModelOpen(current => ({ ...current, [agent.id]: true }));
                    return;
                  }
                  updateDefaultModel(agent.id, value || null);
                }}
              >
                <option value="">{autoOptionLabel}</option>
                {hasCustomSavedModel && savedModel && (
                  <option value={savedModel}>{savedModel}</option>
                )}
                {modelItems.map(item => (
                  <option key={item.id} value={item.id}>
                    {item.label && item.label !== item.id ? `${item.label} (${item.id})` : item.id}
                  </option>
                ))}
                <option value={CUSTOM_MODEL_SENTINEL}>自定义模型…</option>
              </select>
            </div>
          ) : (
            <div className="team-roster-custom">
              <div className="team-roster-model-select-wrap team-roster-custom-input-wrap">
                <span className="team-roster-model-prefix" aria-hidden="true">
                  <ModelBrandIcon model={customModelDrafts[agent.id] || effectiveModel} size={13} />
                </span>
                <input
                  type="text"
                  className="input team-roster-input team-roster-mono has-model-icon"
                  aria-label={`${agent.displayName} 自定义默认模型 ID`}
                  placeholder="输入模型 ID，留空恢复自动"
                  value={customModelDrafts[agent.id] ?? ''}
                  disabled={controlsDisabled}
                  onChange={event => setCustomModelDrafts(current => ({ ...current, [agent.id]: event.target.value }))}
                  onKeyDown={event => handleCustomModelKey(event, agent.id)}
                />
              </div>
              <Button size="sm" variant="secondary" disabled={controlsDisabled} onClick={() => commitCustomModel(agent.id)}>
                确定
              </Button>
              <Button
                size="sm"
                variant="quiet"
                disabled={controlsDisabled}
                onClick={() => setCustomModelOpen(current => ({ ...current, [agent.id]: false }))}
              >
                取消
              </Button>
            </div>
          )}
          {(modelState?.loading || modelState?.error) && (
            <div className="team-roster-field-meta">
              {modelState.loading && <span role="status">正在读取模型…</span>}
              {modelState.error && (
                <>
                  <span>模型读取失败。</span>
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => ensureModelsLoaded(agent.id, true)}
                  >
                    重试
                  </button>
                </>
              )}
            </div>
          )}
        </div>

        <div className="team-roster-field">
          <label className="team-roster-field-label" htmlFor={`team-role-${agent.id}`}>分工说明</label>
          <div className="team-roster-role">
            <input
              id={`team-role-${agent.id}`}
              type="text"
              className="input team-roster-input"
              maxLength={MAX_ROLE_CHARS}
              aria-label={`${agent.displayName} 分工说明`}
              placeholder="例如：代码审查（可留空）"
              value={roleDraft}
              disabled={controlsDisabled}
              onChange={event => handleRoleInputChange(agent.id, event.target.value)}
              onBlur={event => updateRoleDescription(agent.id, event.target.value)}
              onKeyDown={event => handleRoleKeyDown(event, agent.id, event.currentTarget.value)}
            />
            {roleDraft && (
              <IconButton
                size="sm"
                label={`清空 ${agent.displayName} 分工说明`}
                icon={<X size={14} />}
                disabled={controlsDisabled}
                onClick={() => updateRoleDescription(agent.id, null)}
              />
            )}
          </div>
        </div>
      </div>
    );
  }

  function renderAgentRow(agent: AgentRowItem) {
    const enabled = isAgentEnabled(prefs, agent.id, agent.installed);
    const switchDisabled = controlsDisabled || (!agent.installed && !enabled);
    const switchPending = prefsLoading && !loadError;

    return (
      <li key={agent.id} className="team-roster-item">
        <article
          className="team-roster-card"
          data-enabled={enabled ? 'true' : 'false'}
          data-installed={agent.installed ? 'true' : 'false'}
          aria-label={agent.displayName}
        >
          <div className="team-roster-row">
            <AgentAvatar runtime={agent.id} className="team-roster-avatar" />
            <div className="team-roster-identity">
              <strong className="team-roster-name" title={agent.displayName}>{agent.displayName}</strong>
              <span className="team-roster-meta">
                <code className="team-roster-id">{agent.id}</code>
                {agent.version && <span className="tabular-nums">{agent.version}</span>}
                {renderStatus(agent)}
              </span>
            </div>
            {switchPending ? (
              <span className="team-roster-switch-pending" aria-hidden />
            ) : (
              <label className="team-roster-switch">
                {!agent.installed && !enabled && <span className="team-roster-switch-note">未安装</span>}
                <input
                  type="checkbox"
                  className="switch"
                  role="switch"
                  aria-label={`接入团队 · ${agent.displayName}`}
                  aria-checked={enabled}
                  checked={enabled}
                  disabled={switchDisabled}
                  onChange={event => toggleMember(agent.id, event.target.checked)}
                />
              </label>
            )}
          </div>
          {enabled && !switchPending && renderDetail(agent)}
        </article>
      </li>
    );
  }

  return (
    <section className="team-roster-page" aria-labelledby="team-collab-title">
      <header className="preferences-heading team-roster-heading">
        <div>
          <h2 id="team-collab-title">协作偏好</h2>
          <p>仅在新对话未选用命名团队预设时作为默认成员、模型与分工生效，也可在单个对话内调整。</p>
        </div>
        <span className="preference-save-state" data-state={saveState} role="status">
          {saveState === 'saved' && <Check size={12} aria-hidden />}
          {statusBadgeText}
        </span>
      </header>

      <div className="team-global-preset-note" role="note">
        <Users size={14} aria-hidden="true" />
        <span>需要多套可复用的命名团队预设时，请在工作台左侧栏进入「<strong>团队</strong>」创建与切换。</span>
      </div>

      {loadError && (
        <ErrorNotice
          tone="error"
          role="alert"
          title="无法读取协作团队配置"
          summary="请重试。"
          detail={loadError}
          action={(
            <Button
              size="sm"
              variant="secondary"
              icon={<RefreshCw size={14} />}
              disabled={!connected || prefsLoading}
              onClick={() => setReloadNonce(value => value + 1)}
            >
              重新读取
            </Button>
          )}
        />
      )}

      {saveState === 'error' && saveError && (
        <ErrorNotice tone="error" compact role="alert" summary="保存失败，已还原更改。" detail={saveError} />
      )}

      <div className="team-roster-toolbar">
        <label className="search-box team-roster-search">
          <Search size={14} aria-hidden />
          <input
            type="search"
            aria-label="筛选 Agent"
            placeholder="搜索名称或标识…"
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
          {query && (
            <IconButton size="sm" label="清空筛选" icon={<X size={14} />} onClick={() => setQuery('')} />
          )}
        </label>
        <div className="team-roster-filter" role="tablist" aria-label="Agent 筛选分组">
          {FILTER_TABS.map(([key, label]) => (
            <button
              key={key}
              type="button"
              role="tab"
              className="team-roster-filter-option"
              aria-selected={activeTab === key}
              onClick={() => setActiveTab(key)}
            >
              <span>{label}</span>
              <span className="team-roster-filter-count tabular-nums">{tabCounts[key]}</span>
            </button>
          ))}
        </div>
      </div>

      {!loadError && (
        <div className="team-roster" aria-busy={detectionPending || prefsLoading || undefined}>
          <div className="team-roster-head">
            <span className="team-roster-summary tabular-nums" role="status">{summaryText}</span>
            {!detectionPending && installedAgents.length > 0 && (
              <div className="team-roster-bulk">
                {!(prefs.mode === 'all_installed' && allEnabled) && (
                  <Button size="sm" variant="quiet" disabled={controlsDisabled} onClick={enableAll}>
                    全部接入
                  </Button>
                )}
                {enabledCount > 0 && (
                  <Button size="sm" variant="quiet" disabled={controlsDisabled} onClick={disableAll}>
                    全部取消
                  </Button>
                )}
              </div>
            )}
          </div>

          {detectionPending ? (
            <ul className="team-roster-list team-roster-skeleton" aria-hidden>
              {Array.from({ length: SKELETON_ROWS }, (_, index) => (
                <li key={index} className="team-roster-item">
                  <div className="team-roster-row">
                    <span className="team-roster-skeleton-avatar" />
                    <span className="team-roster-skeleton-bar" />
                    <span className="team-roster-switch-pending" />
                  </div>
                </li>
              ))}
            </ul>
          ) : installedAgents.length === 0 ? (
            <EmptyState
              compact
              icon={<Users size={24} />}
              title="未检测到已安装的 Agent"
              action={(
                <div className="team-roster-empty-actions">
                  <Button size="sm" variant="secondary" icon={<RefreshCw size={14} />} disabled={!connected} onClick={retryDetection}>
                    重新检测
                  </Button>
                  {onOpenDirectory && (
                    <Button size="sm" variant="quiet" onClick={onOpenDirectory}>
                      前往 Agent 管理
                    </Button>
                  )}
                </div>
              )}
            >
              检测到本机 Agent 后可在此加入团队。
            </EmptyState>
          ) : visibleInstalled.length === 0 ? (
            <EmptyState
              compact
              icon={<Search size={24} />}
              title="没有匹配的 Agent"
              action={
                <Button
                  size="sm"
                  variant="secondary"
                  onClick={() => {
                    setQuery('');
                    setActiveTab('all');
                  }}
                >
                  重置筛选
                </Button>
              }
            >
              试试切换分组或换个关键词。
            </EmptyState>
          ) : (
            <ul className="team-roster-list" aria-label="已安装的协作团队 Agent">
              {visibleInstalled.map(renderAgentRow)}
            </ul>
          )}
        </div>
      )}

      {!loadError && !detectionPending && visibleUninstalled.length > 0 && (
        <details className="team-roster-more">
          <summary>
            <ChevronRight size={14} className="team-roster-more-chevron" aria-hidden />
            <span>未在本机检测到</span>
            <span className="team-roster-more-count tabular-nums">{visibleUninstalled.length}</span>
            {onOpenDirectory && (
              <button
                type="button"
                className="text-button team-roster-more-link"
                onClick={event => {
                  event.preventDefault();
                  onOpenDirectory();
                }}
              >
                查看安装说明
              </button>
            )}
          </summary>
          <ul className="team-roster-list" aria-label="未安装的目录 Agent">
            {visibleUninstalled.map(renderAgentRow)}
          </ul>
        </details>
      )}
    </section>
  );
}
