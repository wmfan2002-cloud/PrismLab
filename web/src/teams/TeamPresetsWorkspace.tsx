import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import {
  ArrowRight,
  ArrowUpRight,
  Copy,
  Crown,
  Layers,
  PencilLine,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Sparkles,
  SquarePen,
  Star,
  Trash2,
  Users,
  X,
  Zap,
} from 'lucide-react';
import { ApiClient, asApiError, type ApiError } from '../api';
import AgentAvatar from '../chat/AgentAvatar';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import type { Project, RuntimeOption } from '../chat/types';
import { AgentConfigApi } from '../settings/api';
import {
  Button,
  EmptyState,
  ErrorState,
  IconButton,
  Modal,
  ModalFooter,
  Notice,
  Skeleton,
  StatusChip,
  Tag,
  publishToast,
} from '../ui';
import { TeamPresetsApi } from './api';
import TeamPresetStudio, {
  MAX_PARALLEL_LIMIT,
  MAX_ROLE_CHARS,
  isMemberActiveInDraft,
  isUnsupportedIntegration,
  mainstreamRank,
  type TeamAssemblyMode,
  type TeamControlMode,
  type TeamStudioAgentRow,
  type TeamStudioDraft,
  type TeamStudioMemberDraft,
  type TeamStudioModelCacheEntry,
} from './TeamPresetStudio';
import type { TeamPreset, TeamPresetInput, TeamPresetMember } from './types';

export interface TeamPresetsWorkspaceProps {
  token: string;
  connected: boolean;
  projects: readonly Project[];
  activeProjectId?: string | null;
  onStartWithPreset?: (preset: TeamPreset) => void | Promise<void>;
  onOpenGlobalSettings?: () => void;
  onOpenAgentConfig?: (agentId: string) => void;
  onOpenChannels?: () => void;
  onFailure?: (err: ApiError) => void;
  /** Optional injected clients for deterministic testing. */
  teamPresetsApi?: TeamPresetsApi;
  runtimeClient?: Pick<ApiClient, 'agentRuntimes'>;
  agentConfigApi?: Pick<AgentConfigApi, 'agentModels'>;
}

type ExtendedTeamPresetFields = {
  coordinator_runtime?: string | null;
  coordinator_model?: string | null;
  control_mode?: TeamControlMode;
  parallel_limit?: number;
  mode?: TeamAssemblyMode;
  created_at_ms?: number | null;
  updated_at_ms?: number | null;
};

const VERSION_PLACEHOLDERS = new Set(['版本未读取', '版本读取失败', '未能识别版本号']);

function readPresetExt(preset: TeamPreset): ExtendedTeamPresetFields {
  return preset as TeamPreset & ExtendedTeamPresetFields;
}

function cleanVersionTag(raw?: string | null): string | null {
  const trimmed = raw?.trim();
  if (!trimmed || VERSION_PLACEHOLDERS.has(trimmed)) return null;
  return /^v\d/i.test(trimmed) ? trimmed.slice(1) : trimmed;
}

function clampParallelLimit(value: unknown): number {
  const numeric = typeof value === 'number' && Number.isFinite(value) ? Math.round(value) : 3;
  return Math.min(MAX_PARALLEL_LIMIT, Math.max(1, numeric));
}

