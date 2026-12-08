import { useEffect, useRef, useState } from 'react';
import {
  Check,
  ClipboardList,
  FileBadge,
  Hash,
  HelpCircle,
  PackageCheck,
  PlayCircle,
  ShieldCheck,
} from 'lucide-react';
import AgentAvatar, { agentBrand } from './AgentAvatar';
import { instanceRuntimeLabel } from './labels';
import { useTranscript } from './transcript/context';
import {
  formatShortContractId,
  runtimeFromAutoInstanceId,
  statusMeta,
  type LabContractKind,
  type LabStatusTone,
} from './labContractRefs';

export type LabContractChipProps = {
  kind: LabContractKind;
  id: string;
};

function truncateText(text: string, maxChars: number): string {
  const clean = text.replace(/\s+/g, ' ').trim();
  if (clean.length <= maxChars) return clean;
  return `${clean.slice(0, maxChars - 1)}…`;
}

function workerTone(status?: string): { label: string; tone: LabStatusTone } | null {
  if (!status) return null;
  const meta = statusMeta(status);
  return meta ?? null;
}

/**
 * Interactive macOS-native inline chip/hyperlink replacing opaque PrismLab
 * contract tokens (`task-call-turn-...`, `run-...`, `auto-dsh`, `approval-...`,
 * `question-...`, `状态：queued`) with real icons, readable labels, live status
 * dots, and one-click navigation into the matching task/run/approval panel.
 */
