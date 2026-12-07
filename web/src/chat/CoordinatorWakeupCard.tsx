import { useState } from 'react';
import { BellOff, SendHorizontal, UserCheck, Zap } from 'lucide-react';
import { newId, type ApiClient, type ApiError } from '../api';
import { Button, StatusChip, publishToast, type ChipTone } from '../ui';
import AgentAvatar from './AgentAvatar';
import { instanceName } from './labels';
import { useCommand, useLatest } from './useCommand';
import type { AgentInstance, PendingCoordinatorWakeup, PendingCoordinatorWakeupItem, ProjectSnapshot } from './types';

export type CoordinatorWakeupCardProps = {
  api: ApiClient;
  project: ProjectSnapshot;
  pending: PendingCoordinatorWakeup;
  instances: AgentInstance[];
  connected?: boolean;
  disabled?: boolean;
  onUpdated: (project: ProjectSnapshot) => void;
  onFailure?: (error: ApiError) => void;
};

function kindChip(kind: string): { label: string; tone: ChipTone } {
  switch (kind) {
    case 'submitted':
      return { label: '已提交', tone: 'green' };
    case 'blocked':
      return { label: '待补充', tone: 'amber' };
    case 'failed':
      return { label: '执行失败', tone: 'red' };
    case 'interrupted':
      return { label: '已中断', tone: 'amber' };
    case 'exited':
      return { label: '已退出', tone: 'neutral' };
    case 'question':
      return { label: '待答复', tone: 'blue' };
    default:
      return { label: '新回流', tone: 'neutral' };
  }
}

function itemLabel(item: PendingCoordinatorWakeupItem, instances: AgentInstance[]): { name: string; runtime?: string } {
  if (!item.instance_id) {
    return { name: '协作状态' };
  }
  const inst = instances.find(candidate => candidate.instance_id === item.instance_id);
  return {
    name: instanceName(instances, item.instance_id),
    runtime: inst?.runtime,
  };
}

/**
 * Non-blocking confirmation card docked above the chat composer when `coordinator_wakeup_mode === 'confirm'`
 * and one or more automatic executor/system returns await user confirmation before sending a coordinator API request.
 */
export default function CoordinatorWakeupCard({
  api,
  project,
  pending,
  instances,
  connected = true,
  disabled = false,
  onUpdated,
  onFailure,
}: CoordinatorWakeupCardProps) {
  const apiRef = useLatest(api);
  const failureRef = useLatest(onFailure);
  const [activeAction, setActiveAction] = useState<'send' | 'dismiss' | 'auto' | null>(null);

  const command = useCommand(error => {
    setActiveAction(null);
    failureRef.current?.(error);
  });

  const locked = disabled || !connected || command.locked;

  function runAction(action: 'send' | 'dismiss' | 'auto') {
    if (locked) return;
    setActiveAction(action);
    const body = action === 'auto'
      ? { action: 'set_mode' as const, command_id: newId('wakeup-auto'), mode: 'auto' as const }
      : action === 'send'
        ? { action: 'send' as const, command_id: newId('wakeup-send'), up_to_sequence: pending.max_sequence }
        : { action: 'dismiss' as const, command_id: newId('wakeup-dismiss'), up_to_sequence: pending.max_sequence };

    command.execute(
      () => apiRef.current.coordinatorWakeup(project.project_id, body),
      next => {
        setActiveAction(null);
        onUpdated(next);
        if (action === 'dismiss') {
          publishToast({
            id: 'coordinator-wakeup-dismissed',
            message: '已暂缓唤醒主控，回流记录保留在历史中',
            tone: 'info',
            durationMs: 2400,
          });
        } else if (action === 'auto') {
          publishToast({
            id: 'coordinator-wakeup-mode',
            message: '已切回「自动回流」，当前待处理回流将自动送达主控',
            tone: 'info',
            durationMs: 2600,
          });
        }
      },
    );
  }

  return (
    <section
      className="wakeup-confirm-card"
      aria-label="主控待确认唤醒"
      role="region"
    >
      <header className="wakeup-confirm-head">
        <div className="wakeup-confirm-lead">
          <span className="wakeup-confirm-emblem" aria-hidden="true">
            <UserCheck size={13} strokeWidth={1.9}/>
          </span>
          <strong className="wakeup-confirm-title">待确认唤醒主控</strong>
          <span className="wakeup-confirm-count tabular-nums">{pending.count} 条回流</span>
        </div>
        <button
          type="button"
          className="wakeup-confirm-switch-auto"
          disabled={locked}
          title="切回自动回流并立即送达主控"
          onClick={() => runAction('auto')}
        >
          <Zap size={12} strokeWidth={1.9} aria-hidden="true"/>
          <span>切回自动</span>
        </button>
      </header>
      <ul className="wakeup-confirm-list">
        {pending.items.map(item => {
          const who = itemLabel(item, instances);
          const chip = kindChip(item.kind);
          return (
            <li key={item.message_id} className="wakeup-confirm-row">
              <span className="wakeup-confirm-who">
                {who.runtime && <AgentAvatar runtime={who.runtime} className="wakeup-confirm-avatar"/>}
                <span className="wakeup-confirm-name">{who.name}</span>
              </span>
              <span className="wakeup-confirm-chip">
                <StatusChip tone={chip.tone}>{chip.label}</StatusChip>
              </span>
              <span className="wakeup-confirm-summary" title={item.summary}>{item.summary}</span>
            </li>
          );
        })}
      </ul>
      <footer className="wakeup-confirm-actions">
        <span className="wakeup-confirm-note">确认后才会向主控发起新的 API 请求</span>
        <div className="wakeup-confirm-buttons">
          <Button
            size="sm"
            variant="quiet"
            icon={<BellOff size={13} strokeWidth={1.8} aria-hidden="true"/>}
            busy={command.busy && activeAction === 'dismiss'}
            disabled={locked}
            title="保留记录在历史中，本次不向主控发起请求"
            onClick={() => runAction('dismiss')}
          >
            暂不唤醒
          </Button>
          <Button
            size="sm"
            variant="primary"
            icon={<SendHorizontal size={13} strokeWidth={1.8} aria-hidden="true"/>}
            busy={command.busy && activeAction === 'send'}
            disabled={locked}
            onClick={() => runAction('send')}
          >
            发送给主控
          </Button>
        </div>
      </footer>
    </section>
  );
}
