import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Check, ChevronDown, Clock, History, Pause, Plus, Square, X } from 'lucide-react';
import AgentAvatar from './AgentAvatar';
import ModelBrandIcon from './ModelBrandIcon';
import { Button, Field, StatusChip, Tag } from '../ui';
import type { Run, TaskDetail } from '../api';
import { instanceName, distinctRuntimeLabel } from './labels';
import { modelDefault } from './runtimeModel';
import { runName, taskName } from './taskPresentation';
import type { AgentInstance, WorkerCard } from './types';
import type { WorkerState } from './workerState';

export type WorkerSwitcherDot = 'running' | 'queued' | 'waiting' | 'failed' | 'completed' | 'idle';

export type WorkerHeaderBarProps = {
  worker: WorkerCard;
  workers?: readonly WorkerCard[];
  allWorkers?: readonly WorkerCard[];
  detail: TaskDetail | null;
  instances: AgentInstance[];
  instance: AgentInstance | undefined;
  instanceId: string | null;
  selectedRunId: string | null;
  run: Run | undefined;
  isLatest: boolean;
  latestRunId: string | null;
  headerDotStatus: WorkerSwitcherDot;
  currentState: WorkerState | null;
  startup: boolean;
  elapsedLabel: string | null;
  modelLabel: string | null;
  canChooseModel: boolean;
  onChooseModel: (anchor: HTMLElement | null) => void;
  conversationPausedAffected: boolean;
  onReturnToMainChat: () => void;
  canStop: boolean;
  composerHasStop?: boolean;
  onStop: () => void;
  stopDisabled: boolean;
  hasRecovery: boolean;
  onOpenRecovery: () => void;
  onManageTask?: () => void;
  onSelectWorker?: (worker: WorkerCard) => void;
  onCloseWorkerTab?: (taskId: string) => void;
  onCloseCompletedWorkerTabs?: () => void;
  onSelectRun: (runId: string) => void;
  hasRunDraft: (runId: string) => boolean;
  runSelectHint?: string;
  switcherStatus: (card: WorkerCard) => { dot: WorkerSwitcherDot; label: string };
  pending: boolean;
  connected: boolean;
  quickActions?: ReactNode;
};

const STATUS_SORT_RANK: Record<WorkerSwitcherDot, number> = {
  running: 0,
  waiting: 1,
  queued: 2,
  idle: 3,
  failed: 4,
  completed: 5,
};

/**
 * Thread-like header for an executor detail view (inspired by t3code child thread header):
 * - Closeable & pickable sibling worker tab strip (open only the workers you want, close any tab,
 *   or pick/re-open any conversation worker from the `+` popover)
 * - Focused left-aligned worker identity (avatar + live dot, name, status chip, live elapsed, model)
 * - Direct executor-scoped controls (run switcher, stop, recovery, task history)
 */