function formatPresetUpdated(preset: TeamPreset): string | null {
  const ext = readPresetExt(preset);
  const ms =
    typeof ext.updated_at_ms === 'number' && Number.isFinite(ext.updated_at_ms)
      ? ext.updated_at_ms
      : Date.parse(preset.updated_at || preset.created_at || '');
  if (!Number.isFinite(ms)) return null;
  const dt = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(dt.getMonth() + 1)}-${pad(dt.getDate())} ${pad(dt.getHours())}:${pad(dt.getMinutes())}`;
}

function makeEmptyDraft(installedAgents: readonly TeamStudioAgentRow[]): TeamStudioDraft {
  const supportedInstalled = installedAgents.filter(
    agent => !isUnsupportedIntegration(agent.integrationStatus),
  );
  const members: Record<string, TeamStudioMemberDraft> = {};
  for (const agent of supportedInstalled) {
    members[agent.id] = { enabled: true, defaultModel: '', roleDescription: '' };
  }
  return {
    name: '',
    description: '',
    coordinatorRuntime: supportedInstalled[0]?.id ?? '',
    coordinatorModel: '',
    controlMode: 'automatic',
    parallelLimit: 3,
    mode: 'selected',
    members,
  };
}

function draftFromPreset(preset: TeamPreset): TeamStudioDraft {
  const ext = readPresetExt(preset);
  const members: Record<string, TeamStudioMemberDraft> = {};
  for (const [id, entry] of Object.entries(preset.members ?? {})) {
    members[id] = {
      enabled: entry.enabled !== false,
      defaultModel: entry.default_model?.trim() ?? '',
      roleDescription: entry.role_description?.trim() ?? '',
    };
  }
  return {
    name: preset.name,
    description: preset.description ?? '',
    coordinatorRuntime: ext.coordinator_runtime?.trim() ?? '',
    coordinatorModel: ext.coordinator_model?.trim() ?? '',
    controlMode: ext.control_mode === 'fine' ? 'fine' : 'automatic',
    parallelLimit: clampParallelLimit(ext.parallel_limit),
    mode: ext.mode === 'all_installed' ? 'all_installed' : 'selected',
    members,
  };
}

function membersRecordFromDraft(
  draft: TeamStudioDraft,
  installedIds: ReadonlySet<string>,
  unsupportedIds: ReadonlySet<string>,
): Record<string, TeamPresetMember> {
  const result: Record<string, TeamPresetMember> = {};
  for (const [id, entry] of Object.entries(draft.members)) {
    if (unsupportedIds.has(id)) continue;
    const model = entry.defaultModel.trim() || null;
    const role = entry.roleDescription.trim().slice(0, MAX_ROLE_CHARS) || null;
    const keep =
      draft.mode === 'all_installed'
        ? !entry.enabled || Boolean(model) || Boolean(role) || installedIds.has(id)
        : entry.enabled || Boolean(model) || Boolean(role);
    if (!keep) continue;
    result[id] = {
      enabled: entry.enabled,
      default_model: model,
      role_description: role,
    };
  }
  return result;
}

export function TeamPresetsWorkspace({
  token,
  connected,
  projects,
  activeProjectId = null,
  onStartWithPreset,
  onOpenGlobalSettings,
  onOpenAgentConfig,
  onOpenChannels,
  onFailure,
  teamPresetsApi: injectedPresetsApi,
  runtimeClient: injectedRuntimeClient,
  agentConfigApi: injectedAgentConfigApi,
}: TeamPresetsWorkspaceProps) {
  const presetsApi = useMemo(
    () => injectedPresetsApi ?? new TeamPresetsApi(token),
    [injectedPresetsApi, token],
  );
  const runtimeClient = useMemo(
    () => injectedRuntimeClient ?? new ApiClient(token),
    [injectedRuntimeClient, token],
  );
  const configApi = useMemo(
    () => injectedAgentConfigApi ?? new AgentConfigApi(token),
    [injectedAgentConfigApi, token],
  );

  const workspaceRef = useRef<HTMLElement>(null);
  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const [presets, setPresets] = useState<TeamPreset[]>([]);
  const [defaultPresetId, setDefaultPresetId] = useState<string | null>(null);
  const [runtimes, setRuntimes] = useState<RuntimeOption[]>([]);

  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [loadError, setLoadError] = useState('');
  const [query, setQuery] = useState('');

  const [busyPresetId, setBusyPresetId] = useState<string | null>(null);
  const [startingPresetId, setStartingPresetId] = useState<string | null>(null);

  const [editorOpen, setEditorOpen] = useState(false);
  const [editingPreset, setEditingPreset] = useState<TeamPreset | null>(null);
  const [draft, setDraft] = useState<TeamStudioDraft>(() => makeEmptyDraft([]));
  const [saving, setSaving] = useState(false);
  const [editorError, setEditorError] = useState('');

  const [modelCache, setModelCache] = useState<Record<string, TeamStudioModelCacheEntry>>({});
  const modelCacheRef = useRef(modelCache);
  modelCacheRef.current = modelCache;

  const [deleteTarget, setDeleteTarget] = useState<TeamPreset | null>(null);
  const [deleting, setDeleting] = useState(false);

  // Reset cached per-agent models when the underlying API client changes.
  useEffect(() => {
    setModelCache({});
    modelCacheRef.current = {};
  }, [configApi]);

  const activeProject = useMemo(
    () => projects.find(project => project.project_id === activeProjectId && !project.is_scratch) ?? null,
    [projects, activeProjectId],
  );

  const loadData = useCallback(
    async (quiet = false, signal?: AbortSignal) => {
      if (!connected) {
        setLoading(false);
        return;
      }
      if (quiet) setRefreshing(true);
      else setLoading(true);
      setLoadError('');
      try {
        const [presetsRes, runtimesRes] = await Promise.all([
          presetsApi.list(signal),
          runtimeClient.agentRuntimes().catch(() => ({ items: [] as RuntimeOption[], diagnostics: [] })),
        ]);
        if (signal?.aborted) return;
        setPresets(presetsRes.items);
        setDefaultPresetId(presetsRes.default_preset_id ?? null);
        setRuntimes(runtimesRes.items);
      } catch (error) {
        if (signal?.aborted) return;
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) {
          failureRef.current?.(apiError);
        }
        setLoadError(apiError.message);
      } finally {
        if (!signal?.aborted) {
          setLoading(false);
          setRefreshing(false);
        }
      }
    },
    [presetsApi, runtimeClient, connected],
  );

  useEffect(() => {
    const controller = new AbortController();
    void loadData(false, controller.signal);
    return () => controller.abort();
  }, [loadData]);

  const ensureModelsLoaded = useCallback(
    (runtime: string, force = false) => {
      const normalized = runtime.trim();
      if (!connected || !normalized) return;
      const existing = modelCacheRef.current[normalized];
      if (!force && (existing?.loading || existing?.loaded)) return;

      const nextLoadingEntry: TeamStudioModelCacheEntry = {
        loading: true,
        loaded: existing?.loaded ?? false,
        error: '',
        view: existing?.view ?? null,
      };
      modelCacheRef.current = {
        ...modelCacheRef.current,
        [normalized]: nextLoadingEntry,
      };
      setModelCache(previous => ({
        ...previous,
        [normalized]: nextLoadingEntry,
      }));

      configApi
        .agentModels(normalized)
        .then(view => {
          if (!mountedRef.current) return;
          const settled: TeamStudioModelCacheEntry = {
            loading: false,
            loaded: true,
            error: '',
            view,
          };
          modelCacheRef.current = { ...modelCacheRef.current, [normalized]: settled };
          setModelCache(previous => ({ ...previous, [normalized]: settled }));
        })
        .catch(error => {
          if (!mountedRef.current) return;
          const apiError = asApiError(error);
          if (apiError.status === 401) failureRef.current?.(apiError);
          const failed: TeamStudioModelCacheEntry = {
            loading: false,
            loaded: false,
            error: apiError.message,
            view: modelCacheRef.current[normalized]?.view ?? null,
          };
          modelCacheRef.current = { ...modelCacheRef.current, [normalized]: failed };
          setModelCache(previous => ({ ...previous, [normalized]: failed }));
        });
    },
    [configApi, connected],
  );

  const runtimeLabelById = useMemo(() => {
    const map = new Map<string, string>();
    for (const runtime of runtimes) map.set(runtime.runtime, runtime.display_name);
    return map;
  }, [runtimes]);

  const catalogAgents = useMemo<TeamStudioAgentRow[]>(() => {
    const integrationOrder: Record<string, number> = {
      integrated: 0,
      experimental: 1,
      driver_pending: 2,
      not_integrated: 3,
    };
    const rows: TeamStudioAgentRow[] = runtimes.map(runtime => ({
      id: runtime.runtime,
      displayName: runtime.display_name,
      installed: runtime.detection.status === 'found',
      version: cleanVersionTag(runtime.detection.version),
      integrationStatus: runtime.integration_status,
    }));
    const seen = new Set(rows.map(row => row.id));
    for (const memberId of Object.keys(draft.members)) {
      if (seen.has(memberId)) continue;
      seen.add(memberId);
      rows.push({
        id: memberId,
        displayName: runtimeLabelById.get(memberId) ?? memberId,
        installed: true,
        version: null,
        integrationStatus: 'integrated',
      });
    }
    if (draft.coordinatorRuntime && !seen.has(draft.coordinatorRuntime)) {
      seen.add(draft.coordinatorRuntime);
      rows.push({
        id: draft.coordinatorRuntime,
        displayName: runtimeLabelById.get(draft.coordinatorRuntime) ?? draft.coordinatorRuntime,
        installed: false,
        version: null,
        integrationStatus: 'integrated',
      });
    }
    return rows.sort((a, b) => {
      if (a.installed !== b.installed) return Number(b.installed) - Number(a.installed);
      const aUnsupported = isUnsupportedIntegration(a.integrationStatus);
      const bUnsupported = isUnsupportedIntegration(b.integrationStatus);
      if (aUnsupported !== bUnsupported) return Number(aUnsupported) - Number(bUnsupported);
      const rankDiff = mainstreamRank(a.id) - mainstreamRank(b.id);
      if (rankDiff !== 0) return rankDiff;
      const oa = integrationOrder[a.integrationStatus] ?? 9;
      const ob = integrationOrder[b.integrationStatus] ?? 9;
      if (oa !== ob) return oa - ob;
      return a.displayName.localeCompare(b.displayName);
    });
  }, [runtimes, draft.members, draft.coordinatorRuntime, runtimeLabelById]);

  const installedAgents = useMemo(
    () => catalogAgents.filter(agent => agent.installed),
    [catalogAgents],
  );
  const installedIds = useMemo(
    () => new Set(installedAgents.map(agent => agent.id)),
    [installedAgents],
  );
  const unsupportedIds = useMemo(
    () =>
      new Set(
        catalogAgents
          .filter(agent => isUnsupportedIntegration(agent.integrationStatus))
          .map(agent => agent.id),
      ),
    [catalogAgents],
  );

  // Lazily pre-load configured models for the active coordinator and enabled members in Studio.
  useEffect(() => {
    if (!editorOpen || !connected) return;
    if (draft.coordinatorRuntime && !unsupportedIds.has(draft.coordinatorRuntime)) {
      ensureModelsLoaded(draft.coordinatorRuntime);
    }
    for (const agent of catalogAgents) {
      if (isMemberActiveInDraft(draft, agent.id, agent.installed, agent.integrationStatus)) {
        ensureModelsLoaded(agent.id);
      }
    }
  }, [catalogAgents, connected, draft, editorOpen, ensureModelsLoaded, unsupportedIds]);

  const visiblePresets = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    const filtered = !needle
      ? presets
      : presets.filter(preset => {
          const ext = readPresetExt(preset);
          const coordinatorName = ext.coordinator_runtime
            ? `${ext.coordinator_runtime} ${runtimeLabelById.get(ext.coordinator_runtime) ?? ''}`
            : '';
          const memberNames = Object.keys(preset.members ?? {})
            .map(id => `${id} ${runtimeLabelById.get(id) ?? ''}`)
            .join(' ');
          return `${preset.name} ${preset.description ?? ''} ${coordinatorName} ${memberNames}`
            .toLocaleLowerCase()
            .includes(needle);
        });
    return [...filtered].sort((a, b) => {
      const aDefault = a.id === defaultPresetId ? 0 : 1;
      const bDefault = b.id === defaultPresetId ? 0 : 1;
      if (aDefault !== bDefault) return aDefault - bDefault;
      return b.updated_at.localeCompare(a.updated_at);
    });
  }, [presets, query, defaultPresetId, runtimeLabelById]);

  const openCreateStudio = useCallback(() => {
    setEditingPreset(null);
    setEditorError('');
    setDraft(makeEmptyDraft(installedAgents));
    setEditorOpen(true);
    workspaceRef.current?.scrollTo?.(0, 0);
  }, [installedAgents]);

  const openEditStudio = useCallback((preset: TeamPreset) => {
    setEditingPreset(preset);
    setEditorError('');
    setDraft(draftFromPreset(preset));
    setEditorOpen(true);
    workspaceRef.current?.scrollTo?.(0, 0);
  }, []);

  const closeEditor = useCallback(() => {
    if (saving) return;
    setEditorOpen(false);
    setEditingPreset(null);
    setEditorError('');
    workspaceRef.current?.scrollTo?.(0, 0);
  }, [saving]);

  const handleToggleDefault = useCallback(
    async (preset: TeamPreset) => {
      if (!connected || busyPresetId === preset.id) return;
      const nextDefaultId = defaultPresetId === preset.id ? null : preset.id;
      setBusyPresetId(preset.id);
      try {
        const receipt = await presetsApi.setDefault(nextDefaultId);
        setDefaultPresetId(receipt.default_preset_id ?? null);
        publishToast({
          message: nextDefaultId ? `已将「${preset.name}」设为默认团队` : '已取消默认团队预设',
          tone: 'success',
          durationMs: 2200,
        });
      } catch (error) {
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
        publishToast({ message: apiError.message, tone: 'error', durationMs: 3600 });
      } finally {
        setBusyPresetId(current => (current === preset.id ? null : current));
      }
    },
    [presetsApi, busyPresetId, connected, defaultPresetId],
  );

  const handleDuplicate = useCallback(
    async (preset: TeamPreset) => {
      if (!connected || busyPresetId === preset.id) return;
      setBusyPresetId(preset.id);
      const ext = readPresetExt(preset);
      const payload: TeamPresetInput & ExtendedTeamPresetFields = {
        name: `${preset.name}（副本）`,
        description: preset.description ?? null,
        members: preset.members,
        coordinator_runtime: ext.coordinator_runtime ?? null,
        coordinator_model: ext.coordinator_model ?? null,
        control_mode: ext.control_mode === 'fine' ? 'fine' : 'automatic',
        parallel_limit: clampParallelLimit(ext.parallel_limit),
        mode: ext.mode === 'all_installed' ? 'all_installed' : 'selected',
      };
      try {
        const created = await presetsApi.create(payload);
        setPresets(current => [created, ...current]);
        publishToast({ message: `已复制为「${created.name}」`, tone: 'success', durationMs: 2200 });
      } catch (error) {
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
        publishToast({ message: apiError.message, tone: 'error', durationMs: 3600 });
      } finally {
        setBusyPresetId(current => (current === preset.id ? null : current));
      }
    },
    [presetsApi, busyPresetId, connected],
  );

  const handleStartWithPreset = useCallback(
    async (preset: TeamPreset) => {
      if (!onStartWithPreset || startingPresetId === preset.id) return;
      setStartingPresetId(preset.id);
      try {
        await Promise.resolve(onStartWithPreset(preset));
      } catch (error) {
        const apiError = asApiError(error);
        publishToast({ message: apiError.message, tone: 'error', durationMs: 3600 });
      } finally {
        setStartingPresetId(current => (current === preset.id ? null : current));
      }
    },
    [onStartWithPreset, startingPresetId],
  );

  const toggleDraftMember = useCallback(
    (agentId: string, nextEnabled: boolean) => {
      if (unsupportedIds.has(agentId)) return;
      setDraft(current => {
        const nextMembers = { ...current.members };
        let nextMode = current.mode;
        if (current.mode === 'all_installed' && !nextEnabled) {
          nextMode = 'selected';
          for (const agent of installedAgents) {
            if (isUnsupportedIntegration(agent.integrationStatus)) continue;
            const existing = nextMembers[agent.id];
            nextMembers[agent.id] = {
              enabled: agent.id === agentId ? false : (existing ? existing.enabled : true),
              defaultModel: existing?.defaultModel ?? '',
              roleDescription: existing?.roleDescription ?? '',
            };
          }
        } else {
          const existing = nextMembers[agentId];
          nextMembers[agentId] = {
            enabled: nextEnabled,
            defaultModel: existing?.defaultModel ?? '',
            roleDescription: existing?.roleDescription ?? '',
          };
        }
        return { ...current, mode: nextMode, members: nextMembers };
      });
      if (nextEnabled) {
        ensureModelsLoaded(agentId);
      }
    },
    [ensureModelsLoaded, installedAgents, unsupportedIds],
  );

  const updateDraftMemberField = useCallback(
    (
      agentId: string,
      field: 'defaultModel' | 'roleDescription',
      value: string,
      installed: boolean,
    ) => {
      setDraft(current => {
        const existing = current.members[agentId];
        return {
          ...current,
          members: {
            ...current.members,
            [agentId]: {
              enabled: existing
                ? existing.enabled
                : isMemberActiveInDraft(current, agentId, installed),
              defaultModel: field === 'defaultModel' ? value : (existing?.defaultModel ?? ''),
              roleDescription:
                field === 'roleDescription' ? value : (existing?.roleDescription ?? ''),
            },
          },
        };
      });
    },
    [],
  );

  const handleSelectAllInstalled = useCallback(() => {
    setDraft(current => {
      const nextMembers = { ...current.members };
      for (const agent of installedAgents) {
        if (isUnsupportedIntegration(agent.integrationStatus)) continue;
        const existing = nextMembers[agent.id];
        nextMembers[agent.id] = {
          enabled: true,
          defaultModel: existing?.defaultModel ?? '',
          roleDescription: existing?.roleDescription ?? '',
        };
      }
      return { ...current, mode: 'selected', members: nextMembers };
    });
  }, [installedAgents]);

  const handleClearAllMembers = useCallback(() => {
    setDraft(current => {
      const nextMembers: Record<string, TeamStudioMemberDraft> = {};
      for (const [id, entry] of Object.entries(current.members)) {
        nextMembers[id] = { ...entry, enabled: false };
      }
      return { ...current, mode: 'selected', members: nextMembers };
    });
  }, []);

  const handleSaveEditor = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (!connected || saving || !draft.name.trim()) return;
      setSaving(true);
      setEditorError('');
      const payload: TeamPresetInput & ExtendedTeamPresetFields = {
        name: draft.name.trim(),
        description: draft.description.trim() || null,
        coordinator_runtime: draft.coordinatorRuntime || null,
        coordinator_model: draft.coordinatorModel.trim() || null,
        control_mode: draft.controlMode,
        parallel_limit: clampParallelLimit(draft.parallelLimit),
        mode: draft.mode,
        members: membersRecordFromDraft(draft, installedIds, unsupportedIds),
      };
      try {
        if (editingPreset) {
          const updated = await presetsApi.update(editingPreset.id, payload);
          setPresets(current => current.map(item => (item.id === updated.id ? updated : item)));
          publishToast({ message: `已更新预设「${updated.name}」`, tone: 'success', durationMs: 2200 });
        } else {
          const created = await presetsApi.create(payload);
          setPresets(current => [created, ...current]);
          publishToast({ message: `已创建团队预设「${created.name}」`, tone: 'success', durationMs: 2200 });
        }
        setEditorOpen(false);
        setEditingPreset(null);
        workspaceRef.current?.scrollTo?.(0, 0);
      } catch (error) {
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
        setEditorError(apiError.message);
      } finally {
        setSaving(false);
      }
    },
    [connected, draft, editingPreset, installedIds, presetsApi, saving, unsupportedIds],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!deleteTarget || deleting) return;
    const target = deleteTarget;
    setDeleting(true);
    try {
      await presetsApi.remove(target.id);
      setPresets(current => current.filter(item => item.id !== target.id));
      if (defaultPresetId === target.id) setDefaultPresetId(null);
      setDeleteTarget(null);
      publishToast({ message: `已删除预设「${target.name}」`, tone: 'success', durationMs: 2200 });
    } catch (error) {
      const apiError = asApiError(error);
      if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
      publishToast({ message: apiError.message, tone: 'error', durationMs: 3600 });
    } finally {
      setDeleting(false);
    }
  }, [defaultPresetId, deleteTarget, deleting, presetsApi]);

  return (
    <section
      ref={workspaceRef}
      className="teams-workspace"
      data-studio={editorOpen ? 'true' : undefined}
      aria-label={editorOpen ? '团队预设编辑器' : '团队预设工作台'}
    >
      {editorOpen ? (
        <TeamPresetStudio
          connected={connected}
          editingPreset={editingPreset}
          draft={draft}
          saving={saving}
          error={editorError}
          agents={catalogAgents}
          modelCache={modelCache}
          onChangeDraft={setDraft}
          onToggleMember={toggleDraftMember}
          onUpdateMemberField={updateDraftMemberField}
          onSelectAllInstalled={handleSelectAllInstalled}
          onClearAllMembers={handleClearAllMembers}
          onEnsureModels={ensureModelsLoaded}
          onOpenAgentConfig={onOpenAgentConfig}
          onOpenChannels={onOpenChannels}
          onSave={event => void handleSaveEditor(event)}
          onCancel={closeEditor}
        />
      ) : (
        <div className="teams-workspace-inner">
          <header className="page-header teams-header">
            <div className="page-header-text">
              <div className="teams-header-title-row">
                <h1>团队</h1>
                {presets.length > 0 && (
                  <span className="teams-header-count tabular-nums">
                    {presets.length} 个预设
                  </span>
                )}
              </div>
              <p>
                预设常用协作团队，新对话可一键选用；对话内的实时调整仅对当前对话生效，不会修改预设或影响其他对话。
              </p>
            </div>
            <div className="page-header-actions">
              {onOpenGlobalSettings && (
                <Button size="sm" variant="quiet" onClick={onOpenGlobalSettings}>
                  协作偏好
                  <ArrowUpRight size={14} strokeWidth={1.75} aria-hidden="true" />
                </Button>
              )}
              <IconButton
                size="sm"
                label="刷新团队预设"
                icon={<RefreshCw size={14} strokeWidth={1.75} className={refreshing ? 'spin' : undefined} />}
                disabled={!connected || loading || refreshing}
                onClick={() => void loadData(true)}
              />
              <Button
                variant="primary"
                size="sm"
                icon={<Plus size={14} strokeWidth={1.75} aria-hidden="true" />}
                disabled={!connected}
                onClick={openCreateStudio}
              >
                新建团队预设
              </Button>
            </div>
          </header>

          {!connected && (
            <Notice tone="warning" title="本地服务未连接">
              连接恢复后即可管理团队预设或将其应用到新对话。
            </Notice>
          )}

          {presets.length > 0 && (
            <div className="teams-toolbar">
              <label className="search-box teams-search">
                <Search size={14} strokeWidth={1.75} aria-hidden="true" />
                <input
                  type="search"
                  aria-label="筛选团队预设"
                  placeholder="按预设名称、说明、主控或成员筛选…"
                  value={query}
                  onChange={event => setQuery(event.target.value)}
                />
                {query && (
                  <IconButton
                    size="xs"
                    label="清空筛选"
                    icon={<X size={14} strokeWidth={1.75} />}
                    onClick={() => setQuery('')}
                  />
                )}
              </label>
              {activeProject && (
                <span className="teams-context-note">
                  当前项目：{activeProject.name}
                </span>
              )}
            </div>
          )}

          {loading ? (
            <div className="panel teams-skeleton-card">
              <Skeleton label="正在读取团队预设" lines={4} />
            </div>
          ) : loadError ? (
            <ErrorState
              title="团队预设没有载入"
              detail={loadError}
              onRetry={() => void loadData(false)}
            >
              本地服务暂时没有返回团队预设列表，请确认服务仍在运行后重试。
            </ErrorState>
          ) : presets.length === 0 ? (
            <EmptyState
              icon={<Users size={22} strokeWidth={1.75} />}
              title="还没有保存的团队预设"
              action={
                <Button
                  variant="primary"
                  size="sm"
                  icon={<Plus size={14} strokeWidth={1.75} aria-hidden="true" />}
                  disabled={!connected}
                  onClick={openCreateStudio}
                >
                  新建团队预设
                </Button>
              }
            >
              将常用的主控与执行者组合保存为预设，开启新对话时一键选用，无需每次手动调整分工与模型。
            </EmptyState>
          ) : visiblePresets.length === 0 ? (
            <EmptyState
              compact
              icon={<Search size={22} strokeWidth={1.75} />}
              title="没有匹配的团队预设"
              action={
                <Button size="sm" variant="secondary" onClick={() => setQuery('')}>
                  清空筛选
                </Button>
              }
            >
              换个关键词试试，或新建一个团队预设。
            </EmptyState>
          ) : (
            <ul className="teams-grid" aria-label="团队预设列表">
              {visiblePresets.map(preset => {
                const ext = readPresetExt(preset);
                const isDefault = defaultPresetId === preset.id;
                const coordinatorId = ext.coordinator_runtime?.trim() || null;
                const coordinatorModel = ext.coordinator_model?.trim() || null;
                const controlMode: TeamControlMode =
                  ext.control_mode === 'fine' ? 'fine' : 'automatic';
                const parallelLimit = clampParallelLimit(ext.parallel_limit);
                const assemblyMode: TeamAssemblyMode =
                  ext.mode === 'all_installed' ? 'all_installed' : 'selected';
                const enabledMembers = Object.entries(preset.members ?? {}).filter(
                  ([, entry]) => entry.enabled !== false,
                );
                const updatedText = formatPresetUpdated(preset);
                const isBusy = busyPresetId === preset.id;
                const coordinatorLabel = coordinatorId
                  ? runtimeLabelById.get(coordinatorId) ?? coordinatorId
                  : '自动主控';

                return (
                  <li key={preset.id} className="teams-grid-item">
                    <article
                      className="teams-card"
                      data-default={isDefault ? 'true' : undefined}
                    >
                      <div className="teams-card-header">
                        <div className="teams-card-title-row">
                          <h2 className="teams-card-title">{preset.name}</h2>
                          {isDefault && <StatusChip tone="teal">默认</StatusChip>}
                        </div>
                        <div className="teams-card-meta">
                          <Tag>
                            <span className="teams-meta-tag">
                              {controlMode === 'fine' ? (
                                <ShieldCheck size={11} strokeWidth={1.75} aria-hidden="true" />
                              ) : (
                                <Zap size={11} strokeWidth={1.75} aria-hidden="true" />
                              )}
                              <span>{controlMode === 'fine' ? '精细模式' : '自动模式'}</span>
                            </span>
                          </Tag>
                          <Tag>
                            <span className="teams-meta-tag tabular-nums">
                              <Layers size={11} strokeWidth={1.75} aria-hidden="true" />
                              <span>并行上限 {parallelLimit}</span>
                            </span>
                          </Tag>
                          <Tag>
                            <span className="teams-meta-tag tabular-nums">
                              {assemblyMode === 'all_installed'
                                ? '全部已安装'
                                : `${enabledMembers.length} 位成员`}
                            </span>
                          </Tag>
                        </div>
                      </div>

                      <p
                        className="teams-card-desc"
                        data-empty={!preset.description ? 'true' : undefined}
                      >
                        {preset.description || '未填写说明'}
                      </p>

                      {/* Visual Lead -> Members Avatar Strip */}
                      <div
                        className="teams-card-formation"
                        aria-label={`${preset.name} 成员构成`}
                      >
                        <div className="teams-formation-lead-col">
                          <span
                            className="teams-formation-lead"
                            data-auto={!coordinatorId ? 'true' : undefined}
                            title={
                              coordinatorId
                                ? `主控：${coordinatorLabel}${coordinatorModel ? ` · ${coordinatorModel}` : ''}`
                                : '主控：自动沿用对话或全局默认'
                            }
                          >
                            {coordinatorId ? (
                              <AgentAvatar
                                runtime={coordinatorId}
                                className="teams-card-avatar"
                              />
                            ) : (
                              <span className="teams-auto-avatar" aria-hidden="true">
                                <Sparkles size={13} strokeWidth={1.75} />
                              </span>
                            )}
                            <span className="teams-formation-lead-copy">
                              <span className="teams-formation-lead-top">
                                <span className="teams-chip-name">{coordinatorLabel}</span>
                                <span className="teams-lead-micro-badge">
                                  <Crown size={9} strokeWidth={2} aria-hidden="true" />
                                  <span>主控</span>
                                </span>
                              </span>
                              {coordinatorModel && (
                                <span className="teams-chip-model teams-mono">
                                  <ModelBrandIcon
                                    model={coordinatorModel}
                                    size={12}
                                    fallback="none"
                                    className="teams-model-brand-icon"
                                  />
                                  <span className="teams-chip-model-text">
                                    {coordinatorModel}
                                  </span>
                                </span>
                              )}
                            </span>
                          </span>
                        </div>

                        <ArrowRight
                          size={13}
                          strokeWidth={1.75}
                          className="teams-formation-arrow"
                          aria-hidden="true"
                        />

                        <div className="teams-formation-members">
                          {enabledMembers.length > 0 ? (
                            enabledMembers.map(([memberId, member]) => {
                              const displayName = runtimeLabelById.get(memberId) ?? memberId;
                              const modelText = member.default_model?.trim();
                              const roleText = member.role_description?.trim();
                              const detailParts = [modelText, roleText].filter(Boolean);
                              return (
                                <span
                                  key={memberId}
                                  className="teams-member-chip"
                                  title={
                                    detailParts.length > 0
                                      ? `${displayName} · ${detailParts.join(' · ')}`
                                      : displayName
                                  }
                                >
                                  <AgentAvatar
                                    runtime={memberId}
                                    className="teams-chip-avatar"
                                  />
                                  <span className="teams-chip-name">{displayName}</span>
                                  {modelText && (
                                    <span className="teams-chip-model teams-mono">
                                      <ModelBrandIcon
                                        model={modelText}
                                        size={12}
                                        fallback="none"
                                        className="teams-model-brand-icon"
                                      />
                                      <span className="teams-chip-model-text">
                                        {modelText}
                                      </span>
                                    </span>
                                  )}
                                  {roleText && (
                                    <span className="teams-chip-role">{roleText}</span>
                                  )}
                                </span>
                              );
                            })
                          ) : (
                            <span className="teams-member-empty">
                              {assemblyMode === 'all_installed'
                                ? '启动时自动纳入本机全部已安装 Agent'
                                : '暂未选定执行成员'}
                            </span>
                          )}
                        </div>
                      </div>

                      <div className="teams-card-footer">
                        <div className="teams-card-primary-actions">
                          {onStartWithPreset && (
                            <Button
                              size="sm"
                              variant="primary"
                              icon={<SquarePen size={14} strokeWidth={1.75} aria-hidden="true" />}
                              busy={startingPresetId === preset.id}
                              disabled={!connected || startingPresetId === preset.id}
                              onClick={() => void handleStartWithPreset(preset)}
                            >
                              用于新对话
                            </Button>
                          )}
                          <Button
                            size="sm"
                            variant="quiet"
                            icon={
                              <Star
                                size={14}
                                strokeWidth={1.75}
                                fill={isDefault ? 'currentColor' : 'none'}
                                aria-hidden="true"
                              />
                            }
                            disabled={!connected || isBusy}
                            onClick={() => void handleToggleDefault(preset)}
                          >
                            {isDefault ? '取消默认' : '设为默认'}
                          </Button>
                        </div>

                        <div className="teams-card-icon-actions">
                          {updatedText && (
                            <span className="teams-card-updated tabular-nums">{updatedText}</span>
                          )}
                          <IconButton
                            size="sm"
                            label={`复制 ${preset.name}`}
                            icon={<Copy size={14} strokeWidth={1.75} />}
                            disabled={!connected || isBusy}
                            onClick={() => void handleDuplicate(preset)}
                          />
                          <IconButton
                            size="sm"
                            label={`编辑 ${preset.name}`}
                            icon={<PencilLine size={14} strokeWidth={1.75} />}
                            disabled={!connected || isBusy}
                            onClick={() => openEditStudio(preset)}
                          />
                          <IconButton
                            size="sm"
                            className="danger-text"
                            label={`删除 ${preset.name}`}
                            icon={<Trash2 size={14} strokeWidth={1.75} />}
                            disabled={!connected || isBusy}
                            onClick={() => setDeleteTarget(preset)}
                          />
                        </div>
                      </div>
                    </article>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}

      {deleteTarget && (
        <Modal
          title="删除团队预设"
          subtitle={deleteTarget.name}
          className="confirm-dialog"
          trackWork={false}
          dismissButton={false}
          closeDisabled={deleting}
          onClose={() => {
            if (!deleting) setDeleteTarget(null);
          }}
        >
          <div className="modal-body">
            <p className="teams-confirm-copy">
              删除后不会影响已经创建或正在运行中的对话团队配置。
            </p>
          </div>
          <ModalFooter>
            <Button
              variant="secondary"
              data-autofocus
              disabled={deleting}
              onClick={() => setDeleteTarget(null)}
            >
              取消
            </Button>
            <Button
              variant="danger"
              busy={deleting}
              disabled={deleting}
              onClick={() => void handleConfirmDelete()}
            >
              确认删除
            </Button>
          </ModalFooter>
        </Modal>
      )}
    </section>
  );
}

export default TeamPresetsWorkspace;
