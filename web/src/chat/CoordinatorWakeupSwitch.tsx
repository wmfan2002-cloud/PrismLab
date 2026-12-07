import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { LoaderCircle, UserCheck, Zap } from 'lucide-react';
import { newId, type ApiClient, type ApiError } from '../api';
import { Hint, publishToast } from '../ui';
import { useCommand, useLatest } from './useCommand';
import type { CoordinatorWakeupMode, ProjectSnapshot } from './types';

export type CoordinatorWakeupSwitchProps = {
  api: ApiClient;
  project: ProjectSnapshot;
  connected?: boolean;
  disabled?: boolean;
  onUpdated: (project: ProjectSnapshot) => void;
  onFailure?: (error: ApiError) => void;
};

type WakeupOption = {
  mode: CoordinatorWakeupMode;
  label: string;
  ariaLabel: string;
  hint: string;
  toast: string;
};

const WAKEUP_OPTIONS: readonly WakeupOption[] = [
  {
    mode: 'auto',
    label: '自动回流',
    ariaLabel: '自动回流唤醒主控',
    hint: '自动回流：执行者正常完成或提问时自动唤醒主控；人工结束默认静默',
    toast: '已切换为「自动回流」：执行者正常返回将自动唤醒主控',
  },
  {
    mode: 'confirm',
    label: '先询问',
    ariaLabel: '主控自动唤醒前先询问',
    hint: '唤起前询问：执行者返回后先在输入框上方请你确认，再向主控发请求',
    toast: '已切换为「先询问」：主控自动唤醒前会先请你确认',
  },
];

/**
 * Compact dual-icon segmented pill placed alongside the collaboration mode control in the composer bar.
 * Lets the user switch between automatic coordinator return delivery (`auto`) and ask-before-wakeup (`confirm`)
 * in a single click, with graceful responsive label collapse on narrow viewports.
 */
export default function CoordinatorWakeupSwitch({
  api,
  project,
  connected = true,
  disabled = false,
  onUpdated,
  onFailure,
}: CoordinatorWakeupSwitchProps) {
  const apiRef = useLatest(api);
  const failureRef = useLatest(onFailure);
  const autoRef = useRef<HTMLButtonElement>(null);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const [optimisticMode, setOptimisticMode] = useState<CoordinatorWakeupMode | null>(null);
  const [savingMode, setSavingMode] = useState<CoordinatorWakeupMode | null>(null);

  const serverMode: CoordinatorWakeupMode = project.coordinator_wakeup_mode ?? 'auto';
  const pendingCount = project.pending_coordinator_wakeup?.count ?? 0;

  const command = useCommand(error => {
    setOptimisticMode(null);
    setSavingMode(null);
    failureRef.current?.(error);
  });

  const scopeKey = `${project.project_id}:${project.conversation_id ?? 'default'}`;
  const prevScopeRef = useRef(scopeKey);
  useEffect(() => {
    if (prevScopeRef.current === scopeKey) return;
    prevScopeRef.current = scopeKey;
    setOptimisticMode(null);
    setSavingMode(null);
    command.clear();
  }, [scopeKey]);

  useEffect(() => {
    if (optimisticMode && serverMode === optimisticMode && !command.busy) {
      setOptimisticMode(null);
      setSavingMode(null);
    }
  }, [serverMode, optimisticMode, command.busy]);

  const activeMode: CoordinatorWakeupMode = optimisticMode ?? serverMode;
  const blocked = disabled || !connected || command.locked;

  function choose(option: WakeupOption) {
    if (blocked || activeMode === option.mode) return;
    setOptimisticMode(option.mode);
    setSavingMode(option.mode);
    const body = {
      action: 'set_mode' as const,
      command_id: newId('wakeup-mode'),
      mode: option.mode,
    };
    command.execute(
      () => apiRef.current.coordinatorWakeup(project.project_id, body),
      next => {
        setSavingMode(null);
        onUpdated(next);
        publishToast({
          id: 'coordinator-wakeup-mode',
          message: option.toast,
          tone: 'info',
          durationMs: 2400,
        });
      },
    );
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (blocked) return;
    if (event.key === 'ArrowRight' || event.key === 'End') {
      event.preventDefault();
      confirmRef.current?.focus();
      choose(WAKEUP_OPTIONS[1]);
    } else if (event.key === 'ArrowLeft' || event.key === 'Home') {
      event.preventDefault();
      autoRef.current?.focus();
      choose(WAKEUP_OPTIONS[0]);
    }
  }

  return (
    <div
      className="composer-wakeup-switch"
      role="radiogroup"
      aria-label="主控自动唤醒方式"
      data-mode={activeMode}
      data-pending={pendingCount > 0 ? 'true' : undefined}
      onKeyDown={handleKeyDown}
    >
      {WAKEUP_OPTIONS.map((option, index) => {
        const selected = activeMode === option.mode;
        const busyHere = savingMode === option.mode && command.busy;
        const showPendingDot = option.mode === 'confirm' && pendingCount > 0;
        const ref = index === 0 ? autoRef : confirmRef;
        return (
          <Hint key={option.mode} label={option.hint}>
            <button
              ref={ref}
              type="button"
              role="radio"
              tabIndex={selected ? 0 : -1}
              aria-checked={selected}
              aria-label={option.ariaLabel}
              aria-busy={busyHere || undefined}
              className={`composer-wakeup-option${selected ? ' is-active' : ''}`}
              data-wakeup-mode={option.mode}
              disabled={blocked}
              onClick={() => choose(option)}
            >
              <span className="composer-wakeup-icon" aria-hidden="true">
                {busyHere ? (
                  <LoaderCircle size={13} strokeWidth={1.9} className="spin"/>
                ) : option.mode === 'auto' ? (
                  <Zap size={13} strokeWidth={1.9}/>
                ) : (
                  <UserCheck size={13} strokeWidth={1.9}/>
                )}
                {showPendingDot && <span className="composer-wakeup-dot"/>}
              </span>
              <span className="composer-wakeup-label">{option.label}</span>
            </button>
          </Hint>
        );
      })}
    </div>
  );
}
