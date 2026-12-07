import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from 'react';
import { BookmarkPlus, Check, ChevronRight, RefreshCw, RotateCcw, Search, Users, X } from 'lucide-react';
import { asApiError, newId, type ApiClient, type ApiError } from '../api';
import type { TeamMemberPreference, TeamPreferences } from '../settings/types';
import { TeamPresetsApi } from '../teams/api';
import type { TeamPreset } from '../teams/types';
import { Button, EmptyState, Hint, IconButton, Notice, publishToast } from '../ui';
import { ContextSurface } from '../ui/ContextSurface';
import AgentAvatar from './AgentAvatar';
import type { NativeModelChoice } from './nativeModels';
import type { ConversationTeamPreferencesView, RuntimeOption } from './types';
import TechnicalDetails from './TechnicalDetails';

const MAX_ROLE_CHARS = 500;
const ROLE_SAVE_DEBOUNCE_MS = 600;
const AUTO_MODEL_LABEL = '自动';
const CUSTOM_MODEL_SENTINEL = '__custom__';
const EXPERIMENTAL_TOOLTIP = '尚未完成双角色实测';
const VERSION_PLACEHOLDERS = new Set(['版本未读取', '版本读取失败', '未能识别版本号']);
const SKELETON_ROWS = 5;

type SaveState = 'idle' | 'saving' | 'saved' | 'error';
type FilterTab = 'all' | 'enabled' | 'integrated' | 'experimental';
const FILTER_TABS: readonly (readonly [FilterTab, string])[] = [
  ['all', '全部'],
  ['enabled', '已接入'],
  ['integrated', '已实测'],
  ['experimental', '实验性'],
];

type AgentRowItem = {
  id: string;
  displayName: string;
  installed: boolean;
  version: string | null;
  integrationStatus: string;
};

type ModelCacheEntry = {
  loading: boolean;
  loaded: boolean;
  error: string;
  items: NativeModelChoice[];
  defaultModel: string | null;
};

export type ConversationTeamDrawerProps = {
  api: ApiClient;
  projectId: string;
  open?: boolean;
  embedded?: boolean;
  connected?: boolean;
  disabled?: boolean;
  onClose: () => void;
  onChanged?: (view: ConversationTeamPreferencesView) => void;
  onOpenGlobalTeamSettings?: () => void;
  onFailure?: (error: ApiError) => void;
  /** Optional injected TeamPresetsApi for tests; derived from `api.token` by default. */
  presetsApi?: TeamPresetsApi | null;
};