export default function WorkerHeaderBar({
  worker,
  workers,
  allWorkers,
  detail,
  instances,
  instance,
  instanceId,
  selectedRunId,
  run,
  isLatest,
  latestRunId,
  headerDotStatus,
  currentState,
  startup,
  elapsedLabel,
  modelLabel,
  canChooseModel,
  onChooseModel,
  conversationPausedAffected,
  onReturnToMainChat,
  canStop,
  composerHasStop = false,
  onStop,
  stopDisabled,
  hasRecovery,
  onOpenRecovery,
  onManageTask,
  onSelectWorker,
  onCloseWorkerTab,
  onCloseCompletedWorkerTabs,
  onSelectRun,
  hasRunDraft,
  runSelectHint,
  switcherStatus,
  pending,
  connected,
  quickActions,
}: WorkerHeaderBarProps) {
  const [pickerOpen, setPickerOpen] = useState(false);
  const pickerWrapRef = useRef<HTMLDivElement>(null);

  const openTabs = useMemo(() => {
    const base = workers && workers.length > 0 ? [...workers] : [worker];
    if (!base.some(item => item.task_id === worker.task_id)) {
      base.push(worker);
    }
    return base;
  }, [workers, worker]);

  const roster = useMemo(() => {
    const source = allWorkers && allWorkers.length > 0 ? allWorkers : openTabs;
    const seen = new Set<string>();
    const combined: WorkerCard[] = [];
    for (const item of source) {
      if (seen.has(item.task_id)) continue;
      seen.add(item.task_id);
      combined.push(item);
    }
    if (!seen.has(worker.task_id)) combined.push(worker);
    return combined;
  }, [allWorkers, openTabs, worker]);

  const openTabIds = useMemo(() => new Set(openTabs.map(item => item.task_id)), [openTabs]);
  const hiddenCount = useMemo(
    () => roster.filter(item => !openTabIds.has(item.task_id)).length,
    [roster, openTabIds],
  );
  const completedOpenCount = useMemo(
    () => openTabs.filter(item => {
      const dot = switcherStatus(item).dot;
      return dot === 'completed' || dot === 'failed';
    }).length,
    [openTabs, switcherStatus],
  );
  const sortedRoster = useMemo(
    () => [...roster].sort((left, right) => {
      const leftRank = STATUS_SORT_RANK[switcherStatus(left).dot];
      const rightRank = STATUS_SORT_RANK[switcherStatus(right).dot];
      return leftRank - rightRank;
    }),
    [roster, switcherStatus],
  );

  const showSwitcherBar = Boolean(
    onSelectWorker && (onCloseWorkerTab ? openTabs.length > 0 : openTabs.length > 1 || roster.length > 1),
  );
  const showPicker = Boolean(onSelectWorker && (roster.length > 1 || hiddenCount > 0 || completedOpenCount > 0));

  useEffect(() => {
    if (!pickerOpen) return;
    function handlePointerDown(event: PointerEvent) {
      const target = event.target;
      if (target instanceof Node && pickerWrapRef.current?.contains(target)) return;
      setPickerOpen(false);
    }
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      setPickerOpen(false);
    }
    document.addEventListener('pointerdown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [pickerOpen]);

  useEffect(() => {
    setPickerOpen(false);
  }, [worker.task_id]);

  const runtimeLabelText = instance ? distinctRuntimeLabel(instance) : undefined;
  const resolvedModelId = modelLabel?.trim() || instance?.configured_model?.trim() || null;
  const displayModel = modelLabel || modelDefault(instance?.runtime, instance?.configured_model);

  return (
    <>
      {showSwitcherBar && (
        <div className="worker-switcher-bar">
          <nav className="worker-switcher-strip" aria-label="切换协作子智能体">
            {openTabs.map(item => {
              const isCurrent = item.task_id === worker.task_id;
              const itemInstance = instances.find(entry => entry.instance_id === item.instance_id);
              const itemLabel = taskName(item);
              const actorLabel = item.label || instanceName(instances, item.instance_id, '执行者');
              const { dot: dotStatus, label: statusLabel } = switcherStatus(item);
              const switcherName = `${itemLabel} · ${actorLabel} · ${statusLabel}`;
              const blocked = pending && !isCurrent;
              return (
                <div
                  key={item.task_id}
                  className="worker-switcher-tab"
                  data-current={isCurrent ? 'true' : undefined}
                  data-status={dotStatus}
                >
                  <button
                    type="button"
                    className="worker-switcher-pill"
                    data-status={dotStatus}
                    aria-current={isCurrent ? 'true' : undefined}
                    aria-label={switcherName}
                    disabled={blocked}
                    title={blocked ? '当前运行有未完成的提交或编辑，请先处理后再切换' : switcherName}
                    onClick={() => { if (!isCurrent && !pending) onSelectWorker!(item); }}
                  >
                    <span className="worker-switcher-avatar-wrap" data-status={dotStatus} aria-hidden="true">
                      <AgentAvatar runtime={itemInstance?.runtime} className="worker-switcher-avatar"/>
                      <span className="worker-switcher-dot"/>
                    </span>
                    <span className="worker-switcher-title">{itemLabel}</span>
                  </button>
                  {onCloseWorkerTab && (
                    <button
                      type="button"
                      className="worker-switcher-close"
                      aria-label={`关闭标签：${itemLabel}`}
                      title="关闭此标签（随时可重新打开）"
                      disabled={pending}
                      onClick={event => {
                        event.stopPropagation();
                        if (!pending) onCloseWorkerTab(item.task_id);
                      }}
                    >
                      <X size={11} strokeWidth={2} aria-hidden="true"/>
                    </button>
                  )}
                </div>
              );
            })}
          </nav>

          {showPicker && (
            <div className="worker-switcher-picker-wrap" ref={pickerWrapRef}>
              <button
                type="button"
                className="worker-switcher-add"
                aria-haspopup="menu"
                aria-expanded={pickerOpen}
                aria-label="选择或打开执行者"
                title={hiddenCount > 0 ? `查看全部执行者（另有 ${hiddenCount} 个未展开）` : '查看全部执行者'}
                disabled={pending}
                onClick={() => setPickerOpen(open => !open)}
              >
                <Plus size={13} strokeWidth={2.1} aria-hidden="true"/>
                {hiddenCount > 0 && <span className="worker-switcher-add-count">{hiddenCount}</span>}
              </button>

              {pickerOpen && (
                <div className="worker-switcher-menu" role="menu" aria-label="本对话全部执行者">
                  <div className="worker-switcher-menu-head">
                    <span>全部执行者 · {roster.length}</span>
                    {onCloseCompletedWorkerTabs && completedOpenCount > 0 && (
                      <button
                        type="button"
                        className="worker-switcher-menu-clear"
                        onClick={() => {
                          setPickerOpen(false);
                          onCloseCompletedWorkerTabs();
                        }}
                      >
                        关闭已结束
                      </button>
                    )}
                  </div>
                  <div className="worker-switcher-menu-list">
                    {sortedRoster.map(item => {
                      const isCurrent = item.task_id === worker.task_id;
                      const isOpen = openTabIds.has(item.task_id);
                      const itemInstance = instances.find(entry => entry.instance_id === item.instance_id);
                      const itemLabel = taskName(item);
                      const actorLabel = item.label || instanceName(instances, item.instance_id, '执行者');
                      const { dot: dotStatus, label: statusLabel } = switcherStatus(item);
                      return (
                        <button
                          key={item.task_id}
                          type="button"
                          role="menuitem"
                          className="worker-switcher-menu-item"
                          data-current={isCurrent ? 'true' : undefined}
                          data-open={isOpen ? 'true' : undefined}
                          data-status={dotStatus}
                          disabled={pending && !isCurrent}
                          onClick={() => {
                            setPickerOpen(false);
                            if (!pending) onSelectWorker!(item);
                          }}
                        >
                          <span className="worker-switcher-avatar-wrap" data-status={dotStatus} aria-hidden="true">
                            <AgentAvatar runtime={itemInstance?.runtime} className="worker-switcher-avatar"/>
                            <span className="worker-switcher-dot"/>
                          </span>
                          <span className="worker-switcher-menu-copy">
                            <span className="worker-switcher-menu-title">{itemLabel}</span>
                            <span className="worker-switcher-menu-sub">{actorLabel} · {statusLabel}</span>
                          </span>
                          <span className="worker-switcher-menu-end" aria-hidden="true">
                            {isCurrent ? (
                              <Check size={13} strokeWidth={2.2}/>
                            ) : isOpen ? (
                              <span className="worker-switcher-menu-tag">已打开</span>
                            ) : (
                              <Plus size={13} strokeWidth={2}/>
                            )}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      )}

      <div className="worker-detail-heading">
        <div className="worker-detail-heading-primary">
          <div className="worker-detail-identity">
            <span className="worker-detail-avatar-wrap" data-status={headerDotStatus} aria-hidden="true">
              <AgentAvatar runtime={instance?.runtime} className="worker-detail-avatar"/>
              <span className="worker-detail-status-dot"/>
            </span>
            <div className="worker-detail-identity-copy">
              <div className="worker-detail-title-row">
                <h3>{instanceName(instances, instanceId, '助手名称未载入')}</h3>
                {runtimeLabelText && <span className="worker-meta-runtime">{runtimeLabelText}</span>}
                {currentState && <StatusChip tone={currentState.tone}>{currentState.label}</StatusChip>}
                {startup && !currentState?.label.includes('启动失败') && <StatusChip tone="amber">启动失败</StatusChip>}
                {elapsedLabel && (
                  <span className="worker-meta-chip worker-meta-elapsed" title={`本次运行已持续 ${elapsedLabel}`}>
                    <Clock size={11} strokeWidth={1.8} aria-hidden="true"/>
                    {elapsedLabel}
                  </span>
                )}
              </div>
              <div className="worker-detail-meta">
                {canChooseModel ? (
                  <button
                    type="button"
                    className="worker-meta-chip worker-meta-model worker-meta-model-button"
                    disabled={!connected || pending}
                    title={`切换此执行者模型（当前：${displayModel}，下次运行/轮次生效）`}
                    aria-label={`切换模型：${displayModel}`}
                    onClick={event => onChooseModel(event.currentTarget)}
                  >
                    <ModelBrandIcon model={resolvedModelId} size={12}/>
                    <span className="worker-meta-model-label">{displayModel}</span>
                    <ChevronDown size={11} strokeWidth={1.8} aria-hidden="true"/>
                  </button>
                ) : modelLabel || instance?.configured_model?.trim() ? (
                  <span className="worker-meta-chip worker-meta-model" title={`模型：${displayModel}`}>
                    <ModelBrandIcon model={resolvedModelId} size={12} fallback="none"/>
                    {displayModel}
                  </span>
                ) : null}
                {selectedRunId && <Tag>{isLatest ? '最近运行' : '历史运行'}</Tag>}
              </div>
            </div>
          </div>

          <div className="worker-detail-quick-controls">
            {!!detail?.runs.length && (
              <Field
                label={<span className="sr-only">查看运行</span>}
                hint={runSelectHint}
                className="worker-run-select"
              >
                <select
                  value={selectedRunId ?? ''}
                  disabled={pending}
                  onChange={event => onSelectRun(event.target.value)}
                >
                  {selectedRunId && !run && <option value={selectedRunId}>所选运行记录未载入</option>}
                  {detail.runs.map(item => (
                    <option value={item.id} key={item.id}>
                      {runName(detail.runs, item.id, instances)}{hasRunDraft(item.id) ? ' · 有草稿' : ''}
                    </option>
                  ))}
                </select>
              </Field>
            )}
            <div className="worker-header-actions">
              {selectedRunId && !isLatest && latestRunId && (
                <Button size="sm" variant="quiet" disabled={pending} onClick={() => onSelectRun(latestRunId)}>
                  查看最近运行
                </Button>
              )}
              {quickActions}
              {canStop && !composerHasStop && (
                <Button
                  size="sm"
                  variant="danger-quiet"
                  icon={<Square size={12} fill="currentColor" strokeWidth={0}/>}
                  onClick={onStop}
                  disabled={stopDisabled}
                >
                  停止此运行
                </Button>
              )}
              {hasRecovery && (
                <Button size="sm" variant="secondary" onClick={onOpenRecovery} disabled={!connected || pending}>
                  核对此运行
                </Button>
              )}
              {onManageTask && (
                <Button
                  size="sm"
                  variant="quiet"
                  icon={<History size={13}/>}
                  onClick={onManageTask}
                  disabled={pending}
                >
                  任务历史
                </Button>
              )}
            </div>
          </div>
        </div>

        {conversationPausedAffected && (
          <div className="worker-conversation-pause-link" role="status">
            <Pause size={12} strokeWidth={1.8} aria-hidden="true"/>
            <span>所属对话已暂停，此执行者等待主对话恢复。</span>
            <button
              type="button"
              className="worker-pause-return-btn"
              disabled={pending}
              onClick={onReturnToMainChat}
            >
              回到主对话
            </button>
          </div>
        )}
      </div>
    </>
  );
}
