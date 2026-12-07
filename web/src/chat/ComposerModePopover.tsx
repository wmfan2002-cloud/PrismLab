import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown, LoaderCircle, Lock, RefreshCw, Settings2, Shield, ShieldCheck, TriangleAlert } from 'lucide-react';
import { asApiError, newId, type ApiClient, type ApiError } from '../api';
import { ErrorDetail, IconButton, Modal, errorDetail } from '../ui';
import CommandNotice from './CommandNotice';
import { useCommand, useLatest } from './useCommand';
import { instanceName, modeLabel } from './labels';
import { retryOnceOnProjectConflict } from './versionRetry';
import type { AgentInstance, NativeCapabilities, NativeProfileState, ProjectSnapshot, RuntimeOption } from './types';

export type ComposerModePopoverProps = {
  api: ApiClient;
  project: ProjectSnapshot;
  instances: AgentInstance[];
  runtimeOptions?: RuntimeOption[];
  startMode?: 'automatic' | 'fine';
  connected?: boolean;
  disabled?: boolean;
  onUpdated: (project: ProjectSnapshot) => void;
  onOpenTeamMode: () => void;
  onQuickModeChange?: (mode: 'automatic' | 'fine') => void;
  onFailure?: (error: ApiError) => void;
};

type ModeOption = {
  value: 'automatic' | 'fine';
  title: string;
  subtitle: string;
};

const MODE_OPTIONS: ModeOption[] = [
  {
    value: 'automatic',
    title: '自动模式',
    subtitle: '授权范围内自主推进，原生免审批执行',
  },
  {
    value: 'fine',
    title: '精细模式',
    subtitle: '计划、派工与规则外工作由 Lab 授权；工具审批按 Agent 原生规则处理',
  },
];

type CachedProfileEntry = {
  versionKey: string;
  profile: NativeProfileState;
};

type ResolvedCapability = {
  source: 'cache' | 'snapshot';
  configured: boolean;
  capabilities: NativeCapabilities;
};

type ModeEvaluation =
  | { ok: true }
  | { ok: false; kind: 'pending' }
  | { ok: false; kind: 'error' | 'unconfigured' | 'unsupported'; message: string; detail?: string; retryable?: boolean };

const MAX_CACHED_PROFILES = 128;
const profileCacheByTransport = new WeakMap<ApiClient['transport'], Map<string, CachedProfileEntry>>();

function getProfileCache(api: ApiClient): Map<string, CachedProfileEntry> {
  let cache = profileCacheByTransport.get(api.transport);
  if (!cache) {
    cache = new Map();
    profileCacheByTransport.set(api.transport, cache);
  }
  return cache;
}

function profileCacheKey(api: ApiClient, projectId: string, instanceId: string): string {
  return `${api.token}\0${projectId}\0${instanceId}`;
}

function instanceVersionKey(instance: AgentInstance | undefined): string {
  return instance ? `${instance.version}\0${instance.availability}` : '';
}

function readCachedProfile(
  api: ApiClient,
  projectId: string,
  instanceId: string,
  versionKey: string,
): NativeProfileState | undefined {
  const entry = getProfileCache(api).get(profileCacheKey(api, projectId, instanceId));
  if (!entry || entry.versionKey !== versionKey) return undefined;
  return entry.profile;
}

function writeCachedProfile(
  api: ApiClient,
  projectId: string,
  instanceId: string,
  versionKey: string,
  profile: NativeProfileState,
): void {
  const cache = getProfileCache(api);
  const key = profileCacheKey(api, projectId, instanceId);
  cache.delete(key);
  cache.set(key, { versionKey, profile });
  if (cache.size > MAX_CACHED_PROFILES) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
}