function cleanVersionTag(raw?: string | null): string | null {
  const trimmed = raw?.trim();
  if (!trimmed || VERSION_PLACEHOLDERS.has(trimmed)) return null;
  return /^v\d/i.test(trimmed) ? trimmed.slice(1) : trimmed;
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

function normalizeView(raw: ConversationTeamPreferencesView): ConversationTeamPreferencesView {
  return {
    scope: raw.scope === 'custom' ? 'custom' : 'global',
    effective: normalizePreferences(raw.effective),
    global: normalizePreferences(raw.global),
    override_preferences: raw.override_preferences ? normalizePreferences(raw.override_preferences) : null,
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

function integrationTag(status: string): { label: string; tone: 'integrated' | 'experimental' | 'pending' } | null {
  if (status === 'integrated') return { label: '已实测', tone: 'integrated' };
  if (status === 'experimental') return { label: '实验性', tone: 'experimental' };
  if (status === 'driver_pending' || status === 'not_integrated') return { label: '待适配', tone: 'pending' };
  return null;
}

function matchesTab(agent: AgentRowItem, tab: FilterTab, enabled: boolean): boolean {
  if (tab === 'enabled') return enabled;
  if (tab === 'integrated') return agent.integrationStatus === 'integrated';
  if (tab === 'experimental') return agent.integrationStatus === 'experimental';
  return true;
}

function draftsFromPrefs(prefs: TeamPreferences): Record<string, string> {
  return Object.fromEntries(
    Object.entries(prefs.members)
      .filter(([, entry]) => Boolean(entry.role_description))
      .map(([id, entry]) => [id, entry.role_description ?? '']),
  );
}

/**
 * Per-conversation team configuration drawer/modal.
 * Overrides team members, optional default models, and role descriptions only for the active conversation.
 */
export function ConversationTeamDrawer({
  api,
  projectId,
  open = true,
  embedded = false,
  connected = true,
  disabled = false,
  onClose,
  onChanged,
  onOpenGlobalTeamSettings,
  onFailure,
  presetsApi,
}: ConversationTeamDrawerProps) {
  const [view, setView] = useState<ConversationTeamPreferencesView>(() => ({
    scope: 'global',
    effective: { mode: 'selected', members: {} },
    global: { mode: 'selected', members: {} },
    override_preferences: null,
  }));
  const viewRef = useRef(view);
  viewRef.current = view;

  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState('');
  const [saveState, setSaveState] = useState<SaveState>('idle');
  const [saveError, setSaveError] = useState('');
  const [reloadNonce, setReloadNonce] = useState(0);

  const [runtimes, setRuntimes] = useState<RuntimeOption[]>([]);
  const [activeTab, setActiveTab] = useState<FilterTab>('all');
  const [query, setQuery] = useState('');
  const [modelCache, setModelCache] = useState<Record<string, ModelCacheEntry>>({});
  const modelCacheRef = useRef(modelCache);
  modelCacheRef.current = modelCache;

  const [customModelOpen, setCustomModelOpen] = useState<Record<string, boolean>>({});
  const [customModelDrafts, setCustomModelDrafts] = useState<Record<string, string>>({});
  const [roleDrafts, setRoleDrafts] = useState<Record<string, string>>({});

  const resolvedPresetsApi = useMemo(() => {
    if (presetsApi !== undefined) return presetsApi;
    if (typeof api.token === 'string') return new TeamPresetsApi(api.token, api.transport);
    return null;
  }, [presetsApi, api.token, api.transport]);

  const [presets, setPresets] = useState<TeamPreset[]>([]);
  const [defaultPresetId, setDefaultPresetId] = useState<string | null>(null);
  const [presetsLoading, setPresetsLoading] = useState(false);
  const [selectedPresetId, setSelectedPresetId] = useState('');
  const [applyingPreset, setApplyingPreset] = useState(false);
  const [presetNotices, setPresetNotices] = useState<string[]>([]);
  const [presetError, setPresetError] = useState('');
  const [savePresetOpen, setSavePresetOpen] = useState(false);
  const [savePresetName, setSavePresetName] = useState('');
  const [savePresetDesc, setSavePresetDesc] = useState('');
  const [savingAsPreset, setSavingAsPreset] = useState(false);

  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;
  const changedRef = useRef(onChanged);
  changedRef.current = onChanged;
  const saveSeqRef = useRef(0);
  const savedTimerRef = useRef(0);
  const roleDebounceTimersRef = useRef<Record<string, number>>({});

  useEffect(() => () => {
    window.clearTimeout(savedTimerRef.current);
    for (const timer of Object.values(roleDebounceTimersRef.current)) {
      window.clearTimeout(timer);
    }
  }, []);

  useEffect(() => {
    if (!open || !connected || !projectId) {
      setLoading(false);
      return;
    }
    let active = true;
    setLoading(true);
    setLoadError('');
    Promise.all([
      api.conversationTeamPreferences(projectId),
      api.agentRuntimes().catch(() => ({ items: [] as RuntimeOption[], diagnostics: [] })),
    ])
      .then(([rawView, catalog]) => {
        if (!active) return;
        const normalized = normalizeView(rawView);
        setView(normalized);
        viewRef.current = normalized;
        setRoleDrafts(draftsFromPrefs(normalized.effective));
        setRuntimes(catalog.items);
      })
      .catch(error => {
        if (!active) return;
        const next = asApiError(error);
        if (next.status === 401 || next.status === 0) failureRef.current?.(next);
        setLoadError(next.message);
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => { active = false; };
  }, [api, projectId, open, connected, reloadNonce]);

  useEffect(() => {
    if (!open || !connected || !projectId || !resolvedPresetsApi) return;
    const controller = new AbortController();
    setPresetsLoading(true);
    resolvedPresetsApi
      .list(controller.signal)
      .then(response => {
        if (controller.signal.aborted) return;
        setPresets(response.items);
        setDefaultPresetId(response.default_preset_id ?? null);
        setSelectedPresetId(current => {
          if (current && response.items.some(item => item.id === current)) return current;
          return response.default_preset_id ?? response.items[0]?.id ?? '';
        });
      })
      .catch(() => {
        // Keep the roster usable even if presets are unavailable.
      })
      .finally(() => {
        if (!controller.signal.aborted) setPresetsLoading(false);
      });
    return () => controller.abort();
  }, [open, connected, projectId, resolvedPresetsApi, reloadNonce]);

  const allAgents = useMemo<AgentRowItem[]>(() => {
    const integrationOrder: Record<string, number> = {
      integrated: 0,
      experimental: 1,
      driver_pending: 2,
      not_integrated: 3,
    };
    const items: AgentRowItem[] = runtimes.map(runtime => ({
      id: runtime.runtime,
      displayName: runtime.display_name,
      installed: runtime.detection.status === 'found',
      version: cleanVersionTag(runtime.detection.version),
      integrationStatus: runtime.integration_status,
    }));
    const seen = new Set(items.map(item => item.id));
    for (const memberId of Object.keys(view.effective.members)) {
      if (seen.has(memberId)) continue;
      items.push({
        id: memberId,
        displayName: memberId,
        installed: true,
        version: null,
        integrationStatus: 'integrated',
      });
    }
    return items.sort((left, right) => {
      if (left.installed !== right.installed) return Number(right.installed) - Number(left.installed);
      const leftOrder = integrationOrder[left.integrationStatus] ?? 9;
      const rightOrder = integrationOrder[right.integrationStatus] ?? 9;
      return leftOrder - rightOrder;
    });
  }, [runtimes, view.effective.members]);

  const installedAgents = useMemo(() => allAgents.filter(agent => agent.installed), [allAgents]);
  const uninstalledAgents = useMemo(() => allAgents.filter(agent => !agent.installed), [allAgents]);

  const prefs = view.effective;
  const enabledCount = useMemo(
    () => installedAgents.filter(agent => isAgentEnabled(prefs, agent.id)).length,
    [installedAgents, prefs],
  );
  const tabCounts = useMemo(() => ({
    all: installedAgents.length,
    enabled: enabledCount,
    integrated: installedAgents.filter(agent => agent.integrationStatus === 'integrated').length,
    experimental: installedAgents.filter(agent => agent.integrationStatus === 'experimental').length,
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

  const controlsDisabled = disabled || !connected || loading || Boolean(loadError);

  const commitWrite = useCallback(async (
    body: { scope: 'global' | 'custom'; preferences?: TeamPreferences | null },
    optimisticView: ConversationTeamPreferencesView,
    previousView: ConversationTeamPreferencesView,
  ) => {
    const seq = ++saveSeqRef.current;
    window.clearTimeout(savedTimerRef.current);
    setView(optimisticView);
    viewRef.current = optimisticView;
    setSaveState('saving');
    setSaveError('');
    try {
      const saved = normalizeView(await api.saveConversationTeamPreferences(projectId, body));
      if (seq !== saveSeqRef.current) return;
      setView(saved);
      viewRef.current = saved;
      setRoleDrafts(draftsFromPrefs(saved.effective));
      setSaveState('saved');
      changedRef.current?.(saved);
      savedTimerRef.current = window.setTimeout(() => {
        setSaveState(current => (current === 'saved' ? 'idle' : current));
      }, 2400);
    } catch (error) {
      if (seq !== saveSeqRef.current) return;
      const next = asApiError(error);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setView(previousView);
      viewRef.current = previousView;
      setRoleDrafts(draftsFromPrefs(previousView.effective));
      setSaveState('error');
      setSaveError(next.message);
      publishToast({
        id: 'conv-team-preferences-save-error',
        message: '团队保存失败，请重试',
        tone: 'error',
        durationMs: 5000,
      });
    }
  }, [api, projectId]);

  const commitCustomPreferences = useCallback((nextPrefs: TeamPreferences) => {
    const previousView = viewRef.current;
    const optimisticView: ConversationTeamPreferencesView = {
      ...previousView,
      scope: 'custom',
      effective: nextPrefs,
      override_preferences: nextPrefs,
    };
    void commitWrite({ scope: 'custom', preferences: nextPrefs }, optimisticView, previousView);
  }, [commitWrite]);

  function resetToGlobal() {
    if (controlsDisabled || viewRef.current.scope === 'global') return;
    for (const timer of Object.values(roleDebounceTimersRef.current)) {
      window.clearTimeout(timer);
    }
    roleDebounceTimersRef.current = {};
    const previousView = viewRef.current;
    const optimisticView: ConversationTeamPreferencesView = {
      ...previousView,
      scope: 'global',
      effective: previousView.global,
      override_preferences: null,
    };
    void commitWrite({ scope: 'global' }, optimisticView, previousView);
  }

  async function handleApplyPreset() {
    if (!resolvedPresetsApi || !selectedPresetId || controlsDisabled || applyingPreset) return;
    setApplyingPreset(true);
    setPresetError('');
    setPresetNotices([]);
    try {
      const result = await resolvedPresetsApi.applyToConversation(
        projectId,
        newId('apply-preset'),
        selectedPresetId,
        api.conversationId ?? null,
      );
      const refreshed = normalizeView(await api.conversationTeamPreferences(projectId));
      setView(refreshed);
      viewRef.current = refreshed;
      setRoleDrafts(draftsFromPrefs(refreshed.effective));
      changedRef.current?.(refreshed);
      if (result.notices?.length) {
        setPresetNotices(result.notices);
      }
      const presetName = presets.find(item => item.id === selectedPresetId)?.name;
      publishToast({
        id: 'conv-team-apply-preset-ok',
        message: presetName ? `已将预设「${presetName}」应用到当前对话` : '已将团队预设应用到当前对话',
        tone: 'success',
        durationMs: 2400,
      });
    } catch (error) {
      const next = asApiError(error);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setPresetError(next.message);
    } finally {
      setApplyingPreset(false);
    }
  }

  async function handleSaveAsPreset(event: FormEvent) {
    event.preventDefault();
    const trimmedName = savePresetName.trim();
    if (!resolvedPresetsApi || !trimmedName || controlsDisabled || savingAsPreset) return;
    setSavingAsPreset(true);
    setPresetError('');
    try {
      const created = await resolvedPresetsApi.saveConversationAsPreset(
        projectId,
        {
          name: trimmedName,
          description: savePresetDesc.trim() || null,
        },
        api.conversationId ?? null,
      );
      setPresets(current => [created, ...current.filter(item => item.id !== created.id)]);
      setSelectedPresetId(created.id);
      setSavePresetOpen(false);
      setSavePresetName('');
      setSavePresetDesc('');
      publishToast({
        id: 'conv-team-save-preset-ok',
        message: `已另存为团队预设「${created.name}」`,
        tone: 'success',
        durationMs: 2400,
      });
    } catch (error) {
      const next = asApiError(error);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setPresetError(next.message);
    } finally {
      setSavingAsPreset(false);
    }
  }

  const ensureModelsLoaded = useCallback((agentId: string, force = false) => {
    if (!connected || !projectId) return;
    const current = modelCacheRef.current[agentId];
    if (!force && (current?.loading || current?.loaded)) return;
    setModelCache(previous => ({
      ...previous,
      [agentId]: {
        loading: true,
        loaded: previous[agentId]?.loaded ?? false,
        error: '',
        items: previous[agentId]?.items ?? [],
        defaultModel: previous[agentId]?.defaultModel ?? null,
      },
    }));
    api.agentModels(projectId, agentId)
      .then(catalog => {
        setModelCache(previous => ({
          ...previous,
          [agentId]: {
            loading: false,
            loaded: true,
            error: '',
            items: catalog.items,
            defaultModel: catalog.default_model?.trim() || null,
          },
        }));
      })
      .catch(error => {
        const next = asApiError(error);
        if (next.status === 401 || next.status === 0) failureRef.current?.(next);
        setModelCache(previous => ({
          ...previous,
          [agentId]: {
            loading: false,
            loaded: false,
            error: next.message,
            items: previous[agentId]?.items ?? [],
            defaultModel: previous[agentId]?.defaultModel ?? null,
          },
        }));
      });
  }, [api, projectId, connected]);

  function toggleMember(agentId: string, nextEnabled: boolean) {
    if (controlsDisabled) return;
    const prev = viewRef.current.effective;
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

    commitCustomPreferences({ mode: nextMode, members: nextMembers });
  }

  function enableAll() {
    if (controlsDisabled || installedAgents.length === 0) return;
    const prev = viewRef.current.effective;
    const nextMembers: Record<string, TeamMemberPreference> = { ...prev.members };
    for (const agent of installedAgents) {
      const existing = nextMembers[agent.id];
      nextMembers[agent.id] = {
        enabled: true,
        default_model: existing?.default_model ?? null,
        role_description: existing?.role_description ?? null,
      };
    }
    commitCustomPreferences({ mode: 'all_installed', members: nextMembers });
  }

  function disableAll() {
    if (controlsDisabled || enabledCount === 0) return;
    const prev = viewRef.current.effective;
    const nextMembers: Record<string, TeamMemberPreference> = { ...prev.members };
    for (const agent of installedAgents) {
      const existing = nextMembers[agent.id];
      nextMembers[agent.id] = {
        enabled: false,
        default_model: existing?.default_model ?? null,
        role_description: existing?.role_description ?? null,
      };
    }
    commitCustomPreferences({ mode: 'selected', members: nextMembers });
  }

  function updateDefaultModel(agentId: string, model: string | null) {
    if (controlsDisabled) return;
    const prev = viewRef.current.effective;
    const normalizedModel = model?.trim() || null;
    const existing = prev.members[agentId];
    const currentModel = existing?.default_model ?? null;
    if (normalizedModel === currentModel) return;

    commitCustomPreferences({
      mode: prev.mode,
      members: {
        ...prev.members,
        [agentId]: {
          enabled: existing ? existing.enabled : isAgentEnabled(prev, agentId),
          default_model: normalizedModel,
          role_description: existing?.role_description ?? null,
        },
      },
    });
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
    const prev = viewRef.current.effective;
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
    commitCustomPreferences({
      mode: prev.mode,
      members: {
        ...prev.members,
        [agentId]: {
          enabled: existing ? existing.enabled : isAgentEnabled(prev, agentId),
          default_model: existing?.default_model ?? null,
          role_description: normalized,
        },
      },
    });
  }, [commitCustomPreferences, controlsDisabled]);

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

  if (!open) return null;

  const statusBadgeText = saveState === 'saving'
    ? '正在保存…'
    : saveState === 'saved'
      ? '已保存'
      : saveState === 'error'
        ? '保存失败'
        : '自动保存';
  const allEnabled = installedAgents.length > 0 && enabledCount === installedAgents.length;
  const summaryText = loading
    ? '正在读取…'
    : `已安装 ${installedAgents.length} · 已接入 ${enabledCount}`;

  function renderStatus(agent: AgentRowItem) {
    const integration = integrationTag(agent.integrationStatus);
    if (!integration) return null;
    const content = (
      <>
        <i className="team-roster-status-dot" aria-hidden />
        {integration.label}
      </>
    );
    if (integration.tone !== 'experimental') {
      return <span className="team-roster-status" data-tone={integration.tone}>{content}</span>;
    }
    return (
      <Hint label={EXPERIMENTAL_TOOLTIP}>
        <span tabIndex={0} className="team-roster-status" data-tone={integration.tone} title={EXPERIMENTAL_TOOLTIP}>
          {content}
        </span>
      </Hint>
    );
  }

  function renderDetail(agent: AgentRowItem) {
    const member = prefs.members[agent.id];
    const savedModel = member?.default_model ?? null;
    const savedRole = member?.role_description ?? null;
    const modelState = modelCache[agent.id];
    const modelItems = modelState?.items ?? [];
    const nativeDefaultModel = modelState?.defaultModel || null;
    const autoOptionLabel = nativeDefaultModel ? `${nativeDefaultModel}（默认）` : AUTO_MODEL_LABEL;
    const hasCustomSavedModel = Boolean(savedModel && !modelItems.some(item => item.id === savedModel));
    const isCustomOpen = Boolean(customModelOpen[agent.id]);
    const roleDraft = agent.id in roleDrafts ? roleDrafts[agent.id] : (savedRole ?? '');

    return (
      <div className="team-roster-detail">
        <div className="team-roster-field">
          <label className="team-roster-field-label" htmlFor={`conv-team-model-${agent.id}`}>默认模型</label>
          {!isCustomOpen ? (
            <select
              id={`conv-team-model-${agent.id}`}
              className="select team-roster-select"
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
              <option value={CUSTOM_MODEL_SENTINEL}>自定义模型 ID…</option>
            </select>
          ) : (
            <div className="team-roster-custom">
              <input
                type="text"
                className="input team-roster-input team-roster-mono"
                aria-label={`${agent.displayName} 自定义默认模型 ID`}
                placeholder="模型 ID，留空为自动"
                value={customModelDrafts[agent.id] ?? ''}
                disabled={controlsDisabled}
                onChange={event => setCustomModelDrafts(current => ({ ...current, [agent.id]: event.target.value }))}
                onKeyDown={event => handleCustomModelKey(event, agent.id)}
              />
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
                <button
                  type="button"
                  className="text-button"
                  onClick={() => ensureModelsLoaded(agent.id, true)}
                >
                  模型读取失败，重试
                </button>
              )}
            </div>
          )}
        </div>

        <div className="team-roster-field">
          <label className="team-roster-field-label" htmlFor={`conv-team-role-${agent.id}`}>分工说明</label>
          <div className="team-roster-role">
            <input
              id={`conv-team-role-${agent.id}`}
              type="text"
              className="input team-roster-input"
              maxLength={MAX_ROLE_CHARS}
              aria-label={`${agent.displayName} 分工说明`}
              placeholder="例如：负责代码审查"
              value={roleDraft}
              disabled={controlsDisabled}
              onChange={event => handleRoleInputChange(agent.id, event.target.value)}
              onBlur={event => updateRoleDescription(agent.id, event.target.value)}
              onKeyDown={event => handleRoleKeyDown(event, agent.id, event.currentTarget.value)}
            />
            {roleDraft && (
              <IconButton
                size="xs"
                label={`清空 ${agent.displayName} 分工说明`}
                icon={<X size={14} strokeWidth={1.75} />}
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
            <label className="team-roster-switch">
              {!agent.installed && !enabled && <span className="team-roster-switch-note">未安装</span>}
              <input
                type="checkbox"
                className="switch"
                role="switch"
                aria-label={`本对话接入 · ${agent.displayName}`}
                aria-checked={enabled}
                checked={enabled}
                disabled={switchDisabled}
                onChange={event => toggleMember(agent.id, event.target.checked)}
              />
            </label>
          </div>
          {enabled && renderDetail(agent)}
        </article>
      </li>
    );
  }

  return (
    <ContextSurface
      embedded={embedded}
      wide
      className="team-roster-surface"
      title="本对话团队"
      actions={
        <span className="preference-save-state team-roster-save" data-state={saveState} role="status">
          {saveState === 'saved' && <Check size={14} strokeWidth={1.75} aria-hidden />}
          {statusBadgeText}
        </span>
      }
      onClose={onClose}
    >
      <div className={embedded ? 'team-roster-drawer' : 'modal-body team-roster-drawer'}>
        {resolvedPresetsApi && (
          <section className="conv-preset-bar" aria-label="应用团队预设">
            <div className="conv-preset-bar-head">
              <span className="conv-preset-bar-title">应用团队预设</span>
              <span className="conv-preset-bar-hint">
                应用后仅复制到当前对话，后续改动不影响预设
              </span>
            </div>
            <div className="conv-preset-bar-controls">
              <select
                className="select conv-preset-select"
                aria-label="选择团队预设"
                value={selectedPresetId}
                disabled={controlsDisabled || presetsLoading || presets.length === 0 || applyingPreset}
                onChange={event => setSelectedPresetId(event.target.value)}
              >
                {presets.length === 0 ? (
                  <option value="">{presetsLoading ? '正在读取预设…' : '暂无已保存预设'}</option>
                ) : (
                  <>
                    <option value="">选择预设…</option>
                    {presets.map(preset => (
                      <option key={preset.id} value={preset.id}>
                        {preset.name}
                        {preset.id === defaultPresetId ? '（默认）' : ''}
                      </option>
                    ))}
                  </>
                )}
              </select>
              <Button
                size="sm"
                variant="secondary"
                busy={applyingPreset}
                disabled={controlsDisabled || !selectedPresetId || applyingPreset}
                onClick={() => void handleApplyPreset()}
              >
                应用
              </Button>
              <Button
                size="sm"
                variant="quiet"
                icon={<BookmarkPlus size={14} strokeWidth={1.75} aria-hidden />}
                disabled={controlsDisabled || savingAsPreset}
                onClick={() => {
                  setPresetError('');
                  setSavePresetOpen(current => !current);
                }}
              >
                另存当前配置为预设
              </Button>
            </div>
            {presetNotices.length > 0 && (
              <Notice tone="info" compact>
                {presetNotices.join('；')}
              </Notice>
            )}
            {presetError && (
              <Notice tone="error" compact role="alert">
                {presetError}
              </Notice>
            )}
            {savePresetOpen && (
              <form
                className="conv-preset-save-form"
                onSubmit={event => void handleSaveAsPreset(event)}
              >
                <div className="conv-preset-save-fields">
                  <input
                    type="text"
                    className="input"
                    aria-label="新预设名称"
                    placeholder="预设名称，例如：日常研发小队"
                    maxLength={80}
                    required
                    value={savePresetName}
                    disabled={savingAsPreset}
                    onChange={event => setSavePresetName(event.target.value)}
                  />
                  <input
                    type="text"
                    className="input"
                    aria-label="新预设说明"
                    placeholder="说明（可选）"
                    maxLength={240}
                    value={savePresetDesc}
                    disabled={savingAsPreset}
                    onChange={event => setSavePresetDesc(event.target.value)}
                  />
                </div>
                <div className="conv-preset-save-actions">
                  <Button
                    size="sm"
                    variant="quiet"
                    disabled={savingAsPreset}
                    onClick={() => {
                      setSavePresetOpen(false);
                      setSavePresetName('');
                      setSavePresetDesc('');
                      setPresetError('');
                    }}
                  >
                    取消
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    type="submit"
                    busy={savingAsPreset}
                    disabled={savingAsPreset || !savePresetName.trim()}
                  >
                    保存预设
                  </Button>
                </div>
              </form>
            )}
          </section>
        )}

        <div className="team-roster-scope">
          <div className="team-roster-scope-info">
            <span className="team-roster-scope-pill" data-scope={view.scope}>
              {view.scope === 'custom' ? '本对话单独配置' : '沿用全局默认'}
            </span>
          </div>
          <div className="team-roster-scope-actions">
            {view.scope === 'custom' && (
              <Button
                size="sm"
                variant="quiet"
                icon={<RotateCcw size={14} strokeWidth={1.75} aria-hidden />}
                disabled={controlsDisabled}
                onClick={resetToGlobal}
              >
                恢复沿用全局
              </Button>
            )}
            {onOpenGlobalTeamSettings && (
              <Button size="sm" variant="quiet" onClick={onOpenGlobalTeamSettings}>
                编辑全局默认
              </Button>
            )}
          </div>
        </div>

        {loadError && (
          <Notice tone="error" role="alert" title="团队读取失败，请重试。">
            <TechnicalDetails label="详情" values={{ 错误: loadError }}/>
            <Button
              size="sm"
              variant="secondary"
              icon={<RefreshCw size={14} strokeWidth={1.75} />}
              disabled={!connected || loading}
              onClick={() => setReloadNonce(value => value + 1)}
            >
              重新读取
            </Button>
          </Notice>
        )}

        {saveState === 'error' && saveError && (
          <Notice tone="error" compact role="alert">
            保存失败，请重试。
            <TechnicalDetails label="详情" values={{ 错误: saveError }}/>
          </Notice>
        )}

        <div className="team-roster-toolbar">
          <label className="search-box team-roster-search">
            <Search size={16} strokeWidth={1.75} aria-hidden />
            <input
              type="search"
              aria-label="筛选 Agent"
              placeholder="搜索名称或标识…"
              value={query}
              onChange={event => setQuery(event.target.value)}
            />
            {query && (
              <IconButton size="xs" label="清空筛选" icon={<X size={14} strokeWidth={1.75} />} onClick={() => setQuery('')} />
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
          <div className="team-roster" aria-busy={loading || undefined}>
            <div className="team-roster-head">
              <span className="team-roster-summary tabular-nums" role="status">{summaryText}</span>
              {!loading && installedAgents.length > 0 && (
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

            {loading ? (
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
              <EmptyState compact icon={<Users size={24} strokeWidth={1.75} />} title="未检测到已安装的 Agent"/>
            ) : visibleInstalled.length === 0 ? (
              <EmptyState
                compact
                icon={<Search size={24} strokeWidth={1.75} />}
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
              />
            ) : (
              <ul className="team-roster-list" aria-label="本对话团队 Agent">
                {visibleInstalled.map(renderAgentRow)}
              </ul>
            )}
          </div>
        )}

        {!loadError && !loading && visibleUninstalled.length > 0 && (
          <details className="team-roster-more">
            <summary>
              <ChevronRight size={14} strokeWidth={1.75} className="team-roster-more-chevron" aria-hidden />
              <span>未在本机检测到</span>
              <span className="team-roster-more-count tabular-nums">{visibleUninstalled.length}</span>
            </summary>
            <ul className="team-roster-list" aria-label="未安装的目录 Agent">
              {visibleUninstalled.map(renderAgentRow)}
            </ul>
          </details>
        )}
      </div>
    </ContextSurface>
  );
}

export default ConversationTeamDrawer;
