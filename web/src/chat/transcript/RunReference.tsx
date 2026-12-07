import { AlertTriangle, ChevronRight } from 'lucide-react';
import AgentAvatar from '../AgentAvatar';
import RuntimeActivityNotice from '../RuntimeActivityNotice';
import { distinctRuntimeLabel } from '../labels';
import { StatusChip } from '../../ui';
import type { AgentInstance, WorkerCard } from '../types';
import type { RunActivity } from '../feed/types';
import { useNow, useTranscript } from './context';
import { activityIcon, activityStatus, activityTitle, formatDuration, turnLabel } from './presentation';
import { startupFailureTitle, workerStartupFailure } from '../../execution/startupFailure';
import { formatWorkerResourceSummary } from '../../execution/RunResourceLifecycle';

export type WorkerTone = 'neutral' | 'teal' | 'amber' | 'green' | 'muted';
export type WorkerLabel = { label: string; tone: WorkerTone };

export function runTurnText(run: Pick<RunActivity, 'turn_state' | 'active_since_ms'>, now: number) {
  if (run.turn_state === null) return '尚无原生轮次';
  if (run.turn_state === 'running') return `正在运行${run.active_since_ms !== null ? ` · 已用 ${formatDuration(Math.max(0, now - run.active_since_ms))}` : ''}`;
  return `最近轮次：${turnLabel(run.turn_state).label}`;
}

/**
 * Slim 2-line live card for one executor Run in the main conversation: left tone bar, compact header row,
 * live status/resource meta row and optional clamped summary so parallel workers stack calmly.
 */
export default function RunReference({ run, worker, goal, instance, state, activityEnabled = false, onOpen, pendingQuestionId }: {
  run: RunActivity; worker?: WorkerCard; goal?: string; instance?: AgentInstance; state?: WorkerLabel; activityEnabled?: boolean; onOpen?: () => void; pendingQuestionId?: string;
}) {
  const startup = worker?.task_id === run.task_id && worker.run_id === run.run_id ? workerStartupFailure(worker) : null;
  const now = useNow(run.turn_state === 'running');
  const latest = run.latest_activity;
  const { instances, workers, onOpenQuestion } = useTranscript();
  const Icon = latest ? activityIcon(latest) : null; const title = latest ? activityTitle(latest, instances, workers) : null;
  const label = instance?.label ?? worker?.label ?? '执行者';
  const heading = worker?.goal ?? goal ?? '执行者运行';
  const submitted = worker?.submitted && worker.submission_revision === worker.revision ? worker.summary : null;
  const latestStatus = latest ? activityStatus(latest, run.turn_state) : null;
  const showLatest = latest && (!submitted || latestStatus?.tone !== 'success');
  const runtime = instance ? distinctRuntimeLabel(instance) : undefined;
  const showTurn = run.turn_state !== 'completed';
  const showRevision = !!worker && (worker.revision > 1 || worker.current_revision !== worker.revision);
  const question = pendingQuestionId && onOpenQuestion ? pendingQuestionId : undefined;
  const isActive = run.turn_state === 'running' || state?.tone === 'teal';
  const needsAttention = Boolean(
    startup
    || question
    || state?.tone === 'amber'
    || run.turn_state === 'failed'
    || run.turn_state === 'interrupted'
    || run.turn_state === 'reconcile'
    || worker?.status === 'needs_attention'
    || worker?.status === 'awaiting_review'
    || worker?.status === 'awaiting_authorization'
  );
  const isSettled = !isActive && !needsAttention && (run.turn_state === 'completed' || state?.tone === 'green' || worker?.status === 'completed');
  const tone = startup
    ? 'amber'
    : state?.tone ?? (run.turn_state ? turnLabel(run.turn_state).tone : 'muted');
  const resourceSummary = worker?.task_id === run.task_id && (!worker.run_id || worker.run_id === run.run_id)
    ? formatWorkerResourceSummary(worker.resource_routing)
    : null;
  // Compact 2-line layout: row 1 names actor, task target & state; row 2 holds live turn, activity & resource badge.
  return <article className="run-reference" data-tone={tone} data-settled={isSettled ? 'true' : undefined} aria-label={`执行者运行：${heading}`}>
    <AgentAvatar runtime={instance?.runtime} className="run-reference-avatar"/>
    <div className="run-reference-body">
      <div className="run-reference-top">
        <span className="run-reference-actor"><strong>{label}</strong>{runtime && <small>{runtime}</small>}</span>
        <h3>{onOpen ? <button type="button" className="run-reference-target" aria-label={`查看运行过程：${heading}`} onClick={onOpen}><span>{heading}</span><ChevronRight size={13} aria-hidden/></button> : heading}</h3>
        {state && <StatusChip tone={state.tone}>{state.label}</StatusChip>}
        {startup && !state?.label.includes('启动失败') && <StatusChip tone="amber">{startupFailureTitle(startup)}</StatusChip>}
      </div>
      {(showTurn || showLatest || showRevision || question || resourceSummary) && <div className="run-reference-meta">
        {showTurn && <p className={`run-reference-turn tone-${run.turn_state === null ? 'muted' : turnLabel(run.turn_state).tone}`}><span className="activity-dot" aria-hidden/>{runTurnText(run, now)}</p>}
        {showLatest && latest && title && Icon && <p className="run-reference-latest"><Icon size={12} aria-hidden/><span className="activity-verb">{title.verb}</span><span className={`activity-object${title.mono ? ' mono' : ''}`} title={title.object}>{title.object}</span><span className="activity-status"><span className="activity-status-text">{latestStatus?.label}</span></span></p>}
        {resourceSummary && <span className={`run-reference-resources${resourceSummary.warning ? ' has-warning' : ''}`} title={resourceSummary.title}>{resourceSummary.warning && <AlertTriangle size={11} aria-hidden/>}<span>{resourceSummary.text}</span></span>}
        {showRevision && worker && <span className="run-reference-revision">r{worker.revision}{worker.current_revision !== worker.revision && <span> · 当前要求 r{worker.current_revision}</span>}</span>}
        {question && <button type="button" className="text-button run-reference-question" onClick={() => onOpenQuestion!(question)}>代答问题</button>}
      </div>}
      {submitted && <p className={`run-reference-result${onOpen ? ' has-detail' : ''}`} title={onOpen ? submitted : undefined}><span>返回结果</span>{submitted}</p>}
      <RuntimeActivityNotice state={run.turn_state} lastActivityAt={run.last_activity_at_ms} enabled={!startup && activityEnabled}/>
    </div>
  </article>;
}