function resolveSnapshotCapability(
  instance: AgentInstance | undefined,
  runtimeOptions: readonly RuntimeOption[] | undefined,
): ResolvedCapability | null {
  if (!instance) return null;
  const runtime = runtimeOptions?.find(item => item.runtime === instance.runtime);
  if (instance.availability === 'available') {
    if (runtime?.modes) {
      return { source: 'snapshot', configured: true, capabilities: runtime.modes };
    }
    if (instance.runtime === 'claude' || instance.runtime === 'codex') {
      return {
        source: 'snapshot',
        configured: true,
        capabilities: {
          automatic: true,
          fine: true,
          summary_only: instance.runtime === 'claude',
          reason: null,
        },
      };
    }
    return null;
  }
  if ((instance.availability === 'missing' || instance.availability === 'unsupported') && runtime?.modes) {
    return { source: 'snapshot', configured: false, capabilities: runtime.modes };
  }
  return null;
}

/**
 * Direct composer mode switcher. Reuses cached `/native-profile` results (keyed by instance version and
 * availability) and main-snapshot runtime capabilities so opening or switching modes stays instant and
 * non-blocking, silently backfilling uncached members in the background while surfacing real limits honestly.
 */
export default function ComposerModePopover({
  api,
  project,
  instances,
  runtimeOptions,
  startMode,
  connected = true,
  disabled = false,
  onUpdated,
  onOpenTeamMode,
  onQuickModeChange,
  onFailure,
}: ComposerModePopoverProps) {
  const activeMode: 'automatic' | 'fine' = startMode ?? project.mode;
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const apiRef = useLatest(api);
  const failureRef = useLatest(onFailure);
  const [open, setOpen] = useState(false);
  const [pendingCheckMode, setPendingCheckMode] = useState<'automatic' | 'fine' | null>(null);
  const [savingMode, setSavingMode] = useState<'automatic' | 'fine' | null>(null);
  const [optimisticMode, setOptimisticMode] = useState<'automatic' | 'fine' | null>(null);
  const [warning, setWarning] = useState<{ message: string; detail?: string; retryable?: boolean } | null>(null);
  const [refreshNonce, setRefreshNonce] = useState(0);
  const [refreshing, setRefreshing] = useState(false);
  const [profileRevision, setProfileRevision] = useState(0);
  const [profileErrors, setProfileErrors] = useState<Record<string, string>>({});
  const lastManualRefreshRef = useRef(0);

  const command = useCommand(error => {
    setOptimisticMode(null);
    setSavingMode(null);
    setOpen(true);
    failureRef.current?.(error);
  });
  const locked = command.locked;
  const displayedMode: 'automatic' | 'fine' = optimisticMode ?? activeMode;

  const coordinatorId = project.coordinator?.instance_id ?? null;
  const participating = useMemo(
    () => (coordinatorId ? [...new Set([coordinatorId, ...project.executor_ids].filter(Boolean))] : []),
    [coordinatorId, project.executor_ids],
  );
  const instancesById = useMemo(
    () => new Map(instances.map(item => [item.instance_id, item])),
    [instances],
  );
  const canChangeMode = project.available_actions.includes('select_coordinator');
  const lockReason = coordinatorId && !canChangeMode
    ? (project.coordinator_lock_reason?.replace(/[。；;.\s]+$/u, '') || '当前有进行中的协作，暂不能切换模式')
    : null;

  const scopeKey = `${project.project_id}:${project.conversation_id ?? 'default'}`;
  const previousScopeRef = useRef(scopeKey);
  useEffect(() => {
    if (previousScopeRef.current === scopeKey) return;
    previousScopeRef.current = scopeKey;
    if (!locked) {
      setOpen(false);
      setPendingCheckMode(null);
      setSavingMode(null);
      setOptimisticMode(null);
      setWarning(null);
      setProfileErrors({});
      command.clear();
    }
  }, [scopeKey, locked]);

  useEffect(() => {
    if (optimisticMode && activeMode === optimisticMode && !command.busy) {
      setOptimisticMode(null);
    }
  }, [activeMode, optimisticMode, command.busy]);

  const participatingSignature = useMemo(
    () => JSON.stringify([
      scopeKey,
      participating.map(id => [id, instanceVersionKey(instancesById.get(id))]),
    ]),
    [scopeKey, participating, instancesById],
  );

  // Silently backfill only instances without a valid cached profile (or all participating instances on manual refresh).
  useEffect(() => {
    if (!open || !coordinatorId || !connected || !canChangeMode || participating.length === 0) {
      setRefreshing(false);
      return;
    }
    const force = refreshNonce > lastManualRefreshRef.current;
    if (force) lastManualRefreshRef.current = refreshNonce;

    const targetEntries = participating
      .map(id => ({ id, versionKey: instanceVersionKey(instancesById.get(id)) }))
      .filter(({ id, versionKey }) => force || !readCachedProfile(apiRef.current, project.project_id, id, versionKey));

    if (targetEntries.length === 0) {
      setRefreshing(false);
      return;
    }

    let live = true;
    setRefreshing(true);
    void Promise.all(
      targetEntries.map(
        async ({ id, versionKey }): Promise<
          { ok: true; id: string; versionKey: string; value: NativeProfileState } | { ok: false; id: string; error: string }
        > => {
          try {
            const value = await apiRef.current.nativeProfile(project.project_id, id);
            return { ok: true, id, versionKey, value };
          } catch (error) {
            const failure = asApiError(error);
            if (failure.status === 401 || failure.status === 403) failureRef.current?.(failure);
            return { ok: false, id, error: errorDetail(error) || failure.message };
          }
        },
      ),
    ).then(results => {
      if (!live) return;
      let cacheUpdated = false;
      setProfileErrors(current => {
        const next = { ...current };
        let changed = false;
        for (const item of results) {
          if (item.ok) {
            writeCachedProfile(apiRef.current, project.project_id, item.id, item.versionKey, item.value);
            cacheUpdated = true;
            if (item.id in next) {
              delete next[item.id];
              changed = true;
            }
          } else if (next[item.id] !== item.error) {
            next[item.id] = item.error;
            changed = true;
          }
        }
        return changed ? next : current;
      });
      if (cacheUpdated) setProfileRevision(v => v + 1);
      setRefreshing(false);
    });

    return () => { live = false; };
  }, [open, coordinatorId, connected, canChangeMode, participatingSignature, refreshNonce, project.project_id]);

  useEffect(() => {
    if (!command.busy) setSavingMode(null);
  }, [command.busy]);

  const resolvedCapabilities = useMemo(() => {
    void profileRevision;
    const map: Record<string, ResolvedCapability | null> = {};
    for (const id of participating) {
      const inst = instancesById.get(id);
      const cached = readCachedProfile(api, project.project_id, id, instanceVersionKey(inst));
      if (cached) {
        map[id] = { source: 'cache', configured: cached.configured, capabilities: cached.capabilities };
      } else {
        map[id] = resolveSnapshotCapability(inst, runtimeOptions);
      }
    }
    return map;
  }, [api, instancesById, participating, profileRevision, project.project_id, runtimeOptions]);

  const evaluateMode = useCallback((nextMode: 'automatic' | 'fine'): ModeEvaluation => {
    const failedIds = participating.filter(id => !resolvedCapabilities[id] && Boolean(profileErrors[id]));
    if (failedIds.length > 0) {
      return {
        ok: false,
        kind: 'error',
        message: '核对 Agent 能力失败，请重试。',
        detail: profileErrors[failedIds[0]],
        retryable: true,
      };
    }

    const unconfigured = participating.filter(id => {
      const entry = resolvedCapabilities[id];
      return entry !== null && !entry.configured;
    });
    if (unconfigured.length > 0) {
      const names = unconfigured.map(id => instanceName(instances, id)).join('、');
      return { ok: false, kind: 'unconfigured', message: `${names} 尚未确认配置来源。` };
    }

    const unsupported = participating.filter(id => {
      const entry = resolvedCapabilities[id];
      return entry !== null && entry.capabilities[nextMode] !== true;
    });
    if (unsupported.length > 0) {
      const names = unsupported.map(id => instanceName(instances, id)).join('、');
      const detail = unsupported.length === 1 ? resolvedCapabilities[unsupported[0]]?.capabilities.reason : null;
      return {
        ok: false,
        kind: 'unsupported',
        message: `${names} 当前配置不支持${modeLabel(nextMode)}。`,
        detail: detail || undefined,
      };
    }

    const unresolved = participating.some(id => resolvedCapabilities[id] === null);
    if (unresolved) {
      return { ok: false, kind: 'pending' };
    }

    return { ok: true };
  }, [instances, participating, profileErrors, resolvedCapabilities]);

  const fineApprovalNote = participating
    .map(id => ({ id, reason: resolvedCapabilities[id]?.capabilities.reason }))
    .find(item => item.reason?.includes('该 Agent 的工具调用不会逐项确认。'));

  const commitMode = useCallback((nextMode: 'automatic' | 'fine') => {
    if (!coordinatorId || !canChangeMode || !connected || command.locked || command.conflict) return;
    const evaluation = evaluateMode(nextMode);
    if (!evaluation.ok) {
      if (evaluation.kind === 'pending') {
        setWarning(null);
        setPendingCheckMode(nextMode);
        if (!refreshing) setRefreshNonce(value => value + 1);
        return;
      }
      setWarning({
        message: evaluation.message,
        detail: evaluation.detail,
        retryable: evaluation.retryable,
      });
      return;
    }

    setWarning(null);
    setOptimisticMode(nextMode);
    setSavingMode(nextMode);
    setPendingCheckMode(null);
    setOpen(false);
    const body = {
      command_id: newId('command'),
      expected_version: project.version,
      instance_id: coordinatorId,
      executor_ids: [...project.executor_ids],
      mode: nextMode,
    };
    command.execute(
      () => retryOnceOnProjectConflict(
        apiRef.current,
        project.project_id,
        () => apiRef.current.selectCoordinator(project.project_id, body),
        fresh => {
          if (
            fresh.coordinator?.instance_id !== coordinatorId
            || !fresh.available_actions.includes('select_coordinator')
          ) {
            return null;
          }
          return () => apiRef.current.selectCoordinator(project.project_id, {
            command_id: newId('command'),
            expected_version: fresh.version,
            instance_id: coordinatorId,
            executor_ids: [...fresh.executor_ids],
            mode: nextMode,
          });
        },
        onUpdated,
      ),
      next => {
        setSavingMode(null);
        setPendingCheckMode(null);
        setOptimisticMode(null);
        setWarning(null);
        onUpdated(next);
      },
    );
  }, [apiRef, canChangeMode, command, connected, coordinatorId, evaluateMode, onUpdated, project.executor_ids, project.project_id, project.version, refreshing]);

  useEffect(() => {
    if (!open || !pendingCheckMode || refreshing) return;
    const target = pendingCheckMode;
    setPendingCheckMode(null);
    commitMode(target);
  }, [open, pendingCheckMode, refreshing, commitMode]);

  function closePopover() {
    if (locked) return;
    setOpen(false);
    setPendingCheckMode(null);
    setWarning(null);
    command.clear();
  }

  function openTeamMode() {
    if (locked) return;
    setOpen(false);
    setPendingCheckMode(null);
    setWarning(null);
    command.clear();
    onOpenTeamMode();
  }

  function togglePopover() {
    if (disabled) return;
    if (open) {
      closePopover();
    } else {
      setWarning(null);
      setPendingCheckMode(null);
      command.clear();
      setOpen(true);
    }
  }

  function choose(nextMode: 'automatic' | 'fine') {
    if (locked || pendingCheckMode) return;
    if (nextMode === displayedMode) {
      closePopover();
      return;
    }
    if (!coordinatorId) {
      if (onQuickModeChange) {
        setWarning(null);
        setOpen(false);
        onQuickModeChange(nextMode);
        return;
      }
      setWarning({
        message: nextMode === 'fine'
          ? '精细模式需先在团队设置中选定主控并核对配置。'
          : '请先在团队设置中选定主控。',
      });
      return;
    }
    if (!canChangeMode) {
      setWarning({ message: lockReason ?? '当前有进行中的协作，暂不能切换模式。' });
      return;
    }
    if (!connected) {
      setWarning({ message: '连接已断开，重连后可切换模式。' });
      return;
    }
    if (command.conflict) return;
    commitMode(nextMode);
  }

  function refreshProfiles() {
    if (locked || !connected || refreshing) return;
    setWarning(null);
    setProfileErrors({});
    setRefreshNonce(value => value + 1);
  }

  function retryCheck(targetMode: 'automatic' | 'fine') {
    if (locked || !connected) return;
    setWarning(null);
    setProfileErrors({});
    setRefreshNonce(value => value + 1);
    setPendingCheckMode(targetMode);
  }

  async function reviewProject() {
    const latest = await apiRef.current.project(project.project_id);
    onUpdated(latest);
    setWarning(null);
    setProfileErrors({});
    setRefreshNonce(value => value + 1);
  }

  function handleMenuKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const items = Array.from(listRef.current?.querySelectorAll<HTMLElement>('[role="menuitemradio"]') ?? []);
    const index = items.indexOf(event.target as HTMLElement);
    if (index < 0 || !items.length) return;
    event.preventDefault();
    const next = event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? items.length - 1
        : (index + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
    items[next].focus();
  }

  const alternateMode: 'automatic' | 'fine' = displayedMode === 'fine' ? 'automatic' : 'fine';

  return <>
    <button
      ref={triggerRef}
      type="button"
      className="composer-mode composer-tray-btn"
      data-mode={displayedMode}
      data-saving={savingMode ? 'true' : undefined}
      aria-haspopup="dialog"
      aria-expanded={open}
      aria-label={`协作模式：${modeLabel(displayedMode)}`}
      title={`协作模式：${modeLabel(displayedMode)}`}
      disabled={disabled}
      onClick={togglePopover}
    >
      {displayedMode === 'fine' ? <ShieldCheck size={12} aria-hidden="true"/> : <Shield size={12} aria-hidden="true"/>}
      <span className="composer-mode-label">{displayedMode === 'fine' ? '精细' : '自动'}</span>
      <ChevronDown size={12} className="composer-mode-chevron" aria-hidden="true"/>
    </button>
    {open && (() => {
      const dialog = (
      <Modal
        anchor={triggerRef.current}
        className="choice-popover mode-popover"
        title="协作模式"
        onClose={closePopover}
        closeDisabled={locked}
      >
        <div
          ref={listRef}
          role="menu"
          aria-label="协作模式"
          className="mode-popover-list"
          onKeyDown={handleMenuKeyDown}
        >
          {MODE_OPTIONS.map(option => {
            const checked = displayedMode === option.value;
            const busyHere = savingMode === option.value || pendingCheckMode === option.value;
            const optionBlocked = !checked && (locked || !!pendingCheckMode || (!!coordinatorId && (!connected || !canChangeMode || command.conflict)));
            const optionEval = !checked && coordinatorId && canChangeMode ? evaluateMode(option.value) : null;
            const optionBadge = optionEval && !optionEval.ok
              ? (optionEval.kind === 'unsupported' ? '暂不支持' : optionEval.kind === 'unconfigured' ? '待核对' : null)
              : null;
            const subtitle = option.value === 'fine' && fineApprovalNote
              ? `${option.subtitle}；${instanceName(instances, fineApprovalNote.id)}：该 Agent 的工具调用不会逐项确认。`
              : option.subtitle;
            return (
              <button
                key={option.value}
                type="button"
                role="menuitemradio"
                data-autofocus={checked || undefined}
                data-mode={option.value}
                aria-checked={checked}
                aria-disabled={optionBlocked || undefined}
                aria-busy={busyHere || undefined}
                className={['choice-popover-option', 'mode-popover-option', checked && 'selected'].filter(Boolean).join(' ')}
                onClick={() => choose(option.value)}
              >
                <span className="mode-popover-icon" aria-hidden="true">
                  {option.value === 'fine' ? <ShieldCheck size={16}/> : <Shield size={16}/>}
                </span>
                <span className="choice-popover-text mode-popover-text">
                  <span className="mode-popover-title-row">
                    <strong>{option.title}</strong>
                    {optionBadge && <span className="mode-popover-badge">{optionBadge}</span>}
                  </span>
                  <span>{subtitle}</span>
                </span>
                {busyHere
                  ? <LoaderCircle size={16} className="spin choice-popover-mark mode-popover-mark" aria-hidden="true"/>
                  : checked
                    ? <Check size={16} className="choice-popover-mark mode-popover-mark" aria-hidden="true"/>
                    : null}
              </button>
            );
          })}
        </div>
        <div className="choice-popover-status" aria-live="polite">
          {pendingCheckMode && (
            <p className="choice-popover-line" role="status">
              <LoaderCircle size={14} className="spin" aria-hidden/>
              <span>正在核对模式能力…</span>
            </p>
          )}
          {lockReason && !warning && (
            <p className="choice-popover-line warning">
              <Lock size={14} aria-hidden/>
              <span>{lockReason}。</span>
              <IconButton
                size="xs"
                label="核对配置"
                title="核对配置"
                icon={<Settings2 size={13} strokeWidth={1.75} aria-hidden="true"/>}
                disabled={locked}
                onClick={openTeamMode}
              />
            </p>
          )}
          {warning && (
            <p className="choice-popover-line warning" role="alert">
              <TriangleAlert size={14} aria-hidden/>
              <span>{warning.message}</span>
              {warning.retryable && (
                <IconButton
                  size="xs"
                  label="重新核对"
                  title="重新核对"
                  icon={<RefreshCw size={13} strokeWidth={1.75} className={refreshing ? 'spin' : undefined} aria-hidden="true"/>}
                  disabled={!connected || locked}
                  onClick={() => retryCheck(alternateMode)}
                />
              )}
              <IconButton
                size="xs"
                label="核对配置"
                title="核对配置"
                icon={<Settings2 size={13} strokeWidth={1.75} aria-hidden="true"/>}
                disabled={locked}
                onClick={openTeamMode}
              />
            </p>
          )}
          {warning?.detail && <ErrorDetail text={warning.detail} summary={warning.message}/>}
          <CommandNotice command={command} connected={connected} onReview={reviewProject}/>
        </div>
        <footer className="choice-popover-footer mode-popover-footer">
          <button
            type="button"
            className="choice-popover-link"
            onClick={openTeamMode}
            disabled={locked}
          >
            <Settings2 size={14} aria-hidden/>
            <span>团队与规则</span>
          </button>
          {coordinatorId && canChangeMode && (
            <button
              type="button"
              className="mode-popover-refresh"
              aria-label={refreshing ? '正在刷新模式能力' : '刷新模式能力'}
              title="重新核对模式能力"
              disabled={!connected || locked || refreshing}
              onClick={refreshProfiles}
            >
              <RefreshCw size={13} strokeWidth={1.75} className={refreshing ? 'spin' : undefined} aria-hidden="true"/>
            </button>
          )}
        </footer>
      </Modal>
      );
      return typeof document !== 'undefined' ? createPortal(dialog, document.body) : dialog;
    })()}
  </>;
}
