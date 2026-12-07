import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  ChevronRight,
  Crown,
  Layers,
  Search,
  ShieldCheck,
  Sparkles,
  Users,
  X,
  Zap,
} from 'lucide-react';
import AgentAvatar from '../chat/AgentAvatar';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import type { AgentModelsView } from '../settings/types';
import { Button, Notice } from '../ui';
import {
  SearchableModelPicker,
  resolveConcreteDefaultModel,
} from './SearchableModelPicker';
import type { TeamPreset } from './types';

export type TeamControlMode = 'automatic' | 'fine';
export type TeamAssemblyMode = 'selected' | 'all_installed';

export interface TeamStudioAgentRow {
  id: string;
  displayName: string;
  installed: boolean;
  version: string | null;
  integrationStatus: string;
}

export interface TeamStudioMemberDraft {
  enabled: boolean;
  defaultModel: string;
  roleDescription: string;
}

export interface TeamStudioDraft {
  name: string;
  description: string;
  coordinatorRuntime: string;
  coordinatorModel: string;
  controlMode: TeamControlMode;
  parallelLimit: number;
  mode: TeamAssemblyMode;
  members: Record<string, TeamStudioMemberDraft>;
}

export interface TeamStudioModelCacheEntry {
  loading: boolean;
  loaded: boolean;
  error: string;
  view: AgentModelsView | null;
}

export interface TeamPresetStudioProps {
  connected: boolean;
  editingPreset: TeamPreset | null;
  draft: TeamStudioDraft;
  saving: boolean;
  error: string;
  agents: readonly TeamStudioAgentRow[];
  modelCache: Readonly<Record<string, TeamStudioModelCacheEntry>>;
  onChangeDraft: (updater: (current: TeamStudioDraft) => TeamStudioDraft) => void;
  onToggleMember: (agentId: string, nextEnabled: boolean) => void;
  onUpdateMemberField: (
    agentId: string,
    field: 'defaultModel' | 'roleDescription',
    value: string,
    installed: boolean,
  ) => void;
  onSelectAllInstalled: () => void;
  onClearAllMembers: () => void;
  onEnsureModels: (runtime: string, force?: boolean) => void;
  onOpenAgentConfig?: (agentId: string) => void;
  onOpenChannels?: () => void;
  onSave: (event: FormEvent) => void;
  onCancel: () => void;
}

export const PARALLEL_LIMIT_OPTIONS = [1, 2, 3, 4, 5, 6, 7, 8] as const;
export const MAX_PARALLEL_LIMIT = 32;
export const MAX_ROLE_CHARS = 500;

export const MAINSTREAM_AGENT_ORDER: readonly string[] = [
  'claude',
  'codex',
  'antigravity',
  'opencode',
  'pi',
  'cursor',
  'grok-build',
  'kimi',
  'hermes',
  'copilot',
  'omp',
  'dsh',
  'codebuddy',
  'droid',
  'qwen',
  'cline',
  'amp',
  'kilocode',
  'gemini',
];

const QUICK_ROLE_TAGS = [
  '主控统筹',
  '后端开发',
  '前端与 UI',
  '实验分析',
  '代码审查',
  '文献检索',
] as const;

export function mainstreamRank(agentId: string): number {
  const index = MAINSTREAM_AGENT_ORDER.indexOf(agentId);
  return index >= 0 ? index : MAINSTREAM_AGENT_ORDER.length;
}

export function isUnsupportedIntegration(status: string): boolean {
  return status === 'not_integrated';
}

export function isMemberActiveInDraft(
  draft: TeamStudioDraft,
  agentId: string,
  installed: boolean,
  integrationStatus = 'integrated',
): boolean {
  if (isUnsupportedIntegration(integrationStatus)) return false;
  const entry = draft.members[agentId];
  if (draft.mode === 'all_installed') {
    if (!installed) return entry?.enabled === true;
    return entry ? entry.enabled : true;
  }
  return entry?.enabled === true;
}

function toggleQuickRoleTag(current: string, tag: string): string {
  const parts = current
    .split(/[、,，]/)
    .map(part => part.trim())
    .filter(Boolean);
  if (parts.includes(tag)) {
    return parts.filter(part => part !== tag).join('、');
  }
  return [...parts, tag].join('、').slice(0, MAX_ROLE_CHARS);
}

function hasQuickRoleTag(current: string, tag: string): boolean {
  return current
    .split(/[、,，]/)
    .map(part => part.trim())
    .includes(tag);
}