export default function LabContractChip({ kind, id }: LabContractChipProps) {
  const {
    instances,
    workers,
    onOpenTask,
    onOpenRun,
    onOpenApproval,
    onOpenQuestion,
  } = useTranscript();
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => () => {
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
  }, []);

  const copyId = () => {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(id).then(() => {
        setCopied(true);
        if (timerRef.current !== null) window.clearTimeout(timerRef.current);
        timerRef.current = window.setTimeout(() => setCopied(false), 1400);
      }).catch(() => undefined);
    }
  };

  if (kind === 'status') {
    const meta = statusMeta(id);
    if (!meta) return <code>{id}</code>;
    return (
      <span
        className="lab-contract-chip is-status"
        data-contract-kind="status"
        data-tone={meta.tone}
        title={`契约状态：${id}`}
      >
        <i className="lab-contract-dot" aria-hidden="true" />
        <span className="lab-contract-label">{meta.label}</span>
      </span>
    );
  }

  if (kind === 'instance') {
    const instance = instances.find(item => item.instance_id === id);
    const runtime = instance?.runtime ?? runtimeFromAutoInstanceId(id);
    const brand = runtime ? agentBrand(runtime) : null;
    const displayLabel = instance
      ? instance.label || instanceRuntimeLabel(instance)
      : (brand?.name ?? id);
    // If this instance currently owns an active/recent worker task, allow one-click jump.
    const latestWorker = [...workers].reverse().find(item => item.instance_id === id);
    const clickable = Boolean(latestWorker && onOpenTask);
    const modelPart = instance?.model || instance?.configured_model;
    const tooltip = [
      displayLabel,
      modelPart,
      id,
      clickable ? '点击查看该助手任务' : null,
    ].filter(Boolean).join(' · ');

    const body = (
      <>
        {runtime ? (
          <AgentAvatar runtime={runtime} className="lab-contract-avatar" />
        ) : (
          <Hash size={12} strokeWidth={1.8} className="lab-contract-icon" aria-hidden="true" />
        )}
        <span className="lab-contract-label">{displayLabel}</span>
      </>
    );

    if (clickable && latestWorker && onOpenTask) {
      return (
        <button
          type="button"
          className="lab-contract-chip is-instance is-interactive"
          data-contract-kind="instance"
          data-contract-id={id}
          title={tooltip}
          onClick={() => onOpenTask(latestWorker.task_id, latestWorker.run_id)}
        >
          {body}
        </button>
      );
    }
    return (
      <span
        className="lab-contract-chip is-instance is-static"
        data-contract-kind="instance"
        data-contract-id={id}
        title={tooltip}
      >
        {body}
      </span>
    );
  }

  if (kind === 'task') {
    const worker = workers.find(item => item.task_id === id);
    const shortId = formatShortContractId('task', id);
    const goalText = worker?.current_goal?.trim() || worker?.goal?.trim();
    const titleText = goalText ? truncateText(goalText, 44) : `任务 ${shortId}`;
    const status = workerTone(worker?.status);
    const clickable = Boolean(onOpenTask);
    const tooltip = [
      goalText ? `任务：${goalText}` : 'PrismLab 任务',
      status?.label,
      id,
      clickable ? '点击打开任务详情' : '点击复制任务 ID',
    ].filter(Boolean).join(' · ');

    return (
      <button
        type="button"
        className="lab-contract-chip is-task is-interactive"
        data-contract-kind="task"
        data-contract-id={id}
        data-tone={status?.tone ?? 'accent'}
        title={tooltip}
        onClick={() => {
          if (onOpenTask) onOpenTask(id, worker?.run_id);
          else copyId();
        }}
      >
        {copied ? (
          <Check size={12} strokeWidth={2} className="lab-contract-icon" aria-hidden="true" />
        ) : (
          <ClipboardList size={12} strokeWidth={1.8} className="lab-contract-icon" aria-hidden="true" />
        )}
        <span className="lab-contract-label">{titleText}</span>
        {status && <span className="lab-contract-badge" data-tone={status.tone}>{status.label}</span>}
        {!goalText && <span className="lab-contract-code">{shortId}</span>}
      </button>
    );
  }

  if (kind === 'run') {
    const worker = workers.find(item => item.run_id === id);
    const instance = worker
      ? instances.find(item => item.instance_id === worker.instance_id)
      : undefined;
    const shortId = formatShortContractId('run', id);
    const label = instance?.label
      ? `${instance.label} · 运行`
      : worker?.label
        ? `${worker.label} · 运行`
        : `运行 ${shortId}`;
    const status = workerTone(worker?.status);
    const clickable = Boolean(worker && (onOpenRun || onOpenTask));
    const tooltip = [
      worker?.current_goal || worker?.goal || 'PrismLab 运行实例',
      status?.label,
      id,
      clickable ? '点击打开运行详情' : '点击复制运行 ID',
    ].filter(Boolean).join(' · ');

    return (
      <button
        type="button"
        className="lab-contract-chip is-run is-interactive"
        data-contract-kind="run"
        data-contract-id={id}
        data-tone={status?.tone ?? 'accent'}
        title={tooltip}
        onClick={() => {
          if (worker && onOpenRun) onOpenRun(worker.task_id, id);
          else if (worker && onOpenTask) onOpenTask(worker.task_id, id);
          else copyId();
        }}
      >
        {copied ? (
          <Check size={12} strokeWidth={2} className="lab-contract-icon" aria-hidden="true" />
        ) : instance?.runtime ? (
          <AgentAvatar runtime={instance.runtime} className="lab-contract-avatar" />
        ) : (
          <PlayCircle size={12} strokeWidth={1.8} className="lab-contract-icon" aria-hidden="true" />
        )}
        <span className="lab-contract-label">{label}</span>
        {status && <span className="lab-contract-badge" data-tone={status.tone}>{status.label}</span>}
      </button>
    );
  }

  if (kind === 'approval') {
    const shortId = formatShortContractId('approval', id);
    return (
      <button
        type="button"
        className="lab-contract-chip is-approval is-interactive"
        data-contract-kind="approval"
        data-contract-id={id}
        title={`审批单 · ${id}${onOpenApproval ? ' · 点击查看审批' : ' · 点击复制 ID'}`}
        onClick={() => {
          if (onOpenApproval) onOpenApproval(id);
          else copyId();
        }}
      >
        {copied ? (
          <Check size={12} strokeWidth={2} className="lab-contract-icon" aria-hidden="true" />
        ) : (
          <ShieldCheck size={12} strokeWidth={1.8} className="lab-contract-icon" aria-hidden="true" />
        )}
        <span className="lab-contract-label">审批</span>
        <span className="lab-contract-code">{shortId}</span>
      </button>
    );
  }

  if (kind === 'question') {
    const shortId = formatShortContractId('question', id);
    return (
      <button
        type="button"
        className="lab-contract-chip is-question is-interactive"
        data-contract-kind="question"
        data-contract-id={id}
        title={`协作提问 · ${id}${onOpenQuestion ? ' · 点击查看提问' : ' · 点击复制 ID'}`}
        onClick={() => {
          if (onOpenQuestion) onOpenQuestion(id);
          else copyId();
        }}
      >
        {copied ? (
          <Check size={12} strokeWidth={2} className="lab-contract-icon" aria-hidden="true" />
        ) : (
          <HelpCircle size={12} strokeWidth={1.8} className="lab-contract-icon" aria-hidden="true" />
        )}
        <span className="lab-contract-label">提问</span>
        <span className="lab-contract-code">{shortId}</span>
      </button>
    );
  }

  const metaByKind: Record<'submission' | 'material' | 'call_turn', { label: string; Icon: typeof PackageCheck }> = {
    submission: { label: '提交记录', Icon: PackageCheck },
    material: { label: '项目材料', Icon: FileBadge },
    call_turn: { label: '调用记录', Icon: Hash },
  };
  const { label, Icon } = metaByKind[kind];
  const shortId = formatShortContractId(kind, id);
  return (
    <button
      type="button"
      className="lab-contract-chip is-record is-interactive"
      data-contract-kind={kind}
      data-contract-id={id}
      title={`${label} · ${id}（点击复制完整 ID）`}
      onClick={copyId}
    >
      {copied ? (
        <Check size={12} strokeWidth={2} className="lab-contract-icon" aria-hidden="true" />
      ) : (
        <Icon size={12} strokeWidth={1.8} className="lab-contract-icon" aria-hidden="true" />
      )}
      <span className="lab-contract-label">{copied ? '已复制' : label}</span>
      <span className="lab-contract-code">{shortId}</span>
    </button>
  );
}