export function TeamPresetStudio({
  connected,
  editingPreset,
  draft,
  saving,
  error,
  agents,
  modelCache,
  onChangeDraft,
  onToggleMember,
  onUpdateMemberField,
  onSelectAllInstalled,
  onClearAllMembers,
  onEnsureModels,
  onOpenAgentConfig,
  onOpenChannels,
  onSave,
  onCancel,
}: TeamPresetStudioProps) {
  const nameInputRef = useRef<HTMLInputElement>(null);
  const customConcurrencyInputRef = useRef<HTMLInputElement>(null);
  const [memberQuery, setMemberQuery] = useState('');
  const [customConcurrencyOpen, setCustomConcurrencyOpen] = useState(
    () => draft.parallelLimit > 8,
  );
  const [customConcurrencyInput, setCustomConcurrencyInput] = useState(
    () => String(draft.parallelLimit),
  );
  const isCustomConcurrency = customConcurrencyOpen || draft.parallelLimit > 8;

  useEffect(() => {
    if (!editingPreset) {
      nameInputRef.current?.focus();
    }
  }, [editingPreset]);

  const prevEditingPresetIdRef = useRef<string | null>(editingPreset?.id ?? null);
  useEffect(() => {
    const nextId = editingPreset?.id ?? null;
    if (prevEditingPresetIdRef.current !== nextId) {
      prevEditingPresetIdRef.current = nextId;
      setCustomConcurrencyOpen(draft.parallelLimit > 8);
      setCustomConcurrencyInput(String(draft.parallelLimit));
    }
  }, [draft.parallelLimit, editingPreset?.id]);

  useEffect(() => {
    if (document.activeElement === customConcurrencyInputRef.current) return;
    setCustomConcurrencyInput(String(draft.parallelLimit));
  }, [draft.parallelLimit]);

  const installedAgents = useMemo(
    () => agents.filter(agent => agent.installed),
    [agents],
  );
  const uninstalledAgents = useMemo(
    () => agents.filter(agent => !agent.installed),
    [agents],
  );
  const installedSupportedCount = useMemo(
    () => installedAgents.filter(agent => !isUnsupportedIntegration(agent.integrationStatus)).length,
    [installedAgents],
  );

  const selectedCoordinator = useMemo(
    () =>
      draft.coordinatorRuntime
        ? agents.find(agent => agent.id === draft.coordinatorRuntime) ?? null
        : null,
    [agents, draft.coordinatorRuntime],
  );

  // Lead tile partition: show installed agents (+ currently selected uninstalled coordinator) directly;
  // undetected & unsupported extras tuck neatly in a collapsible disclosure below.
  const primaryLeadAgents = useMemo(() => {
    const primary: TeamStudioAgentRow[] = [];
    const seen = new Set<string>();
    for (const agent of installedAgents) {
      primary.push(agent);
      seen.add(agent.id);
    }
    if (selectedCoordinator && !seen.has(selectedCoordinator.id)) {
      primary.push(selectedCoordinator);
      seen.add(selectedCoordinator.id);
    }
    return primary;
  }, [installedAgents, selectedCoordinator]);

  const secondaryLeadAgents = useMemo(() => {
    const primaryIds = new Set(primaryLeadAgents.map(agent => agent.id));
    return agents.filter(agent => !primaryIds.has(agent.id));
  }, [agents, primaryLeadAgents]);

  // Active executor members for the live hero topology preview & count pill.
  const activeMembers = useMemo(
    () =>
      agents.filter(agent =>
        isMemberActiveInDraft(draft, agent.id, agent.installed, agent.integrationStatus),
      ),
    [agents, draft],
  );

  // Filtered roster lists for Section B search.
  const memberNeedle = memberQuery.trim().toLocaleLowerCase();
  const filteredInstalledMembers = useMemo(() => {
    if (!memberNeedle) return installedAgents;
    return installedAgents.filter(agent =>
      `${agent.displayName} ${agent.id} ${draft.members[agent.id]?.roleDescription ?? ''}`
        .toLocaleLowerCase()
        .includes(memberNeedle),
    );
  }, [draft.members, installedAgents, memberNeedle]);

  const filteredUninstalledMembers = useMemo(() => {
    if (!memberNeedle) return uninstalledAgents;
    return uninstalledAgents.filter(agent =>
      `${agent.displayName} ${agent.id} ${draft.members[agent.id]?.roleDescription ?? ''}`
        .toLocaleLowerCase()
        .includes(memberNeedle),
    );
  }, [draft.members, uninstalledAgents, memberNeedle]);

  const coordinatorCache = draft.coordinatorRuntime
    ? modelCache[draft.coordinatorRuntime]
    : undefined;
  const coordinatorResolvedModel = useMemo(() => {
    if (!draft.coordinatorRuntime) return null;
    const explicit = draft.coordinatorModel.trim();
    if (explicit) return { label: explicit, kind: 'explicit' as const };
    const concreteDefault = resolveConcreteDefaultModel(coordinatorCache?.view ?? null);
    if (concreteDefault) return { label: concreteDefault, kind: 'default' as const };
    if (coordinatorCache?.loaded) return { label: '待配置模型', kind: 'unconfigured' as const };
    return { label: '沿用默认配置', kind: 'pending' as const };
  }, [coordinatorCache, draft.coordinatorModel, draft.coordinatorRuntime]);

  function selectCoordinator(nextRuntime: string) {
    if (saving) return;
    if (nextRuntime === draft.coordinatorRuntime) return;
    onChangeDraft(current => ({
      ...current,
      coordinatorRuntime: nextRuntime,
      coordinatorModel: '',
    }));
    if (nextRuntime) {
      onEnsureModels(nextRuntime);
    }
  }

  function renderLeadTile(agent: TeamStudioAgentRow) {
    const unsupported = isUnsupportedIntegration(agent.integrationStatus);
    const isSelected = draft.coordinatorRuntime === agent.id;
    const availabilityLabel = unsupported
      ? '暂不支持'
      : agent.installed
        ? agent.version
          ? `v${agent.version}`
          : '已就绪'
        : '未检测到';

    return (
      <button
        key={agent.id}
        type="button"
        role="radio"
        aria-checked={isSelected}
        className="studio-lead-tile"
        data-selected={isSelected ? 'true' : undefined}
        data-installed={agent.installed ? 'true' : 'false'}
        data-unsupported={unsupported ? 'true' : undefined}
        disabled={saving || unsupported}
        title={
          unsupported
            ? `${agent.displayName} 暂不支持接入协作`
            : `${agent.displayName} · ${agent.installed ? '已就绪' : '未检测到'}`
        }
        onClick={() => selectCoordinator(agent.id)}
      >
        <div className="studio-lead-tile-top">
          <AgentAvatar runtime={agent.id} className="studio-lead-tile-avatar" />
          {isSelected ? (
            <span className="studio-lead-pill">
              <Crown size={10} strokeWidth={2} aria-hidden="true" />
              <span>主控</span>
            </span>
          ) : unsupported ? (
            <span className="studio-unsupported-pill">暂不支持</span>
          ) : (
            <span
              className="studio-ready-dot"
              data-status={agent.installed ? 'ready' : 'missing'}
              title={agent.installed ? '已就绪' : '未检测到'}
              aria-hidden="true"
            />
          )}
        </div>
        <div className="studio-lead-tile-bottom">
          <span className="studio-lead-tile-name">{agent.displayName}</span>
          <span className="studio-lead-tile-sub tabular-nums">{availabilityLabel}</span>
        </div>
      </button>
    );
  }

  function renderMemberCard(agent: TeamStudioAgentRow) {
    const unsupported = isUnsupportedIntegration(agent.integrationStatus);
    const enabled = isMemberActiveInDraft(
      draft,
      agent.id,
      agent.installed,
      agent.integrationStatus,
    );
    const entry = draft.members[agent.id];
    const isLead = draft.coordinatorRuntime === agent.id;
    const cache = modelCache[agent.id];
    const roleValue = entry?.roleDescription ?? '';
    const explicitMemberModel = entry?.defaultModel.trim() || null;
    const resolvedMemberModel =
      explicitMemberModel || resolveConcreteDefaultModel(cache?.view ?? null);

    return (
      <li
        key={agent.id}
        className="studio-member-card"
        data-enabled={enabled ? 'true' : 'false'}
        data-installed={agent.installed ? 'true' : 'false'}
        data-unsupported={unsupported ? 'true' : undefined}
      >
        <div className="studio-member-head">
          <div className="studio-member-identity">
            <AgentAvatar runtime={agent.id} className="studio-member-avatar" />
            <div className="studio-member-title-stack">
              <div className="studio-member-name-row">
                <span className="studio-member-name">{agent.displayName}</span>
                {isLead && (
                  <span className="studio-member-lead-tag">
                    <Crown size={10} strokeWidth={2} aria-hidden="true" />
                    <span>主控</span>
                  </span>
                )}
                {agent.version && (
                  <span className="studio-member-version tabular-nums">v{agent.version}</span>
                )}
                {unsupported ? (
                  <span className="studio-unsupported-pill">暂不支持接入</span>
                ) : agent.installed ? (
                  <span className="studio-member-status is-ready">
                    <span className="studio-ready-dot" data-status="ready" aria-hidden="true" />
                    <span>已就绪</span>
                  </span>
                ) : (
                  <span className="studio-member-status is-missing">
                    <span className="studio-ready-dot" data-status="missing" aria-hidden="true" />
                    <span>未检测到</span>
                  </span>
                )}
              </div>
              <div className="studio-member-sub-row">
                <span className="studio-member-id teams-mono">{agent.id}</span>
                {resolvedMemberModel && !unsupported && (
                  <span
                    className="studio-member-model-badge teams-mono"
                    title={`${agent.displayName} 模型：${resolvedMemberModel}`}
                  >
                    <ModelBrandIcon
                      model={resolvedMemberModel}
                      size={12}
                      fallback="none"
                      className="teams-model-brand-icon"
                    />
                    <span className="studio-member-model-text">
                      {resolvedMemberModel}
                    </span>
                  </span>
                )}
              </div>
            </div>
          </div>

          <div className="studio-member-actions">
            {!unsupported && !isLead && (agent.installed || enabled) && (
              <button
                type="button"
                className="studio-promote-lead-btn"
                disabled={saving}
                onClick={() => selectCoordinator(agent.id)}
              >
                <Crown size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>设为主控</span>
              </button>
            )}
            <label className="studio-member-switch">
              <input
                type="checkbox"
                className="switch"
                role="switch"
                aria-label={`包含成员 ${agent.displayName}`}
                aria-checked={enabled}
                checked={enabled}
                disabled={saving || unsupported || (!agent.installed && !enabled)}
                onChange={event => onToggleMember(agent.id, event.target.checked)}
              />
            </label>
          </div>
        </div>

        {enabled && !unsupported && (
          <div className="studio-member-shelf">
            <div className="studio-member-field">
              <span className="studio-field-micro-label">执行模型</span>
              <SearchableModelPicker
                runtime={agent.id}
                agentName={agent.displayName}
                ariaLabel={`${agent.displayName} 执行模型`}
                value={entry?.defaultModel ?? ''}
                modelsView={cache?.view ?? null}
                loading={Boolean(cache?.loading)}
                loadError={cache?.error}
                disabled={saving}
                onChange={modelId =>
                  onUpdateMemberField(agent.id, 'defaultModel', modelId, agent.installed)
                }
                onRetryLoad={() => onEnsureModels(agent.id, true)}
                onOpenAgentConfig={onOpenAgentConfig}
                onOpenChannels={onOpenChannels}
              />
            </div>

            <div className="studio-member-field">
              <span className="studio-field-micro-label">分工说明</span>
              <input
                type="text"
                className="input studio-role-input"
                maxLength={MAX_ROLE_CHARS}
                aria-label={`${agent.displayName} 分工说明`}
                placeholder="例如：负责核心实现、实验验证或代码审查"
                value={roleValue}
                disabled={saving}
                onChange={event =>
                  onUpdateMemberField(
                    agent.id,
                    'roleDescription',
                    event.target.value,
                    agent.installed,
                  )
                }
              />
              <div className="studio-role-presets" aria-label={`${agent.displayName} 快捷分工标签`}>
                {QUICK_ROLE_TAGS.map(tag => {
                  const active = hasQuickRoleTag(roleValue, tag);
                  return (
                    <button
                      key={tag}
                      type="button"
                      className="studio-role-chip"
                      data-active={active ? 'true' : undefined}
                      disabled={saving}
                      onClick={() =>
                        onUpdateMemberField(
                          agent.id,
                          'roleDescription',
                          toggleQuickRoleTag(roleValue, tag),
                          agent.installed,
                        )
                      }
                    >
                      {active && <Check size={11} strokeWidth={2} aria-hidden="true" />}
                      <span>{tag}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          </div>
        )}
      </li>
    );
  }

  return (
    <form className="studio-shell" onSubmit={onSave} aria-label={editingPreset ? '编辑团队预设' : '新建团队预设'}>
      <header className="studio-topbar">
        <div className="studio-topbar-inner">
          <div className="studio-topbar-left">
            <button
              type="button"
              className="studio-back-btn"
              disabled={saving}
              onClick={onCancel}
            >
              <ArrowLeft size={15} strokeWidth={1.75} aria-hidden="true" />
              <span>返回团队列表</span>
            </button>
            <span className="studio-topbar-sep" aria-hidden="true" />
            <div className="studio-topbar-title-group">
              <h1 className="studio-topbar-title">
                {editingPreset ? `编辑 · ${editingPreset.name}` : '新建团队预设'}
              </h1>
            </div>
          </div>

          <div className="studio-topbar-actions">
            <Button variant="secondary" size="sm" disabled={saving} onClick={onCancel}>
              取消
            </Button>
            <Button
              variant="primary"
              size="sm"
              type="submit"
              busy={saving}
              disabled={!connected || saving || !draft.name.trim()}
            >
              保存预设
            </Button>
          </div>
        </div>
      </header>

      <div className="studio-canvas">
        {!connected && (
          <Notice tone="warning" compact>
            本地服务未连接，连接恢复后即可保存团队预设。
          </Notice>
        )}

        {error && (
          <Notice tone="error" compact role="alert">
            {error}
          </Notice>
        )}

        {/* 1. Live Visual Formation Preview Banner */}
        <section className="studio-hero" aria-label="实时团队编队预览">
          <div className="studio-hero-head">
            <div className="studio-hero-title-wrap">
              <span className="studio-hero-live-dot" aria-hidden="true" />
              <span className="studio-hero-kicker">实时编队预览</span>
              <span className="studio-hero-team-name">
                {draft.name.trim() || '未命名协作团队'}
              </span>
            </div>
            <div className="studio-hero-telemetry">
              <span className="studio-telemetry-pill">
                {draft.controlMode === 'fine' ? (
                  <ShieldCheck size={12} strokeWidth={1.75} aria-hidden="true" />
                ) : (
                  <Zap size={12} strokeWidth={1.75} aria-hidden="true" />
                )}
                <span>{draft.controlMode === 'fine' ? '精细审批' : '自动推进'}</span>
              </span>
              <span className="studio-telemetry-pill tabular-nums">
                <Layers size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>最多 {draft.parallelLimit} 并行</span>
              </span>
              <span className="studio-telemetry-pill tabular-nums">
                <Users size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>
                  {draft.mode === 'all_installed'
                    ? `全部已安装 (${activeMembers.length})`
                    : `${activeMembers.length} 位成员`}
                </span>
              </span>
            </div>
          </div>

          <div className="studio-topology">
            {/* Lead Node */}
            <div className="studio-lead-node">
              {draft.coordinatorRuntime ? (
                <AgentAvatar
                  runtime={draft.coordinatorRuntime}
                  className="studio-lead-avatar"
                />
              ) : (
                <span className="studio-auto-lead-emblem" aria-hidden="true">
                  <Sparkles size={18} strokeWidth={1.75} />
                </span>
              )}
              <div className="studio-lead-node-info">
                <div className="studio-lead-node-title-row">
                  <span className="studio-lead-node-name">
                    {selectedCoordinator?.displayName ??
                      (draft.coordinatorRuntime || '自动主控')}
                  </span>
                  <span className="studio-lead-badge">
                    <Crown size={11} strokeWidth={2} aria-hidden="true" />
                    <span>主控</span>
                  </span>
                </div>
                <div className="studio-lead-node-model">
                  {coordinatorResolvedModel ? (
                    <span
                      className="studio-model-pill teams-mono"
                      data-kind={coordinatorResolvedModel.kind}
                    >
                      {(coordinatorResolvedModel.kind === 'explicit' ||
                        coordinatorResolvedModel.kind === 'default') && (
                        <ModelBrandIcon
                          model={coordinatorResolvedModel.label}
                          size={12}
                          fallback="none"
                          className="teams-model-brand-icon"
                        />
                      )}
                      <span className="studio-model-pill-text">
                        {coordinatorResolvedModel.label}
                      </span>
                    </span>
                  ) : (
                    <span className="studio-model-pill" data-kind="pending">
                      跟随对话默认主控
                    </span>
                  )}
                </div>
              </div>
            </div>

            {/* Center Connector */}
            <div className="studio-connector" aria-hidden="true">
              <div className="studio-connector-line">
                <span className="studio-flow-dot is-dot-1" />
                <span className="studio-flow-dot is-dot-2" />
                <span className="studio-flow-dot is-dot-3" />
                <ArrowRight size={14} strokeWidth={1.75} className="studio-connector-arrow" />
              </div>
              <span className="studio-connector-caption tabular-nums">
                {draft.controlMode === 'fine' ? '审批派工' : '并行分派'} · {draft.parallelLimit}x
              </span>
            </div>

            {/* Executor Nodes */}
            <div className="studio-executors-zone">
              <div className="studio-executors-label">
                <span>执行成员</span>
                <span className="tabular-nums">{activeMembers.length}</span>
              </div>
              {activeMembers.length === 0 ? (
                <div className="studio-executors-empty">
                  在右侧成员列表开启协作成员，编队将实时同步呈现
                </div>
              ) : (
                <div className="studio-executors-chips">
                  {activeMembers.map(agent => {
                    const entry = draft.members[agent.id];
                    const explicitModel = entry?.defaultModel.trim();
                    const defaultModel = resolveConcreteDefaultModel(
                      modelCache[agent.id]?.view ?? null,
                    );
                    const modelText = explicitModel || defaultModel;
                    return (
                      <span
                        key={agent.id}
                        className="studio-executor-chip"
                        title={
                          modelText
                            ? `${agent.displayName} · ${modelText}`
                            : agent.displayName
                        }
                      >
                        <AgentAvatar
                          runtime={agent.id}
                          className="studio-executor-avatar"
                        />
                        <span className="studio-executor-name">{agent.displayName}</span>
                        {modelText && (
                          <span className="studio-executor-model teams-mono">
                            <ModelBrandIcon
                              model={modelText}
                              size={12}
                              fallback="none"
                              className="teams-model-brand-icon"
                            />
                            <span className="studio-executor-model-text">
                              {modelText}
                            </span>
                          </span>
                        )}
                      </span>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        </section>

        {/* 2. Two-Column Balanced Studio Body */}
        <div className="studio-body">
          {/* Left Column: Basic Info & Runtime Strategy */}
          <div className="studio-sidebar">
            {/* Card 1: Name & Description */}
            <section className="studio-card" aria-label="基础信息">
              <div className="studio-card-head">
                <h2 className="studio-card-title">基础信息</h2>
              </div>
              <div className="studio-card-fields">
                <label className="field">
                  <span>预设名称</span>
                  <input
                    ref={nameInputRef}
                    type="text"
                    className="input"
                    required
                    maxLength={80}
                    placeholder="例如：论文实验与代码审查小队"
                    value={draft.name}
                    disabled={saving}
                    onChange={event =>
                      onChangeDraft(current => ({ ...current, name: event.target.value }))
                    }
                  />
                </label>

                <label className="field">
                  <span>
                    简介说明 <span className="studio-optional-tag">可选</span>
                  </span>
                  <textarea
                    className="textarea studio-desc-textarea"
                    rows={2}
                    maxLength={240}
                    placeholder="简述该团队擅长的任务类型与协作节奏"
                    value={draft.description}
                    disabled={saving}
                    onChange={event =>
                      onChangeDraft(current => ({ ...current, description: event.target.value }))
                    }
                  />
                </label>
              </div>
            </section>

            {/* Card 2: Execution Mode */}
            <section className="studio-card" aria-label="执行模式">
              <div className="studio-card-head">
                <h2 className="studio-card-title">执行模式</h2>
              </div>
              <div className="studio-mode-grid" role="radiogroup" aria-label="控制模式">
                <button
                  type="button"
                  role="radio"
                  aria-checked={draft.controlMode === 'automatic'}
                  className="studio-mode-card"
                  data-selected={draft.controlMode === 'automatic' ? 'true' : undefined}
                  disabled={saving}
                  onClick={() =>
                    onChangeDraft(current => ({ ...current, controlMode: 'automatic' }))
                  }
                >
                  <span className="studio-mode-icon" aria-hidden="true">
                    <Zap size={16} strokeWidth={1.75} />
                  </span>
                  <span className="studio-mode-copy">
                    <span className="studio-mode-name">自动模式</span>
                    <span className="studio-mode-desc">主控自动拆解并行推进</span>
                  </span>
                  <span className="studio-mode-check" aria-hidden="true">
                    {draft.controlMode === 'automatic' && <Check size={14} strokeWidth={2} />}
                  </span>
                </button>

                <button
                  type="button"
                  role="radio"
                  aria-checked={draft.controlMode === 'fine'}
                  className="studio-mode-card"
                  data-selected={draft.controlMode === 'fine' ? 'true' : undefined}
                  disabled={saving}
                  onClick={() =>
                    onChangeDraft(current => ({ ...current, controlMode: 'fine' }))
                  }
                >
                  <span className="studio-mode-icon" aria-hidden="true">
                    <ShieldCheck size={16} strokeWidth={1.75} />
                  </span>
                  <span className="studio-mode-copy">
                    <span className="studio-mode-name">精细模式</span>
                    <span className="studio-mode-desc">关键操作与派工前逐项确认</span>
                  </span>
                  <span className="studio-mode-check" aria-hidden="true">
                    {draft.controlMode === 'fine' && <Check size={14} strokeWidth={2} />}
                  </span>
                </button>
              </div>
            </section>

            {/* Card 3: Concurrency & Assembly Strategy */}
            <section className="studio-card" aria-label="并行与成员策略">
              <div className="studio-card-head">
                <h2 className="studio-card-title">并行上限</h2>
                <span className="studio-card-readout tabular-nums">
                  最多 {draft.parallelLimit} 路并行
                </span>
              </div>

              <div
                className="studio-concurrency-bar"
                role="radiogroup"
                aria-label="并行上限"
              >
                {PARALLEL_LIMIT_OPTIONS.map(limit => {
                  const selected = !isCustomConcurrency && draft.parallelLimit === limit;
                  return (
                    <button
                      key={limit}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      aria-label={`最多 ${limit} 个并行执行会话`}
                      className="studio-concurrency-pill tabular-nums"
                      data-selected={selected ? 'true' : undefined}
                      disabled={saving}
                      onClick={() => {
                        setCustomConcurrencyOpen(false);
                        setCustomConcurrencyInput(String(limit));
                        onChangeDraft(current => ({ ...current, parallelLimit: limit }));
                      }}
                    >
                      {limit}
                    </button>
                  );
                })}
                <button
                  type="button"
                  role="radio"
                  aria-checked={isCustomConcurrency}
                  aria-label="自定义并行上限"
                  className="studio-concurrency-pill is-custom"
                  data-selected={isCustomConcurrency ? 'true' : undefined}
                  disabled={saving}
                  onClick={() => {
                    setCustomConcurrencyOpen(true);
                    setCustomConcurrencyInput(String(draft.parallelLimit));
                    window.requestAnimationFrame(() => {
                      customConcurrencyInputRef.current?.focus();
                      customConcurrencyInputRef.current?.select();
                    });
                  }}
                >
                  自定义
                </button>
              </div>

              {isCustomConcurrency && (
                <div className="studio-concurrency-custom">
                  <label className="studio-concurrency-custom-field">
                    <input
                      ref={customConcurrencyInputRef}
                      type="number"
                      inputMode="numeric"
                      min={1}
                      max={MAX_PARALLEL_LIMIT}
                      step={1}
                      className="input studio-concurrency-input tabular-nums"
                      aria-label="自定义并行上限数值"
                      value={customConcurrencyInput}
                      disabled={saving}
                      onChange={event => {
                        const raw = event.target.value;
                        setCustomConcurrencyInput(raw);
                        const parsed = Number.parseInt(raw, 10);
                        if (Number.isFinite(parsed) && parsed >= 1) {
                          const clamped = Math.min(MAX_PARALLEL_LIMIT, Math.max(1, parsed));
                          onChangeDraft(current => ({ ...current, parallelLimit: clamped }));
                        }
                      }}
                      onBlur={() => {
                        const parsed = Number.parseInt(customConcurrencyInput, 10);
                        const clamped = Number.isFinite(parsed)
                          ? Math.min(MAX_PARALLEL_LIMIT, Math.max(1, parsed))
                          : draft.parallelLimit;
                        onChangeDraft(current => ({ ...current, parallelLimit: clamped }));
                        setCustomConcurrencyInput(String(clamped));
                      }}
                    />
                    <span className="studio-concurrency-unit">路并行</span>
                  </label>
                  <span className="studio-concurrency-hint tabular-nums">1–32</span>
                </div>
              )}

              <div className="studio-card-divider" />

              <div className="studio-card-head">
                <h2 className="studio-card-title">成员组装方式</h2>
              </div>
              <div
                className="studio-assembly-grid"
                role="radiogroup"
                aria-label="成员组装方式"
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={draft.mode === 'selected'}
                  className="studio-assembly-pill"
                  data-selected={draft.mode === 'selected' ? 'true' : undefined}
                  disabled={saving}
                  onClick={() =>
                    onChangeDraft(current => ({ ...current, mode: 'selected' }))
                  }
                >
                  <span className="studio-assembly-title">仅选定成员</span>
                  <span className="studio-assembly-desc">按右侧开关精准组合</span>
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={draft.mode === 'all_installed'}
                  className="studio-assembly-pill"
                  data-selected={draft.mode === 'all_installed' ? 'true' : undefined}
                  disabled={saving}
                  onClick={() =>
                    onChangeDraft(current => ({ ...current, mode: 'all_installed' }))
                  }
                >
                  <span className="studio-assembly-title">本机全部已安装</span>
                  <span className="studio-assembly-desc">自动纳入全部就绪 Agent</span>
                </button>
              </div>
            </section>
          </div>

          {/* Right Column: Visual Lead Selector & Visual Member Roster */}
          <div className="studio-main">
            {/* Section A: Lead Agent Visual Tile Selector */}
            <section className="studio-card" aria-label="选择主控 Agent">
              <div className="studio-card-head">
                <div className="studio-card-head-stack">
                  <h2 className="studio-card-title">选择主控 Agent</h2>
                  <p className="studio-card-subtitle">
                    所有正式接入的 Agent 均可担任主控，负责拆解目标、分派任务与汇总验收
                  </p>
                </div>
                <div className="studio-selection-badges">
                  <span className="studio-selection-pill">
                    {selectedCoordinator?.displayName ??
                      (draft.coordinatorRuntime || '自动默认')}
                  </span>
                  {coordinatorResolvedModel &&
                    (coordinatorResolvedModel.kind === 'explicit' ||
                      coordinatorResolvedModel.kind === 'default') && (
                      <span
                        className="studio-header-model-pill teams-mono"
                        title={`主控模型：${coordinatorResolvedModel.label}`}
                      >
                        <ModelBrandIcon
                          model={coordinatorResolvedModel.label}
                          size={12}
                          fallback="none"
                          className="teams-model-brand-icon"
                        />
                        <span className="studio-header-model-text">
                          {coordinatorResolvedModel.label}
                        </span>
                      </span>
                    )}
                </div>
              </div>

              <div
                className="studio-lead-radiogroup"
                role="radiogroup"
                aria-label="主控 Agent"
              >
                <div className="studio-lead-grid">
                  {/* First tile: Auto Default */}
                  <button
                    type="button"
                    role="radio"
                    aria-checked={draft.coordinatorRuntime === ''}
                    className="studio-lead-tile is-auto-tile"
                    data-selected={draft.coordinatorRuntime === '' ? 'true' : undefined}
                    disabled={saving}
                    onClick={() => selectCoordinator('')}
                  >
                    <div className="studio-lead-tile-top">
                      <span className="studio-auto-tile-icon" aria-hidden="true">
                        <Sparkles size={16} strokeWidth={1.75} />
                      </span>
                      {draft.coordinatorRuntime === '' && (
                        <span className="studio-lead-pill">
                          <Check size={10} strokeWidth={2} aria-hidden="true" />
                          <span>已选</span>
                        </span>
                      )}
                    </div>
                    <div className="studio-lead-tile-bottom">
                      <span className="studio-lead-tile-name">自动默认</span>
                      <span className="studio-lead-tile-sub">沿用对话或全局默认</span>
                    </div>
                  </button>

                  {primaryLeadAgents.map(renderLeadTile)}
                </div>

                {secondaryLeadAgents.length > 0 && (
                  <details
                    className="studio-lead-more"
                    open={primaryLeadAgents.length === 0 || undefined}
                  >
                    <summary>
                      <ChevronRight
                        size={14}
                        strokeWidth={1.75}
                        className="studio-disclosure-chevron"
                        aria-hidden="true"
                      />
                      <span>
                        更多 Agent · 未检测到与暂不支持（{secondaryLeadAgents.length}）
                      </span>
                    </summary>
                    <div className="studio-lead-grid is-secondary">
                      {secondaryLeadAgents.map(renderLeadTile)}
                    </div>
                  </details>
                )}
              </div>

              {draft.coordinatorRuntime !== '' && (
                <div className="studio-lead-model-shelf">
                  <div className="studio-lead-model-label">
                    <AgentAvatar
                      runtime={draft.coordinatorRuntime}
                      className="studio-mini-avatar"
                    />
                    <span className="studio-lead-model-title">
                      主控模型 · {selectedCoordinator?.displayName ?? draft.coordinatorRuntime}
                    </span>
                  </div>
                  <div className="studio-lead-model-picker">
                    <SearchableModelPicker
                      runtime={draft.coordinatorRuntime}
                      agentName={selectedCoordinator?.displayName ?? draft.coordinatorRuntime}
                      ariaLabel="主控模型"
                      value={draft.coordinatorModel}
                      modelsView={coordinatorCache?.view ?? null}
                      loading={Boolean(coordinatorCache?.loading)}
                      loadError={coordinatorCache?.error}
                      disabled={saving}
                      onChange={modelId =>
                        onChangeDraft(current => ({
                          ...current,
                          coordinatorModel: modelId,
                        }))
                      }
                      onRetryLoad={() => onEnsureModels(draft.coordinatorRuntime, true)}
                      onOpenAgentConfig={onOpenAgentConfig}
                      onOpenChannels={onOpenChannels}
                    />
                  </div>
                </div>
              )}
            </section>

            {/* Section B: Visual Member Roster Cards */}
            <section className="studio-card" aria-label="协作成员与模型分工">
              <div className="studio-roster-header">
                <div className="studio-roster-title-wrap">
                  <h2 className="studio-card-title">协作成员与模型分工</h2>
                  <span className="studio-count-pill tabular-nums">
                    已选 {activeMembers.length} 位成员
                  </span>
                </div>

                <div className="studio-roster-tools">
                  <label className="search-box studio-roster-search">
                    <Search size={13} strokeWidth={1.75} aria-hidden="true" />
                    <input
                      type="search"
                      aria-label="搜索协作成员 Agent"
                      placeholder="搜索 Agent…"
                      value={memberQuery}
                      onChange={event => setMemberQuery(event.target.value)}
                    />
                    {memberQuery && (
                      <button
                        type="button"
                        className="studio-search-clear"
                        aria-label="清空 Agent 搜索"
                        onClick={() => setMemberQuery('')}
                      >
                        <X size={12} strokeWidth={1.75} aria-hidden="true" />
                      </button>
                    )}
                  </label>

                  <div className="studio-roster-quick-btns">
                    <button
                      type="button"
                      className="studio-quick-btn"
                      disabled={saving || installedSupportedCount === 0}
                      onClick={onSelectAllInstalled}
                    >
                      全选已安装
                    </button>
                    <button
                      type="button"
                      className="studio-quick-btn"
                      disabled={saving || activeMembers.length === 0}
                      onClick={onClearAllMembers}
                    >
                      清空
                    </button>
                  </div>
                </div>
              </div>

              {draft.mode === 'all_installed' && (
                <p className="studio-mode-hint">
                  当前启用了「本机全部已安装」，已就绪的可用 Agent 默认全部加入团队；关闭单个成员开关会自动切换为「仅选定成员」。
                </p>
              )}

              {installedAgents.length === 0 ? (
                <p className="teams-editor-empty">
                  暂未检测到已安装的 Agent，你仍可保存预设并在「设置 → Agent 管理」中完成安装与检测。
                </p>
              ) : filteredInstalledMembers.length === 0 ? (
                <p className="teams-editor-empty">
                  已安装 Agent 中没有匹配「{memberQuery.trim()}」的成员。
                </p>
              ) : (
                <ul className="studio-roster-list" aria-label="协作成员列表">
                  {filteredInstalledMembers.map(renderMemberCard)}
                </ul>
              )}

              {uninstalledAgents.length > 0 &&
                (!memberNeedle || filteredUninstalledMembers.length > 0) && (
                  <details
                    className="studio-undetected-disclosure"
                    open={
                      Boolean(memberNeedle && filteredUninstalledMembers.length > 0) ||
                      undefined
                    }
                  >
                    <summary>
                      <ChevronRight
                        size={14}
                        strokeWidth={1.75}
                        className="studio-disclosure-chevron"
                        aria-hidden="true"
                      />
                      <span>
                        未在本机检测到（
                        {memberNeedle
                          ? `${filteredUninstalledMembers.length} / ${uninstalledAgents.length}`
                          : uninstalledAgents.length}
                        ）
                      </span>
                    </summary>
                    <ul className="studio-roster-list is-undetected">
                      {filteredUninstalledMembers.map(renderMemberCard)}
                    </ul>
                  </details>
                )}
            </section>
          </div>
        </div>
      </div>
    </form>
  );
}

export default TeamPresetStudio;
