import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import ScheduledChecks from '../execution/ScheduledChecks';
import { ArrowRight, ChevronDown, FileText, Layers, ListChecks, RefreshCw, ScrollText, Settings2, Square } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError, type CommandResponse, type ExecutionAction, type Run, type Submission, type TaskDetail } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import { Button, EmptyState, InlineLoading, Notice, RequirementView } from '../ui';
import { ContextSurface } from '../ui/ContextSurface';
import TaskExecution from '../TaskExecution';
import RunRevisionFacts from '../RunRevisionFacts';
import SubmissionHistory from '../SubmissionHistory';
import CommandNotice from './CommandNotice';
import SessionRecoveryDialog from './SessionRecoveryDialog';
import ChatModelPicker from './ChatModelPicker';
import WorkerHeaderBar, { type WorkerSwitcherDot } from './WorkerHeaderBar';
import WorkerComposer from './WorkerComposer';
import TurnInfoCard from './TurnInfoCard';
import { executorRestartNotice } from './RestartPrompt';
import { TaskCoordinatorHistory } from './CoordinatorHistory';
import { ConversationViewport } from './ChatLayout';
import Transcript from './transcript/Transcript';
import { DiffNoteProvider, type DiffNoteState } from './transcript/activity/DiffNoteContext';
import RunNoteDrafts from './transcript/activity/RunNoteDrafts';
import { useRunDrafts } from './useRunDrafts';
import { useWorkerQueue, type WorkerQueuedItem } from './useWorkerQueue';
import { useDraftReady, useDraftScope } from '../drafts/store';
import { useProjectFeed } from './feed/useProjectFeed';
import { useCommand, useLatest } from './useCommand';
import { useLabActivity } from '../labActivity';
import { RunConfiguration, TaskSourceFacts } from '../customization/TaskConfiguration';
import { displayPath, instanceName, instanceRuntimeLabel, runtimeLabel } from './labels';
import { taskName, runName } from './taskPresentation';
import TechnicalDetails from './TechnicalDetails';
import { compareDecimal, latestTurn, runKey } from './feed/feedStore';
import type { ActivitySummary, FeedMessage, RunActivity, TurnView } from './feed/types';
import { activityTitle, formatDuration, kindOf } from './transcript/presentation';
import ToolCallGroupSummary, { type ToolCallGroupItem, type ToolCallGroupKind, type ToolCallGroupStatus } from './ToolCallGroupSummary';
import RunTraceWaterfall, { type RunTraceCategory, type RunTraceSpan, type RunTraceStatus } from './RunTraceWaterfall';
import { contextFact, contextTitle, latestContext } from './contextUsage';
import { canObserveWorker } from './runtimeActivity';
import RuntimeActivityNotice from './RuntimeActivityNotice';
import type { AgentInstance, ProjectSnapshot, WorkerCard } from './types';
import TaskMaterialsSection from '../materials/TaskMaterials';
import RunOutputsDialog, { type RunOutputsTarget } from '../materials/RunOutputsDialog';
import WorkerRunAttention from './WorkerRunAttention';
import { workerState } from './workerState';
import type { ConfigurationSettingsRequest } from '../shell/useConfigurationReturn';
import TaskChanges from '../changes/TaskChanges';
import { RunPriceFacts } from '../pricing/UsagePriceFacts';
import type { WorkspaceFileTarget } from '../files/types';
import StartupFailureNotice from '../execution/StartupFailureNotice';
import { runStartupFailure, startupFailureTitle, workerStartupFailure } from '../execution/startupFailure';
import NativeProcessResources from '../processes/NativeProcessResources';
import NativeBackgroundWork from '../processes/NativeBackgroundWork';
import NativeQuotaWindows from '../processes/NativeQuotaWindows';
import type { IndependentReviews } from '../reviews/IndependentReviewTypes';
import {
  ArtifactInspector,
  type ArtifactCodeItem,
  type ArtifactEnvInfo,
  type ArtifactLogLine,
  type ArtifactMessageItem,
  type ArtifactReviewNote,
  type ArtifactReviewSeverity,
} from '../artifacts';

const TABS = [{ id: 'transcript', label: '运行记录', icon: ScrollText }, { id: 'artifacts', label: '产物', icon: FileText }, { id: 'run', label: '运行与控制', icon: Settings2 }, { id: 'requirements', label: '任务要求', icon: ListChecks }] as const;
type Tab = (typeof TABS)[number]['id'] | 'changes';
const EXIT = { succeeded: '正常退出', failed: '失败退出', interrupted: '执行中断' } as const;
const WORKER_DETAIL_POLL_ACTIVE_MS = 3_000;
const WORKER_DETAIL_POLL_SETTLED_MS = 10_000;
const WORKER_DETAIL_POLL_MAX_BACKOFF_MS = 30_000;
const WORKER_DETAIL_LIVE_SAFETY_MS = 45_000;
const WORKER_DETAIL_PUSH_DEBOUNCE_MS = 400;
function workerDetailBackoff(failures: number): number {
  return Math.min(WORKER_DETAIL_POLL_MAX_BACKOFF_MS, WORKER_DETAIL_POLL_ACTIVE_MS * 2 ** Math.max(0, failures - 1));
}
function isSettledTaskStatus(status: string | null | undefined): boolean {
  return status === 'completed' || status === 'cancelled';
}
function newestDetail(current: TaskDetail | null, incoming: TaskDetail) {
  return current?.id === incoming.id && BigInt(current.version) > BigInt(incoming.version) ? current : incoming;
}

type SwitcherDot = WorkerSwitcherDot;

/**
 * Switcher dot plus the status wording for one executor card. A retrying worker is never reported as
 * `failed`: `attentionContract.isFailed` excludes workers with `auto_retry`/`native_retry`, so a
 * transient upstream failure Lab is already continuing keeps a live (or queued) dot, and
 * `workerState` supplies the precise Chinese wording. `writing`/`accepted`/`planned` deliveries and
 * queue reasons are working/queued states, never `idle`.
 */
function switcherStatus(card: WorkerCard): { dot: SwitcherDot; label: string } {
  const { label } = workerState(card);
  if (card.status === 'completed' || card.stage?.stage === 'done') return { dot: 'completed', label };
  if (card.auto_retry || card.native_retry) {
    const continuing = Boolean(card.auto_retry?.sent) || card.native_retry?.phase === 'retrying';
    return { dot: continuing ? 'running' : 'waiting', label };
  }
  if (
    card.status === 'failed'
    || card.stage?.stage === 'failed'
    || Boolean(card.startup_failure)
    || card.turn_state === 'failed'
    || card.exit === 'failed'
  ) {
    return { dot: 'failed', label };
  }
  if (
    Boolean(card.pending_question)
    || Boolean(card.stop_state)
    || card.control === 'paused'
    || ['paused', 'awaiting_authorization', 'awaiting_review', 'needs_attention', 'awaiting_user', 'awaiting_approval'].includes(card.status)
    || ['needs_user', 'needs_reconciliation', 'executor_question', 'needs_review', 'paused', 'stopping'].includes(card.stage?.stage ?? '')
  ) {
    return { dot: 'waiting', label };
  }
  if (
    card.turn_state === 'running'
    || card.turn_state === 'writing'
    || (card.status === 'running' && card.started && !card.exit && !card.queue_reason)
    || card.stage?.stage === 'working'
  ) {
    return { dot: 'running', label };
  }
  if (
    Boolean(card.queue_reason)
    || Boolean(card.delivered)
    || card.status === 'pending_execution'
    || card.turn_state === 'accepted'
    || card.turn_state === 'planned'
  ) {
    return { dot: 'queued', label };
  }
  return { dot: 'idle', label };
}

function isValidObservedMs(value: number | null | undefined): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0;
}

function byOrderAndId<T extends { order: string; id: string }>(left: T, right: T) {
  return compareDecimal(left.order, right.order) || (left.id < right.id ? -1 : left.id > right.id ? 1 : 0);
}

function mapRunToolKind(activity: ActivitySummary): ToolCallGroupKind {
  switch (kindOf(activity)) {
    case 'read': return 'read';
    case 'file_change': return 'edit';
    case 'command': return 'command';
    case 'search': return 'search';
    case 'mcp': return 'mcp';
    default: return 'other';
  }
}

function mapRunToolStatus(
  activity: ActivitySummary,
  owningTurn: TurnView | undefined,
  runIsLive: boolean,
): ToolCallGroupStatus {
  if (activity.status === 'failed' || (activity.exit_code !== null && activity.exit_code !== 0)) {
    return 'error';
  }
  const liveOwner = owningTurn ? owningTurn.state === 'running' : runIsLive;
  if (
    liveOwner
    && (activity.status === 'started' || activity.status === 'pending' || activity.status === 'output_only' || activity.status === 'awaiting_approval')
  ) {
    return 'running';
  }
  return 'done';
}

function observedRunActivityDurationMs(activity: ActivitySummary): number | undefined {
  if (activity.duration && Number.isFinite(activity.duration.ms) && activity.duration.ms >= 0) {
    return activity.duration.ms;
  }
  if (
    isValidObservedMs(activity.started_at_ms)
    && isValidObservedMs(activity.ended_at_ms)
    && activity.ended_at_ms >= activity.started_at_ms
  ) {
    return activity.ended_at_ms - activity.started_at_ms;
  }
  return undefined;
}

function traceCategoryForActivity(activity: ActivitySummary): RunTraceCategory {
  if (activity.status === 'awaiting_approval' || activity.status === 'pending') return 'wait';
  switch (kindOf(activity)) {
    case 'reasoning': return 'llm';
    case 'plan': return 'review';
    case 'read':
    case 'file_change':
    case 'command':
    case 'search':
    case 'web':
    case 'mcp':
    case 'lab_tool':
    case 'sub_agent':
      return 'tool';
    default:
      return 'other';
  }
}

function traceStatusForTurn(turn: TurnView): RunTraceStatus {
  if (turn.state === 'failed') return 'error';
  if (turn.state === 'running') return 'running';
  return 'done';
}

/** Extract factual ToolCallGroupItem entries from scoped run activities (excluding reasoning/plan). */
export function buildRunToolCallItems(
  activities: readonly ActivitySummary[],
  turnsById: ReadonlyMap<string, TurnView>,
  runIsLive: boolean,
  instances: AgentInstance[],
  worker: WorkerCard,
): ToolCallGroupItem[] {
  const result: ToolCallGroupItem[] = [];
  for (const activity of activities) {
    const kind = kindOf(activity);
    if (kind === 'reasoning' || kind === 'plan') continue;
    const title = activityTitle(activity, instances, [worker]);
    const name = activity.tool_name.trim() || title.verb;
    let rawTarget: string | undefined;
    if (kind === 'file_change') {
      const [first] = activity.files;
      rawTarget = activity.files.length === 1
        ? (first?.path ?? '路径已隐藏')
        : activity.summary.trim() || (activity.files.length > 1 ? `${activity.files.length} 个文件` : undefined);
    } else {
      rawTarget = activity.summary.trim() || undefined;
    }
    const target = rawTarget && rawTarget !== name ? rawTarget : undefined;
    const durationMs = observedRunActivityDurationMs(activity);
    result.push({
      id: activity.id,
      name,
      kind: mapRunToolKind(activity),
      ...(target ? { target } : {}),
      status: mapRunToolStatus(activity, turnsById.get(activity.turn_id), runIsLive),
      ...(durationMs !== undefined ? { durationMs } : {}),
    });
  }
  return result;
}

/** Extract strictly factual observed latency spans for RunTraceWaterfall; never fabricates timestamps. */
export function buildRunTraceSpans(
  turns: readonly TurnView[],
  activities: readonly ActivitySummary[],
  selectedRunFeed: RunActivity | undefined,
  selectedRunId: string | null,
  runIsLive: boolean,
  instances: AgentInstance[],
  worker: WorkerCard,
): RunTraceSpan[] {
  const turnsById = new Map(turns.map(turn => [turn.id, turn]));
  const byTurn = new Map<string, ActivitySummary[]>();
  const orphanActivities: ActivitySummary[] = [];

  for (const activity of activities) {
    if (turnsById.has(activity.turn_id)) {
      const bucket = byTurn.get(activity.turn_id);
      if (bucket) bucket.push(activity);
      else byTurn.set(activity.turn_id, [activity]);
    } else {
      orphanActivities.push(activity);
    }
  }

  const spans: RunTraceSpan[] = [];
  let hasTurnSpan = false;

  const pushActivitySpan = (activity: ActivitySummary) => {
    if (!isValidObservedMs(activity.started_at_ms)) return;
    let endMs: number | null = null;
    if (isValidObservedMs(activity.ended_at_ms) && activity.ended_at_ms >= activity.started_at_ms) {
      endMs = activity.ended_at_ms;
    } else if (activity.duration && Number.isFinite(activity.duration.ms) && activity.duration.ms >= 0) {
      endMs = activity.started_at_ms + activity.duration.ms;
    }
    const title = activityTitle(activity, instances, [worker]);
    const label = title.object ? `${title.verb} ${title.object}` : (title.verb || activity.tool_name);
    const owningTurn = turnsById.get(activity.turn_id);
    const status: RunTraceStatus = mapRunToolStatus(activity, owningTurn, runIsLive);
    spans.push({
      id: `activity:${activity.id}`,
      label,
      category: traceCategoryForActivity(activity),
      startMs: activity.started_at_ms,
      endMs,
      status,
    });
  };

  turns.forEach((turn, index) => {
    if (isValidObservedMs(turn.started_at_ms)) {
      hasTurnSpan = true;
      const endMs = isValidObservedMs(turn.ended_at_ms) && turn.ended_at_ms >= turn.started_at_ms
        ? turn.ended_at_ms
        : null;
      const revSuffix = turn.revision !== null ? ` · r${turn.revision}` : '';
      const label = turns.length > 1 ? `第 ${index + 1} 轮${revSuffix}` : `运行轮次${revSuffix}`;
      spans.push({
        id: `turn:${turn.id}`,
        label,
        category: turn.summary_only ? 'review' : 'llm',
        startMs: turn.started_at_ms,
        endMs,
        status: traceStatusForTurn(turn),
      });
    }
    for (const activity of byTurn.get(turn.id) ?? []) {
      pushActivitySpan(activity);
    }
  });

  for (const activity of orphanActivities) {
    pushActivitySpan(activity);
  }

  if (
    !hasTurnSpan
    && selectedRunId
    && isValidObservedMs(selectedRunFeed?.active_since_ms)
    && selectedRunFeed.active_since_ms > 0
  ) {
    spans.unshift({
      id: `run:${selectedRunId}`,
      label: '运行活跃期',
      category: selectedRunFeed.turn_state === 'running' ? 'llm' : 'wait',
      startMs: selectedRunFeed.active_since_ms,
      endMs: null,
      status: selectedRunFeed.turn_state === 'failed' ? 'error' : runIsLive ? 'running' : 'done',
    });
  }

  return spans;
}

const ARTIFACT_LANGUAGE_BY_EXT: Readonly<Record<string, string>> = {
  py: 'python',
  rs: 'rust',
  ts: 'typescript',
  tsx: 'tsx',
  js: 'javascript',
  jsx: 'jsx',
  css: 'css',
  html: 'html',
  json: 'json',
  md: 'markdown',
  toml: 'toml',
  yaml: 'yaml',
  yml: 'yaml',
  sh: 'shell',
  bash: 'shell',
  ps1: 'powershell',
  sql: 'sql',
  tex: 'latex',
  r: 'r',
  jl: 'julia',
  go: 'go',
  c: 'c',
  cc: 'cpp',
  cpp: 'cpp',
  h: 'c',
  hpp: 'cpp',
};

const FILE_CHANGE_LABEL: Readonly<Record<string, string>> = {
  added: '新增文件',
  modified: '修改文件',
  deleted: '删除文件',
  renamed: '重命名文件',
};

const EVIDENCE_ANCHOR_RE = /^([A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)*\.[A-Za-z0-9_+-]+)(?::(\d+)(?:-(\d+))?)?$/;

function inferArtifactLanguage(path: string): string | null {
  const normalized = path.replace(/\\/g, '/');
  const base = normalized.slice(normalized.lastIndexOf('/') + 1);
  const dot = base.lastIndexOf('.');
  if (dot <= 0 || dot === base.length - 1) return null;
  const ext = base.slice(dot + 1).toLowerCase();
  return ARTIFACT_LANGUAGE_BY_EXT[ext] ?? null;
}

function parseReviewEvidenceAnchor(entry: string): { path: string; line: number | null; endLine: number | null } | null {
  const normalized = entry.trim().replace(/\\/g, '/');
  const match = EVIDENCE_ANCHOR_RE.exec(normalized);
  if (!match) return null;
  const path = match[1]!;
  if (path.split('/').includes('..')) return null;
  const line = match[2] ? Number(match[2]) : null;
  const endLine = match[3] ? Number(match[3]) : null;
  return {
    path,
    line: line !== null && Number.isFinite(line) && line > 0 ? line : null,
    endLine: endLine !== null && Number.isFinite(endLine) && endLine > 0 ? endLine : null,
  };
}

/** Extract strictly observed code/file artifacts from scoped file-change activities and submissions (never exposes hidden private paths). */
export function buildArtifactCodeItems(
  activities: readonly ActivitySummary[],
  submissions: readonly Submission[],
  worker: WorkerCard,
  hasDetail: boolean,
  cardRun: boolean,
): ArtifactCodeItem[] {
  const byPath = new Map<string, ArtifactCodeItem>();

  for (const activity of activities) {
    if (!activity.files.length) continue;
    activity.files.forEach((file, index) => {
      if (file.hidden || !file.path?.trim()) return;
      const path = file.path.trim();
      const additions = typeof file.additions === 'number' && Number.isFinite(file.additions) ? file.additions : null;
      const deletions = typeof file.deletions === 'number' && Number.isFinite(file.deletions) ? file.deletions : null;
      const summary = FILE_CHANGE_LABEL[file.change] ?? null;
      const snippet = !activity.flags.private_file && activity.files.length === 1 && activity.output_preview?.text.trim()
        ? activity.output_preview.text.trim()
        : null;
      const existing = byPath.get(path);
      if (existing) {
        byPath.set(path, {
          ...existing,
          additions: additions !== null ? (existing.additions ?? 0) + additions : existing.additions,
          deletions: deletions !== null ? (existing.deletions ?? 0) + deletions : existing.deletions,
          summary: summary ?? existing.summary,
          snippet: snippet ?? existing.snippet,
        });
      } else {
        byPath.set(path, {
          id: `file:${activity.id}:${index}`,
          path,
          language: inferArtifactLanguage(path),
          additions,
          deletions,
          summary,
          snippet,
        });
      }
    });
  }

  for (const submission of submissions) {
    submission.artifacts.forEach((artifact, index) => {
      const path = artifact.trim();
      if (!path || byPath.has(path)) return;
      byPath.set(path, {
        id: `submission:${submission.id}:${index}`,
        path,
        language: inferArtifactLanguage(path),
        summary: `正式提交产物 · r${submission.revision}`,
      });
    });
  }

  if (!hasDetail && cardRun && worker.artifacts.length > 0) {
    worker.artifacts.forEach((artifact, index) => {
      const path = artifact.trim();
      if (!path || byPath.has(path)) return;
      byPath.set(path, {
        id: `worker-artifact:${index}`,
        path,
        language: inferArtifactLanguage(path),
        summary: worker.submission_revision !== null ? `已读取提交产物 · r${worker.submission_revision}` : '已读取提交产物',
      });
    });
  }

  return [...byPath.values()];
}

/** Extract line-split factual command & output excerpts from scoped run activities so `::orx::` lines aggregate live. */
export function buildArtifactLogLines(activities: readonly ActivitySummary[]): ArtifactLogLine[] {
  const lines: ArtifactLogLine[] = [];

  for (const activity of activities) {
    const kind = kindOf(activity);
    if (kind === 'reasoning' || kind === 'plan') continue;

    const startMs = isValidObservedMs(activity.started_at_ms) ? activity.started_at_ms : null;
    const endMs = isValidObservedMs(activity.ended_at_ms) ? activity.ended_at_ms : startMs;
    const stream: 'stdout' | 'stderr' = activity.status === 'failed' || (activity.exit_code !== null && activity.exit_code !== 0)
      ? 'stderr'
      : 'stdout';

    if (kind === 'command' && activity.summary.trim()) {
      const exitSuffix = activity.exit_code !== null ? ` (exit ${activity.exit_code})` : '';
      lines.push({
        id: `${activity.id}:cmd`,
        text: `$ ${activity.summary.trim()}${exitSuffix}`,
        observedAtMs: startMs,
        stream: 'system',
      });
    }

    if (!activity.flags.private_file && activity.output_preview?.text) {
      const split = activity.output_preview.text.split(/\r?\n/);
      while (split.length > 0 && split[split.length - 1] === '') {
        split.pop();
      }
      split.forEach((line, index) => {
        lines.push({
          id: `${activity.id}:out:${index}`,
          text: line,
          observedAtMs: endMs,
          stream,
        });
      });
    }
  }

  return lines;
}

function mapFeedDeliveryStatus(delivery: FeedMessage['delivery']): ArtifactMessageItem['deliveryStatus'] {
  if (delivery === 'processed' || delivery === 'accepted') return 'delivered';
  return delivery;
}

function mapFeedMessageKindLabel(kind: FeedMessage['kind']): string | null {
  switch (kind) {
    case 'question': return '提问';
    case 'submission': return '提交';
    case 'status': return '状态';
    default: return null;
  }
}

/** Extract chronological task/run messages strictly from scoped feed records. */
export function buildArtifactMessages(
  feedMessages: Readonly<Record<string, FeedMessage>>,
  taskId: string,
  runId: string | null,
  instances: AgentInstance[],
  worker: WorkerCard,
  executorInstanceId: string | null,
  coordinatorInstanceId: string | null,
): ArtifactMessageItem[] {
  if (!runId) return [];
  const executorLabel = instanceName(instances, executorInstanceId, worker.label || '执行者');
  const coordinatorLabel = coordinatorInstanceId ? instanceName(instances, coordinatorInstanceId, '主控') : '主控';

  const scoped = Object.values(feedMessages)
    .filter(message => message.task_id === taskId && message.run_id === runId && message.kind !== 'tool')
    .sort((left, right) => compareDecimal(left.sequence, right.sequence) || (left.id < right.id ? -1 : left.id > right.id ? 1 : 0));

  const items: ArtifactMessageItem[] = [];
  for (const message of scoped) {
    const text = (message.display_text ?? message.text).trim();
    if (!text || (message.display_text == null && text === '{}')) continue;

    const senderLabel = message.author === 'user'
      ? '用户'
      : message.author === 'lab'
        ? 'Lab'
        : message.author === 'coordinator'
          ? (message.instance_id ? instanceName(instances, message.instance_id, coordinatorLabel) : coordinatorLabel)
          : (message.instance_id ? instanceName(instances, message.instance_id, executorLabel) : executorLabel);

    let receiverLabel: string;
    if (message.recipient) {
      receiverLabel = message.recipient === 'user'
        ? '用户'
        : message.recipient === 'coordinator'
          ? coordinatorLabel
          : instanceName(instances, message.recipient, message.recipient);
    } else if (message.author === 'executor') {
      receiverLabel = coordinatorLabel;
    } else {
      receiverLabel = executorLabel;
    }

    items.push({
      id: message.id,
      senderLabel,
      receiverLabel,
      deliveryStatus: mapFeedDeliveryStatus(message.delivery),
      timestampMs: isValidObservedMs(message.observed_at_ms) ? message.observed_at_ms : null,
      text,
      kindLabel: mapFeedMessageKindLabel(message.kind),
    });
  }
  return items;
}

/** Extract factual environment metadata for the selected run (never fabricates unobserved fields). */
export function buildArtifactEnvironment(
  instance: AgentInstance | undefined,
  run: Run | undefined,
  nativeTurn: TurnView | null | undefined,
  scopedTurns: readonly TurnView[],
  selectedRunFeed: RunActivity | undefined,
  scopedActivities: readonly ActivitySummary[],
  project: ProjectSnapshot | undefined,
  selectedRunId: string | null,
): ArtifactEnvInfo | null {
  const runtime = instance
    ? instanceRuntimeLabel(instance)
    : run?.execution_snapshot?.instance.runtime
      ? runtimeLabel(run.execution_snapshot.instance.runtime)
      : run?.dispatch_selection?.instance.runtime
        ? runtimeLabel(run.dispatch_selection.instance.runtime)
        : null;
  const model = nativeTurn?.observed_model?.trim()
    || run?.execution_snapshot?.model.id?.trim()
    || run?.dispatch_selection?.model.id?.trim()
    || instance?.model?.trim()
    || null;
  const reasoningEffort = nativeTurn?.observed_effort?.trim()
    || nativeTurn?.requested_effort?.trim()
    || run?.execution_snapshot?.instance.reasoning_effort?.trim()
    || instance?.reasoning_effort?.trim()
    || null;
  const rawWorkingDir = project?.workspace?.trim() || scopedActivities.find(item => item.cwd?.trim())?.cwd?.trim() || null;
  const workingDir = rawWorkingDir ? displayPath(rawWorkingDir) : null;
  const sessionId = nativeTurn?.session_id?.trim() || null;
  const startedAtMs = isValidObservedMs(scopedTurns[0]?.started_at_ms)
    ? scopedTurns[0].started_at_ms
    : isValidObservedMs(selectedRunFeed?.active_since_ms) && selectedRunFeed.active_since_ms > 0
      ? selectedRunFeed.active_since_ms
      : null;

  if (!runtime && !model && !reasoningEffort && !workingDir && !selectedRunId && !sessionId && startedAtMs === null) {
    return null;
  }

  return {
    runtime,
    model,
    reasoningEffort,
    workingDir,
    runId: selectedRunId ?? null,
    sessionId,
    startedAtMs,
  };
}

function mapIndependentSeverity(severity: 'critical' | 'major' | 'minor' | 'info'): ArtifactReviewSeverity {
  switch (severity) {
    case 'critical': return 'blocker';
    case 'major': return 'major';
    case 'minor': return 'minor';
    case 'info': return 'note';
  }
}

function mapReviewOutcomeSeverity(outcome: 'accepted' | 'needs_evidence' | 'rework' | 'accept'): ArtifactReviewSeverity {
  switch (outcome) {
    case 'rework': return 'blocker';
    case 'needs_evidence': return 'major';
    case 'accepted':
    case 'accept':
      return 'note';
  }
}

/** Extract real independent review findings and scoped submission acceptance reviews (zero fabricated entries). */
export function buildArtifactReviews(
  independentReviews: IndependentReviews | null,
  detail: TaskDetail | null,
  submissions: readonly Submission[],
  selectedRunId: string | null,
  instances: AgentInstance[],
): ArtifactReviewNote[] {
  const notes: ArtifactReviewNote[] = [];

  if (independentReviews) {
    for (const item of independentReviews.items) {
      if (selectedRunId && item.request.source.run_id !== selectedRunId) continue;
      const seenCommands = new Set<string>();
      const reports = [];
      for (const report of item.reports) {
        if (!seenCommands.has(report.command_id)) {
          seenCommands.add(report.command_id);
          reports.push(report);
        }
      }
      if (item.report && !seenCommands.has(item.report.command_id)) {
        reports.push(item.report);
      }

      for (const report of reports) {
        const reviewerLabel = `独立审查 · ${instanceName(instances, report.reviewer_instance_id)}`;
        const parsedTime = Number(report.reported_at_ms);
        const reviewedAtMs = Number.isFinite(parsedTime) && parsedTime > 0 ? parsedTime : null;

        if (report.findings.length > 0) {
          report.findings.forEach((finding, index) => {
            let evidencePath: string | null = null;
            let evidenceLine: number | null = null;
            let evidenceEndLine: number | null = null;
            const excerptLines: string[] = [];

            for (const entry of finding.evidence) {
              const trimmed = entry.trim();
              if (!trimmed) continue;
              if (!evidencePath) {
                const parsedAnchor = parseReviewEvidenceAnchor(trimmed);
                if (parsedAnchor) {
                  evidencePath = parsedAnchor.path;
                  evidenceLine = parsedAnchor.line;
                  evidenceEndLine = parsedAnchor.endLine;
                  continue;
                }
              }
              excerptLines.push(trimmed);
            }

            notes.push({
              id: `ind:${report.review_id}:${report.command_id}:${index}`,
              severity: mapIndependentSeverity(finding.severity),
              summary: finding.issue,
              evidencePath,
              evidenceLine,
              evidenceEndLine,
              evidenceExcerpt: excerptLines.length > 0 ? excerptLines.join('\n') : null,
              suggestion: finding.suggestion.trim() || null,
              reviewerLabel,
              reviewedAtMs,
            });
          });
        } else if (report.summary.trim()) {
          notes.push({
            id: `ind:${report.review_id}:${report.command_id}:summary`,
            severity: mapReviewOutcomeSeverity(report.recommendation),
            summary: report.summary.trim(),
            reviewerLabel,
            reviewedAtMs,
          });
        }
      }
    }
  }

  if (detail?.reviews?.length) {
    const submissionIds = new Set(submissions.map(item => item.id));
    for (const review of detail.reviews) {
      if (selectedRunId && !submissionIds.has(review.submission_id)) continue;
      const reviewerLabel = review.actor.kind === 'user'
        ? '用户验收'
        : `主控验收${review.actor.instance_id ? ` · ${instanceName(instances, review.actor.instance_id)}` : ''}`;
      const evidenceLines = review.assessments.flatMap(assessment =>
        assessment.evidence.map(entry => entry.detail.trim()).filter(Boolean),
      );
      const fallbackSummary = review.outcome === 'accepted'
        ? '验收通过'
        : review.outcome === 'needs_evidence'
          ? '需要补充证据'
          : '退回返工';
      notes.push({
        id: `task-review:${review.id}`,
        severity: mapReviewOutcomeSeverity(review.outcome),
        summary: review.rationale.trim() || fallbackSummary,
        evidenceExcerpt: evidenceLines.length > 0 ? evidenceLines.join('\n') : null,
        reviewerLabel,
      });
    }
  }

  return notes;
}

/**
 * Executor run view. "运行记录" is the shared Transcript filtered to the selected Task/Run (`scope=run` feed); the
 * run facts, artifacts, requirements and control tabs read the task detail. `initialRunId` preselects a Run (e.g.
 * from a run card in the main conversation); otherwise the card's latest Run is shown.
 */
export default function WorkerDetail({ api, projectId, worker, workers, allWorkers, initialRunId, instances, onClose, onFailure, project, connected: connectedProp, onSnapshot, onTaskManagement, onSelectWorker, onCloseWorkerTab, onCloseCompletedWorkerTabs, onOpenRun, onOpenQuestion, onOpenApproval, onConfigureChannels, embedded = false, visible = true, onPendingChange, onOutputs, onOpenFile, onReferenceFile }: { api: ApiClient; projectId: string; worker: WorkerCard; workers?: readonly WorkerCard[]; allWorkers?: readonly WorkerCard[]; initialRunId?: string | null; instances: AgentInstance[]; onClose: () => void; onFailure: (error: ApiError) => void; project?: ProjectSnapshot; connected?: boolean; onSnapshot?: (project: ProjectSnapshot) => void; onTaskManagement?: () => void; onSelectWorker?: (worker: WorkerCard) => void; onCloseWorkerTab?: (taskId: string) => void; onCloseCompletedWorkerTabs?: () => void; onOpenRun?: (taskId: string, runId: string) => void; onOpenQuestion?: (id: string) => void; onOpenApproval?: (id: string) => void; onConfigureChannels?: (request: ConfigurationSettingsRequest) => void; embedded?: boolean; visible?: boolean; onPendingChange?: (pending: boolean) => void; onOutputs?: (target: RunOutputsTarget) => void; onOpenFile?: (target: WorkspaceFileTarget) => void; onReferenceFile?: (target: WorkspaceFileTarget) => string | void }) {
  const connected = connectedProp ?? false;
  // Explicit `connected={false}` pauses background polling; read-only callers omitting `connected` stay enabled.
  const pollConnected = connectedProp !== false;
  const labActive = useLabActivity();
  const [tab, setTab] = useState<Tab>('transcript'); const tabGroup = tab === 'changes' ? 'artifacts' : tab;
  const [detail, setDetail] = useState<TaskDetail | null>(null); const [error, setError] = useState(''); const [reading, setReading] = useState(false);
  const [selectedRunId, setSelectedRunId] = useState(initialRunId ?? worker.run_id); const tabId = useId();
  const conversationId = project?.conversation_id ?? api.conversationId;
  const draftScope = JSON.stringify([projectId, conversationId ?? 'default']); const draftKey = JSON.stringify([worker.task_id, selectedRunId]);
  const drafts = useRunDrafts(projectId, conversationId, worker.task_id, selectedRunId);
  const draftsReady = useDraftReady(draftScope, 'run', draftKey); const draftSync = useDraftScope(draftScope);
  const draftEntry = [...draftSync.entries.values()].find(entry => entry.kind === 'run' && entry.key === draftKey);
  const draft = drafts.message; const setDraft = drafts.setMessage;
  const [sent, setSent] = useState(false); const [recovering, setRecovering] = useState(false);
  const [modelPickerAnchor, setModelPickerAnchor] = useState<HTMLElement | null>(null);
  const [modelPickerOpen, setModelPickerOpen] = useState(false);
  const [savedModelOverride, setSavedModelOverride] = useState<{ instanceId: string; model: string | null } | null>(null);
  const [editingQueuedId, setEditingQueuedId] = useState<string | null>(null);
  const stashedWorkerDraftRef = useRef<string | null>(null);
  const workerQueueKey = selectedRunId ? `${projectId}:${worker.task_id}:${selectedRunId}` : '';
  const workerQueue = useWorkerQueue(workerQueueKey);
  const [inputFocused, setInputFocused] = useState(false);
  const [diffNotes, setDiffNotes] = useState<DiffNoteState>({ dirty: false, locked: false });
  const [contextExpanded, setContextExpanded] = useState(false);
  const [traceExpanded, setTraceExpanded] = useState(true);
  const [inspectedTurnId, setInspectedTurnId] = useState<string | null>(null);
  const [artifactInspectorOpen, setArtifactInspectorOpen] = useState(false);
  const [independentReviews, setIndependentReviews] = useState<IndependentReviews | null>(null);
  const [narrow, setNarrow] = useState(() => window.matchMedia('(max-width: 760px)').matches);
  const compact = embedded || narrow;
  useEffect(() => {
    const media = window.matchMedia('(max-width: 760px)');
    const changed = (event: MediaQueryListEvent) => setNarrow(event.matches);
    media.addEventListener('change', changed); return () => media.removeEventListener('change', changed);
  }, []);
  const [executionMessage, setExecutionMessage] = useState('');
  const [configurationSuspended, setConfigurationSuspended] = useState(false);
  const [executionPending, setExecutionPending] = useState(false); const [budgetPending, setBudgetPending] = useState(false); const [materialsPending, setMaterialsPending] = useState(false);
  const [checkPending, setCheckPending] = useState(false);
  const [materialNavigationError, setMaterialNavigationError] = useState('');
  const [runOutputs, setRunOutputs] = useState<RunOutputsTarget | null>(null);
  const surfaceVisible = visible && !configurationSuspended && !runOutputs;
  const sendCommand = useCommand(onFailure); const controlCommand = useCommand(onFailure); const apiRef = useLatest(api);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);
  const initialRun = useLatest(initialRunId);
  useEffect(() => { if (!selectedRunId && worker.run_id) setSelectedRunId(worker.run_id); }, [selectedRunId, worker.run_id]);
  const failure = useLatest(onFailure);
  const viewport = useRef<HTMLDivElement>(null);
  const recordsPaneRef = useRef<HTMLDivElement>(null);
  const positions = useRef<Partial<Record<Tab, number>>>({});
  const refreshDetail = useRef<() => void>(() => undefined);
  useLayoutEffect(() => { positions.current = {}; }, [selectedRunId]);
  useLayoutEffect(() => { if (surfaceVisible && viewport.current) viewport.current.scrollTop = positions.current[tab] ?? 0; }, [tab, selectedRunId, surfaceVisible]);
  // A renewed connection (new `api`) keeps what is shown; only another Project or task starts over.
  useEffect(() => {
    setDetail(null); setError(''); setSelectedRunId(initialRun.current ?? worker.run_id); setExecutionMessage(''); setMaterialNavigationError(''); setArtifactInspectorOpen(false); setIndependentReviews(null);
  }, [projectId, worker.task_id]);
  const workerStatusRef = useLatest(worker.status);
  const detailStatusRef = useRef<{ taskId: string; status: TaskDetail['status'] } | null>(null);
  useEffect(() => {
    if (!labActive || !surfaceVisible) { setReading(false); return; }
    let active = true;
    let busy = false;
    let timer: number | undefined;
    let pushTimer: number | undefined;
    let failures = 0;
    let authBlocked = false;
    const clearTimer = () => {
      if (timer !== undefined) {
        window.clearTimeout(timer);
        timer = undefined;
      }
    };
    const clearPushTimer = () => {
      if (pushTimer !== undefined) {
        window.clearTimeout(pushTimer);
        pushTimer = undefined;
      }
    };
    const schedule = () => {
      clearTimer();
      if (!active || !pollConnected || authBlocked || document.visibilityState === 'hidden') return;
      const status = detailStatusRef.current?.taskId === worker.task_id ? detailStatusRef.current.status : workerStatusRef.current;
      const delay = failures > 0
        ? workerDetailBackoff(failures)
        : getServiceStreamStatus() === 'live'
          ? WORKER_DETAIL_LIVE_SAFETY_MS
          : isSettledTaskStatus(status)
            ? WORKER_DETAIL_POLL_SETTLED_MS
            : WORKER_DETAIL_POLL_ACTIVE_MS;
      timer = window.setTimeout(() => {
        timer = undefined;
        if (active && pollConnected && !authBlocked && document.visibilityState !== 'hidden') {
          void read();
        }
      }, delay);
    };
    const schedulePushRead = () => {
      if (!active || !pollConnected || authBlocked || document.visibilityState === 'hidden') return;
      clearPushTimer();
      pushTimer = window.setTimeout(() => {
        pushTimer = undefined;
        if (active && pollConnected && !authBlocked && document.visibilityState !== 'hidden') {
          void read();
        }
      }, WORKER_DETAIL_PUSH_DEBOUNCE_MS);
    };
    async function read(manual = false) {
      if (!active || busy) return;
      if (manual) {
        authBlocked = false;
        failures = 0;
      }
      clearTimer();
      clearPushTimer();
      busy = true;
      setReading(true);
      try {
        const next = await api.forProject(projectId).task(worker.task_id);
        if (!active) return;
        failures = 0;
        authBlocked = false;
        detailStatusRef.current = { taskId: next.id, status: next.status };
        setDetail(current => newestDetail(current, next));
        setError('');
      } catch (failed) {
        if (active) {
          const next = asApiError(failed);
          if (next.status === 401) {
            authBlocked = true;
          } else {
            failures += 1;
          }
          setError(next.message);
          failure.current(next);
        }
      } finally {
        busy = false;
        if (active) {
          setReading(false);
          schedule();
        }
      }
    }
    refreshDetail.current = () => { void read(true); };
    if (!pollConnected) {
      setReading(false);
      return () => {
        active = false;
        clearTimer();
        clearPushTimer();
        refreshDetail.current = () => undefined;
      };
    }
    if (document.visibilityState !== 'hidden') void read();
    const wake = () => {
      if (!active || !pollConnected || authBlocked) return;
      if (document.visibilityState === 'hidden') {
        clearTimer();
        clearPushTimer();
        return;
      }
      failures = 0;
      void read();
    };
    const expectedConversation = conversationId ?? 'default';
    const unsubConv = subscribeServiceEvent('conversation', payload => {
      if (payload.project_id === projectId && (!payload.conversation_id || payload.conversation_id === expectedConversation)) {
        schedulePushRead();
      }
    });
    const unsubResync = subscribeServiceEvent('resync', () => {
      schedulePushRead();
    });
    const unsubStatus = subscribeServiceStreamStatus(() => {
      if (active && !busy) schedule();
    });
    window.addEventListener('focus', wake);
    document.addEventListener('visibilitychange', wake);
    return () => {
      active = false;
      clearTimer();
      clearPushTimer();
      unsubConv();
      unsubResync();
      unsubStatus();
      refreshDetail.current = () => undefined;
      window.removeEventListener('focus', wake);
      document.removeEventListener('visibilitychange', wake);
    };
  }, [api, projectId, conversationId, worker.task_id, failure, labActive, surfaceVisible, pollConnected, workerStatusRef]);
  // `run` is empty only while nothing is dispatched; the feed is disabled then.
  const scope = useMemo(() => ({ task: worker.task_id, run: selectedRunId ?? '' }), [worker.task_id, selectedRunId]);
  const feed = useProjectFeed({ source: api, projectId, scope, enabled: labActive && surfaceVisible && pollConnected && !!selectedRunId, onFailure });
  const loaders = useMemo(() => ({ activity: feed.loadActivity, detail: feed.loadDetail }), [feed.loadActivity, feed.loadDetail]);
  const run = detail?.runs.find(item => item.id === selectedRunId);
  const cardRun = selectedRunId === worker.run_id;
  const latestRunId = worker.run_id && !detail?.runs.some(item => item.id === worker.run_id) ? worker.run_id : detail?.runs.at(-1)?.id ?? worker.run_id;
  const isLatest = selectedRunId === latestRunId;
  // Once this Run's detail is loaded, its current attempt wins even when the worker snapshot still holds an older error.
  const startup = run ? runStartupFailure(run) : !detail && cardRun ? workerStartupFailure(worker) : null;
  const currentState = isLatest && cardRun ? workerState(run ? { ...worker, startup_failure: startup } : worker) : null;
  const adoptedRevision = run?.adopted_revisions.length ? Math.max(...run.adopted_revisions) : null;
  const revision = run ? adoptedRevision ?? run.dispatched_revision : cardRun ? worker.revision : null;
  const facts = run ?? (cardRun && selectedRunId ? worker : null);
  const submissions = detail?.submissions.filter(item => item.run_id === selectedRunId) ?? [];
  const currentCandidate = submissions.find(item => item.id === detail?.current_review_candidate_id);
  const recovery = project?.recovery_items.find(item => item.task_id === worker.task_id && item.run_id === selectedRunId);
  useEffect(() => { if (recovering && !recovery) setRecovering(false); }, [recovering, recovery]);
  const canStop = !facts?.withdrawal && project?.stoppable_scopes.some(scope => scope.kind === 'run' && scope.task_id === worker.task_id && scope.run_id === selectedRunId);
  const canMessage = !!selectedRunId && !!facts && !facts.exit && !facts.withdrawal && worker.control !== 'cancelled';
  const runBlockedReason = canMessage ? null
    : !selectedRunId ? '此任务尚未派发，还没有可接收消息的运行。'
      : !facts ? '所选运行事实尚未载入。'
        : facts.withdrawal ? '此运行的派发已撤回，不能继续接收消息。'
          : facts.exit ? '此运行已结束，不能继续接收消息。' : '任务已取消，此运行不能继续接收消息。';
  const draftBlockedReason = draftsReady ? null
    : draftSync.error ? '本机草稿尚未恢复，请先在草稿保存状态中重试恢复。'
      : draftEntry?.conflict ? '此运行的草稿在另一窗口有更新，请先选择要保留的内容。'
        : draftEntry?.error ? '此运行的草稿尚未保存到本机，请先重试保存。'
          : !connected ? '连接恢复后先恢复本机草稿，再发送。' : '正在恢复本机草稿，恢复完成后可发送。';
  const blockedReason = runBlockedReason ?? draftBlockedReason;
  const showComposer = canMessage || !!draft.trim() || inputFocused || sendCommand.locked || sendCommand.conflict;
  const locked = sendCommand.locked || controlCommand.locked || diffNotes.locked;
  const childEditing = recovering || modelPickerOpen || executionPending || budgetPending || materialsPending || checkPending;
  const pending = locked || childEditing || configurationSuspended; const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(pending); return () => pendingChange.current?.(false); }, [pending, pendingChange]);
  const previousTarget = useRef({ projectId, taskId: worker.task_id, runId: initialRunId });
  useEffect(() => {
    const previous = previousTarget.current;
    previousTarget.current = { projectId, taskId: worker.task_id, runId: initialRunId };
    if (previous.projectId !== projectId || previous.taskId !== worker.task_id || previous.runId === initialRunId || !initialRunId || initialRunId === selectedRunId) return;
    if (pending) { setMaterialNavigationError('当前运行有未结束的提交或确认，请处理后再打开其他运行。'); return; }
    setSelectedRunId(initialRunId); setSent(false); setExecutionMessage(''); setMaterialNavigationError('');
  }, [projectId, worker.task_id, initialRunId, selectedRunId, pending]);
  useEffect(() => {
    setSent(false);
    setEditingQueuedId(null);
    stashedWorkerDraftRef.current = null;
    setInspectedTurnId(null);
    sendCommand.clear();
    controlCommand.clear();
  }, [projectId, worker.task_id, selectedRunId]);
  const instanceId = run?.instance_id ?? (cardRun ? worker.instance_id : null); const instance = instances.find(item => item.instance_id === instanceId);
  const readError = error || feed.error?.message;
  const nativeTurn = useMemo(() => latestTurn(feed.feed, turn => turn.task_id === worker.task_id && turn.run_id === selectedRunId), [feed.feed, worker.task_id, selectedRunId]);
  const runContext = useMemo(() => latestContext(feed.feed, turn => turn.task_id === worker.task_id && turn.run_id === selectedRunId), [feed.feed, worker.task_id, selectedRunId]);
  const selectedRunFeed = selectedRunId ? feed.feed.runs[runKey(worker.task_id, selectedRunId)] : undefined;
  const isLiveRunning = !startup && !facts?.exit && !facts?.withdrawal && (nativeTurn?.state === 'running' || selectedRunFeed?.turn_state === 'running' || (cardRun && worker.turn_state === 'running'));
  const activeSinceMs = isLiveRunning && typeof selectedRunFeed?.active_since_ms === 'number' && Number.isFinite(selectedRunFeed.active_since_ms) && selectedRunFeed.active_since_ms > 0 ? selectedRunFeed.active_since_ms : null;
  const [elapsedNowMs, setElapsedNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (activeSinceMs === null || !surfaceVisible) return;
    let timer: number | undefined;
    const clear = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const start = () => {
      clear();
      if (document.visibilityState === 'hidden' || document.hidden) return;
      setElapsedNowMs(Date.now());
      timer = window.setInterval(() => {
        if (document.visibilityState !== 'hidden' && !document.hidden) {
          setElapsedNowMs(Date.now());
        }
      }, 1000);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) clear();
      else start();
    };
    start();
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      clear();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [activeSinceMs, surfaceVisible]);
  const elapsedLabel = activeSinceMs !== null ? formatDuration(Math.max(0, elapsedNowMs - activeSinceMs)) : null;
  const headerDotStatus: SwitcherDot = isLatest && cardRun
    ? switcherStatus(run ? { ...worker, startup_failure: startup } : worker).dot
    : startup || facts?.exit === 'failed'
      ? 'failed'
      : facts?.exit === 'succeeded'
        ? 'completed'
        : isLiveRunning
          ? 'running'
          : 'idle';
  const explicitModel = (savedModelOverride && savedModelOverride.instanceId === instanceId ? savedModelOverride.model : instance?.model)?.trim() || null;
  const modelLabel = explicitModel
    || nativeTurn?.observed_model?.trim()
    || run?.execution_snapshot?.model.id?.trim()
    || run?.dispatch_selection?.model.id?.trim()
    || instance?.configured_model?.trim()
    || null;
  const canChooseModel = Boolean(project && instance);
  const instancePendingRestart = Boolean(
    instance && project?.instance_restarts?.some(item => item.instance_id === instance.instance_id && Boolean(item.pending || item.request)),
  );
  const conversationPausedAffected = Boolean(
    project?.status === 'paused'
    && (
      worker.queue_reason === 'paused'
      || worker.auto_retry?.held === 'paused'
      || worker.control === 'paused'
      || worker.status === 'paused'
    ),
  );
  const headerState = currentState && conversationPausedAffected && currentState.label.includes('对话已暂停')
    ? { ...currentState, label: '等待主对话恢复' }
    : currentState;
  const messages = useMemo(() => Object.values(feed.feed.messages).filter(message => message.task_id === worker.task_id && message.run_id === selectedRunId && message.kind === 'text').sort((a, b) => compareDecimal(a.sequence, b.sequence)), [feed.feed.messages, worker.task_id, selectedRunId]);
  const scopedTurns = useMemo(
    () => (selectedRunId
      ? Object.values(feed.feed.turns)
        .filter(turn => turn.task_id === worker.task_id && turn.run_id === selectedRunId)
        .sort(byOrderAndId)
      : []),
    [feed.feed.turns, worker.task_id, selectedRunId],
  );
  const inspectableTurns = useMemo(
    () => scopedTurns.filter(turn => !turn.summary_only),
    [scopedTurns],
  );
  const inspectTurnDetails = useCallback((turn: TurnView) => {
    setInspectedTurnId(current => (current === turn.id ? null : turn.id));
  }, []);
  const inspectedTurnIndex = inspectedTurnId
    ? inspectableTurns.findIndex(item => item.id === inspectedTurnId)
    : -1;
  const inspectedTurn = inspectedTurnIndex >= 0
    ? inspectableTurns[inspectedTurnIndex]
    : (inspectedTurnId ? feed.feed.turns[inspectedTurnId] ?? null : null);
  const turnInfoCard = inspectedTurn ? (
    <TurnInfoCard
      turn={inspectedTurn}
      instances={instances}
      turnIndex={inspectedTurnIndex >= 0 ? inspectedTurnIndex : undefined}
      totalTurns={inspectableTurns.length}
      onPrevTurn={inspectedTurnIndex > 0 ? () => setInspectedTurnId(inspectableTurns[inspectedTurnIndex - 1].id) : undefined}
      onNextTurn={inspectedTurnIndex >= 0 && inspectedTurnIndex < inspectableTurns.length - 1 ? () => setInspectedTurnId(inspectableTurns[inspectedTurnIndex + 1].id) : undefined}
      onClose={() => setInspectedTurnId(null)}
    />
  ) : null;
  const scopedActivities = useMemo(() => {
    if (!selectedRunId) return [] as ActivitySummary[];
    const items = Object.values(feed.feed.activities).filter(
      item => item.task_id === worker.task_id && item.run_id === selectedRunId,
    );
    const latest = selectedRunFeed?.latest_activity;
    if (
      latest
      && latest.task_id === worker.task_id
      && latest.run_id === selectedRunId
      && !feed.feed.activities[latest.id]
    ) {
      items.push(latest);
    }
    return items.sort(byOrderAndId);
  }, [feed.feed.activities, selectedRunFeed, worker.task_id, selectedRunId]);
  const turnsById = useMemo(() => new Map(scopedTurns.map(turn => [turn.id, turn])), [scopedTurns]);
  const runToolItems = useMemo(
    () => buildRunToolCallItems(scopedActivities, turnsById, isLiveRunning, instances, worker),
    [scopedActivities, turnsById, isLiveRunning, instances, worker],
  );
  const hasTurnWithToolSummary = useMemo(() => {
    const counts = new Map<string, number>();
    for (const activity of scopedActivities) {
      const kind = kindOf(activity);
      if (kind === 'reasoning' || kind === 'plan') continue;
      if (!turnsById.has(activity.turn_id)) continue;
      const next = (counts.get(activity.turn_id) ?? 0) + 1;
      if (next >= 2) return true;
      counts.set(activity.turn_id, next);
    }
    return false;
  }, [scopedActivities, turnsById]);
  const traceSpans = useMemo(
    () => buildRunTraceSpans(scopedTurns, scopedActivities, selectedRunFeed, selectedRunId, isLiveRunning, instances, worker),
    [scopedTurns, scopedActivities, selectedRunFeed, selectedRunId, isLiveRunning, instances, worker],
  );
  useEffect(() => {
    if (!artifactInspectorOpen || !labActive || !surfaceVisible || tab !== 'artifacts') return;
    let active = true;
    api.independentReview(projectId).read(worker.task_id)
      .then(next => {
        if (active) setIndependentReviews(next);
      })
      .catch(() => {
        // Optional enrichment: older services or mocks without independent-review still degrade cleanly.
      });
    return () => { active = false; };
  }, [api, projectId, worker.task_id, detail?.version, artifactInspectorOpen, labActive, surfaceVisible, tab]);
  const artifactCodeItems = useMemo(
    () => buildArtifactCodeItems(scopedActivities, submissions, worker, !!detail, cardRun),
    [scopedActivities, submissions, worker, detail, cardRun],
  );
  const artifactLogLines = useMemo(
    () => buildArtifactLogLines(scopedActivities),
    [scopedActivities],
  );
  const artifactMessages = useMemo(
    () => buildArtifactMessages(
      feed.feed.messages,
      worker.task_id,
      selectedRunId,
      instances,
      worker,
      instanceId,
      run?.coordinator_id ?? project?.coordinator?.instance_id ?? null,
    ),
    [feed.feed.messages, worker, selectedRunId, instances, instanceId, run?.coordinator_id, project?.coordinator?.instance_id],
  );
  const artifactEnvironment = useMemo(
    () => buildArtifactEnvironment(instance, run, nativeTurn, scopedTurns, selectedRunFeed, scopedActivities, project, selectedRunId),
    [instance, run, nativeTurn, scopedTurns, selectedRunFeed, scopedActivities, project, selectedRunId],
  );
  const artifactReviews = useMemo(
    () => buildArtifactReviews(independentReviews, detail, submissions, selectedRunId, instances),
    [independentReviews, detail, submissions, selectedRunId, instances],
  );
  const artifactInspectorSubtitle = useMemo(() => {
    const parts: string[] = [];
    if (selectedRunId) {
      parts.push(detail?.runs.length ? runName(detail.runs, selectedRunId, instances) : selectedRunId);
    }
    if (revision !== null) {
      parts.push(`r${revision}`);
    }
    return parts.length > 0 ? parts.join(' · ') : null;
  }, [selectedRunId, detail?.runs, instances, revision]);
  function focusTranscriptAnchor(anchorKey: string) {
    const switched = tab !== 'transcript';
    if (switched) {
      if (viewport.current) positions.current[tab] = viewport.current.scrollTop;
      setTab('transcript');
    }
    const reveal = () => {
      const pane = recordsPaneRef.current;
      if (!pane) return;
      const anchor = [...pane.querySelectorAll<HTMLElement>('[data-transcript-anchor]')].find(
        el => el.dataset.transcriptAnchor === anchorKey,
      );
      if (!anchor) return;
      const processDetails = anchor.closest<HTMLDetailsElement>('details.turn-process');
      if (processDetails && !processDetails.open) {
        processDetails.open = true;
      }
      const trigger = [...anchor.children].find(
        (child): child is HTMLButtonElement => child.tagName === 'BUTTON' && child.classList.contains('activity-trigger'),
      );
      const target = trigger ?? anchor;
      if (typeof target.scrollIntoView === 'function') {
        target.scrollIntoView({ block: 'nearest' });
      }
      if (trigger) trigger.focus();
    };
    if (switched) window.requestAnimationFrame(reveal);
    else reveal();
  }
  const activityEnabled = connected && labActive && surfaceVisible && feed.loaded && !readError && !startup && isLatest && !!project && canObserveWorker(project, worker) && !facts?.exit;
  async function refreshProject() { const next = await apiRef.current.project(projectId); onSnapshot?.(next); }
  const currentTarget = cardRun ? worker.current_turn_target : null;
  const editingQueuedIndex = editingQueuedId
    ? (() => {
        const index = workerQueue.items.findIndex(item => item.id === editingQueuedId);
        return index >= 0 ? index : undefined;
      })()
    : undefined;
  function sendWorkerText(text: string, mode: 'next' | 'steer', onAccepted?: () => void) {
    if (!connected || !canMessage || !selectedRunId || !text.trim() || sendCommand.locked || sendCommand.conflict) return;
    if (mode === 'steer' && !currentTarget) return;
    const body = {
      command_id: newId('command'),
      run_id: selectedRunId,
      text: text.trim(),
      ...(mode === 'steer' && currentTarget ? { timing: 'current' as const, current_turn: currentTarget } : {}),
    };
    sendCommand.execute(() => apiRef.current.sendWorkerMessage(projectId, worker.task_id, body), next => {
      onAccepted?.();
      setSent(true);
      onSnapshot?.(next);
      feed.refresh();
    });
  }
  function send() {
    if (editingQueuedId) {
      if (!draft.trim() || sendCommand.locked) return;
      workerQueue.update(editingQueuedId, draft.trim());
      const restored = stashedWorkerDraftRef.current ?? '';
      stashedWorkerDraftRef.current = null;
      setEditingQueuedId(null);
      setDraft(restored);
      return;
    }
    if (!connected || !canMessage || !draftsReady || !selectedRunId || !draft.trim() || sendCommand.locked || sendCommand.conflict) return;
    if (isLiveRunning) {
      workerQueue.add(draft.trim());
      drafts.clearMessage(draft);
      setSent(false);
      return;
    }
    sendWorkerText(draft, 'next', () => { drafts.clearMessage(draft); });
  }
  function beginEditQueuedWorker(item: WorkerQueuedItem) {
    if (sendCommand.locked || editingQueuedId) return;
    stashedWorkerDraftRef.current = draft;
    setEditingQueuedId(item.id);
    setDraft(item.text);
  }
  function cancelEditQueuedWorker() {
    const restored = stashedWorkerDraftRef.current ?? '';
    stashedWorkerDraftRef.current = null;
    setEditingQueuedId(null);
    setDraft(restored);
  }
  function sendQueuedWorkerNow(item: WorkerQueuedItem) {
    if (sendCommand.locked || sendCommand.conflict || editingQueuedId) return;
    if (isLiveRunning) {
      if (!currentTarget) return;
      sendWorkerText(item.text, 'steer', () => { workerQueue.remove(item.id); });
      return;
    }
    sendWorkerText(item.text, 'next', () => { workerQueue.remove(item.id); });
  }
  useEffect(() => {
    if (
      isLiveRunning
      || !canMessage
      || !connected
      || !surfaceVisible
      || workerQueue.paused
      || editingQueuedId
      || sendCommand.locked
      || sendCommand.conflict
      || !workerQueue.items.length
    ) {
      return;
    }
    const nextItem = workerQueue.items[0];
    if (!nextItem) return;
    sendWorkerText(nextItem.text, 'next', () => { workerQueue.remove(nextItem.id); });
  }, [isLiveRunning, canMessage, connected, surfaceVisible, workerQueue.paused, workerQueue.items, editingQueuedId, sendCommand.locked, sendCommand.conflict]);
  async function handleSubmitDiffReview(payload: { filePath: string; markdown: string; targetId: string }): Promise<string | void> {
    if (!connected) {
      return '连接已断开，恢复连接后再发送评审意见。';
    }
    const text = payload.markdown.trim();
    if (!text) {
      return '评审意见内容为空，未发送。';
    }
    if (payload.targetId === 'coordinator') {
      if (!project) {
        return '当前对话状态尚未载入，暂不能直接发送给主控。';
      }
      if (!project.coordinator) {
        return '当前对话尚未选定主控助手，请先在主对话中选择主控后再发送。';
      }
      if (!project.available_actions.includes('send')) {
        return '当前对话处于暂停或不可发送状态，暂不能直接发送给主控。';
      }
      try {
        const next = await apiRef.current.sendMessage(projectId, {
          command_id: newId('command'),
          expected_version: project.version,
          text,
        });
        if (mountedRef.current) {
          onSnapshot?.(next);
          feed.refresh();
        }
        return undefined;
      } catch (failed) {
        const apiError = asApiError(failed);
        if (mountedRef.current) failure.current(apiError);
        return apiError.message;
      }
    }
    if (!selectedRunId || !canMessage) {
      const reason = runBlockedReason ?? '当前运行不可接收消息。';
      return project?.coordinator && project.available_actions.includes('send')
        ? `${reason} 可将发送对象切换为「发送给主控」。`
        : reason;
    }
    try {
      const next = await apiRef.current.sendWorkerMessage(projectId, worker.task_id, {
        command_id: newId('command'),
        run_id: selectedRunId,
        text,
      });
      if (mountedRef.current) {
        onSnapshot?.(next);
        feed.refresh();
      }
      return undefined;
    } catch (failed) {
      const apiError = asApiError(failed);
      if (mountedRef.current) failure.current(apiError);
      return apiError.message;
    }
  }
  function queueCurrentNext(messageId: string) {
    if (!project || !connected || sendCommand.locked || sendCommand.conflict || controlCommand.locked) return;
    if (!feed.feed.messages[messageId]?.current_delivery?.can_send_next) return;
    const body = { command_id: newId('command'), expected_version: project.version };
    sendCommand.execute(() => apiRef.current.queueCurrentMessageNext(projectId, messageId, body), next => { onSnapshot?.(next); feed.refresh(); });
  }
  function stop() {
    if (!project || !connected || !canStop || !selectedRunId || controlCommand.locked || controlCommand.conflict) return;
    const body = { command_id: newId('command'), expected_version: project.version, action: 'stop' as const, scope: { kind: 'run' as const, task_id: worker.task_id, run_id: selectedRunId } };
    controlCommand.execute(() => apiRef.current.controlProject(projectId, body), next => onSnapshot?.(next));
  }
  function switchTab(index: number, focus = true) {
    if (childEditing) return;
    if (tab !== 'transcript' && viewport.current) positions.current[tab] = viewport.current.scrollTop;
    const next = TABS[index].id; setTab(next); if (focus) document.getElementById(`${tabId}-${next}`)?.focus();
  }
  function close() { if (!pending) onClose(); }
  function manageTask() { if (!pending) onTaskManagement?.(); }
  const retryReading = () => { refreshDetail.current(); feed.retry(); };
  const readFailure = readError && <Notice tone="error" role="alert">{readError}<Button size="sm" icon={<RefreshCw size={14}/>} disabled={!labActive || reading} onClick={retryReading}>重新读取运行</Button></Notice>;
  function selectDispatchedRun(id: string) { if (!locked) setSelectedRunId(id); }
  function executionSaved(response: CommandResponse, action: ExecutionAction) {
    detailStatusRef.current = { taskId: response.task.id, status: response.task.status };
    setDetail(current => newestDetail(current, response.task));
    if ('run_id' in response && typeof response.run_id === 'string') selectDispatchedRun(response.run_id);
    setExecutionMessage(action === 'deliver_revision' ? '新修订已授权并排队，送达与采用状态见运行记录' : action === 'dispatch' ? '当前修订已派发' : '验收结论已保存');
  }
  function openMaterialRun(taskId: string, runId: string) {
    if (locked || recovering || executionPending || budgetPending || checkPending || configurationSuspended) return;
    setMaterialNavigationError('');
    if (taskId === worker.task_id) { setSelectedRunId(runId); setSent(false); setExecutionMessage(''); }
    else onOpenRun?.(taskId, runId);
  }
  function openOutputs(taskId: string, runId: string) {
    if (pending) return;
    const target = { taskId, runId, label: taskId === worker.task_id ? taskName(detail ?? worker) : undefined };
    if (onOutputs) onOutputs(target); else setRunOutputs(target);
  }
  // Stable keys move the same controls at the mobile breakpoint, preserving an open command and its draft.
  const contextFacts = <section key="facts" className="run-context-section"><span className="eyebrow">任务与本次尝试</span><p className="worker-detail-revision">当前要求 r{detail?.current_revision.number ?? worker.current_revision}{selectedRunId ? adoptedRevision !== null ? ` · 所选运行采用 r${adoptedRevision}` : run ? ` · 所选运行派发 r${run.dispatched_revision} · 尚无采用回执` : ' · 所选运行事实待读取' : ' · 尚未派发'}</p>{selectedRunId && <p className="run-context-fact">{!facts ? '所选运行事实尚未载入' : facts.withdrawal ? '派发已撤回，原记录保留' : startup ? startupFailureTitle(startup) : facts.exit ? EXIT[facts.exit] : facts.started ? '原生开始已确认' : facts.delivered ? '输入已确认送达，等待原生开始' : '原生输入送达尚未确认'}</p>}
    {selectedRunId && !isLatest && <div className="worker-history-context"><p>正在查看历史尝试。当前任务的派发与验收在最近运行中处理。</p>{latestRunId && <Button size="sm" disabled={locked} onClick={() => openMaterialRun(worker.task_id, latestRunId)}>查看最近运行</Button>}</div>}</section>;
  const contextSubmission = detail && selectedRunId && <section key="submission" className="run-context-section"><h3>此运行的提交</h3><p>{submissions.length ? `${submissions.length} 份正式提交${currentCandidate ? ' · 包含当前待验收提交' : ''}` : '尚无已保存的正式提交'}</p><Button size="sm" variant="quiet" onClick={() => { switchTab(1); setContextExpanded(false); }}>查看本运行提交 <ArrowRight size={14}/></Button></section>;
  const stopButton = canStop && <Button size="sm" variant="danger-quiet" icon={<Square size={13}/>} onClick={stop} disabled={!connected || controlCommand.locked || controlCommand.conflict}>停止此运行</Button>;
  const contextActions = <section key="actions" className="run-context-section run-context-actions"><h3>当前可用操作</h3>{project && detail && (isLatest || !selectedRunId || currentCandidate || executionPending) && <TaskExecution onConfigureChannels={onConfigureChannels} onConfigurationSuspended={setConfigurationSuspended} onPendingChange={setExecutionPending} api={api} projectId={projectId} task={detail} instances={instances} connected={connected && !locked} actions={isLatest || !selectedRunId ? undefined : ['review']} showGovernance={isLatest || !selectedRunId} onSaved={executionSaved} onFailure={onFailure}/>}{!compact && stopButton}{recovery && <Button size="sm" onClick={() => setRecovering(true)} disabled={!connected || pending}>核对此运行</Button>}{onTaskManagement && <Button size="sm" onClick={manageTask} disabled={pending}>修订与任务历史</Button>}{executionMessage && <p className="choice-help" role="status">{executionMessage}</p>}</section>;
  const runSelectHint = diffNotes.locked
    ? '差异意见结果待确认，请在运行记录中重试原请求。'
    : draft.trim() || diffNotes.dirty
      ? '草稿随此运行保留，可切换查看其他尝试。'
      : undefined;
  const hasContextAction = Boolean((detail?.execution_actions?.length ?? 0) > 0 || (selectedRunId && !isLatest) || recovery);
  const composerShowsStop = Boolean(
    tab === 'transcript' && project && selectedRunId && canStop && (showComposer || blockedReason),
  );
  return <><ContextSurface embedded={embedded} active={surfaceVisible} title={taskName(detail ?? worker)} actions={undefined} onClose={close} closeDisabled={pending} wide className="worker-detail-modal">
    <WorkerHeaderBar
      worker={worker}
      workers={workers}
      allWorkers={allWorkers}
      detail={detail}
      instances={instances}
      instance={instance}
      instanceId={instanceId}
      selectedRunId={selectedRunId}
      run={run}
      isLatest={isLatest}
      latestRunId={latestRunId}
      headerDotStatus={headerDotStatus}
      currentState={headerState}
      startup={!!startup}
      elapsedLabel={elapsedLabel}
      modelLabel={modelLabel}
      canChooseModel={canChooseModel}
      onChooseModel={anchor => {
        setModelPickerAnchor(anchor);
        setModelPickerOpen(true);
      }}
      conversationPausedAffected={conversationPausedAffected}
      onReturnToMainChat={close}
      canStop={Boolean(compact && canStop)}
      composerHasStop={composerShowsStop}
      onStop={stop}
      stopDisabled={!connected || controlCommand.locked || controlCommand.conflict}
      hasRecovery={Boolean(compact && recovery)}
      onOpenRecovery={() => setRecovering(true)}
      onManageTask={compact && onTaskManagement ? manageTask : undefined}
      onSelectWorker={onSelectWorker}
      onCloseWorkerTab={onCloseWorkerTab}
      onCloseCompletedWorkerTabs={onCloseCompletedWorkerTabs}
      onSelectRun={runId => {
        setSelectedRunId(runId);
        setSent(false);
        setExecutionMessage('');
        setMaterialNavigationError('');
      }}
      hasRunDraft={runId => drafts.hasDraft(runId)}
      runSelectHint={runSelectHint}
      switcherStatus={switcherStatus}
      pending={pending}
      connected={connected}
    />
    <div className="run-inspector-layout"><div className="run-inspector-main">
    {project && selectedRunId && <WorkerRunAttention project={project} feed={feed.feed} taskId={worker.task_id} runId={selectedRunId} disabled={!connected || locked} onQuestion={onOpenQuestion} onApproval={onOpenApproval}/>}
    <div className="worker-control-feedback"><CommandNotice command={controlCommand} onReview={refreshProject} connected={connected}/></div>
    <div className="tabs worker-detail-tabs" role="tablist" aria-label="协作助手记录">{TABS.map((item, index) => <button key={item.id} id={`${tabId}-${item.id}`} type="button" role="tab" aria-selected={tabGroup === item.id} aria-controls={`${tabId}-${item.id}-panel`} tabIndex={tabGroup === item.id ? 0 : -1} disabled={childEditing} onClick={() => switchTab(index, false)} onKeyDown={event => {
      if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') { event.preventDefault(); switchTab((index + (event.key === 'ArrowRight' ? 1 : TABS.length - 1)) % TABS.length); }
      else if (event.key === 'Home' || event.key === 'End') { event.preventDefault(); switchTab(event.key === 'Home' ? 0 : TABS.length - 1); }
    }}><item.icon size={14}/>{item.label}</button>)}</div>
    {tabGroup === 'artifacts' && <div className="task-detail-views worker-output-views" role="group" aria-label="运行产物与改动">{([{ id: 'artifacts', label: '产物' }, { id: 'changes', label: '改动' }] as const).map(view => <button type="button" key={view.id} aria-pressed={tab === view.id} disabled={childEditing} onClick={() => { if (viewport.current && tab !== 'transcript') positions.current[tab] = viewport.current.scrollTop; setTab(view.id); }}>{view.label}</button>)}</div>}
    <div className="worker-detail-content">
      <div ref={recordsPaneRef} className="worker-records-pane" role="tabpanel" id={`${tabId}-transcript-panel`} aria-labelledby={`${tabId}-transcript`} hidden={tab !== 'transcript'}>
        <ConversationViewport key={`${projectId}:${worker.task_id}:${selectedRunId}`} label="此运行记录" latestLabel="查看最新记录" changeKey={feed.feed.rev ?? ''} running={!startup && nativeTurn?.state === 'running'} visible={tab === 'transcript' && surfaceVisible} overlay={turnInfoCard}
          directory={messages.filter(message => message.author === 'user').map(message => ({ key: `message:${message.id}`, label: (message.display_text ?? message.text).replace(/\s+/g, ' ').slice(0, 90) }))}
          searchable={messages.map(message => ({ key: `message:${message.id}`, label: (message.display_text ?? message.text).slice(0, 90), text: message.display_text ?? message.text, author: message.author === 'user' ? '你' : instanceName(instances, message.instance_id, '执行者'), observedAt: message.observed_at_ms }))}
          earlier={{ cursor: feed.feed.history, loading: feed.loadingEarlier, disabled: !labActive || !connected, error: feed.earlierError?.message, onLoad: feed.loadEarlier }}>
          {tab === 'transcript' && readFailure}{tab === 'transcript' && materialNavigationError && <Notice tone="warning" role="status">{materialNavigationError}</Notice>}
          <StartupFailureNotice failure={startup}/>
          {executorRestartNotice(project, instanceId, worker.task_id, selectedRunId) && <Notice tone="info" role="status" compact className="restart-run-note">配置已更新，下次运行生效。</Notice>}
          {!selectedRunId ? <EmptyState compact icon={<ScrollText size={24}/>}>此任务尚未派发，还没有运行记录。</EmptyState>
            : <DiffNoteProvider taskId={worker.task_id} runId={selectedRunId} draftStorage={drafts.noteStorage} blocked={blockedReason} connected={connected} messages={feed.feed.messages}
              send={body => apiRef.current.sendWorkerMessage(projectId, worker.task_id, body)} onSent={next => { onSnapshot?.(next as ProjectSnapshot); feed.refresh(); }} onFailure={onFailure} onReview={async () => { await refreshProject(); feed.refresh(); }} onStateChange={setDiffNotes}>
              <RunNoteDrafts taskId={worker.task_id} runId={selectedRunId}/>
              {feed.loaded && !hasTurnWithToolSummary && runToolItems.length >= 2 && (
                <ToolCallGroupSummary
                  items={runToolItems}
                  defaultExpanded={false}
                  label="本运行操作过程摘要"
                  onSelectItem={item => focusTranscriptAnchor(`activity:${item.id}`)}
                  className="mb-2"
                />
              )}
              {!feed.loaded ? !feed.error && <InlineLoading>正在读取运行记录…</InlineLoading> : <Transcript feed={feed.feed} scope={scope} instances={instances} workers={[worker]} questionHistory={project?.question_history} questions={project?.pending_questions} loaders={loaders} inspectedTurnId={inspectedTurnId} onInspectTurnDetails={inspectTurnDetails} onOpenQuestion={onOpenQuestion} onOpenApproval={onOpenApproval} onOpenOutputs={openOutputs} onOpenFile={onOpenFile} fileActionsDisabled={pending} onQueueCurrentNext={queueCurrentNext} currentNextDisabled={!connected || pending} empty={feed.feed.history ? null : <EmptyState compact icon={<ScrollText size={24}/>}>此运行尚无已保存的记录。</EmptyState>}/>}</DiffNoteProvider>}
          <RuntimeActivityNotice state={nativeTurn?.state} lastActivityAt={nativeTurn?.last_activity_at_ms} enabled={activityEnabled}/>
        </ConversationViewport>
        {project && selectedRunId && (
          <WorkerComposer
            draftScope={draftScope}
            draftKey={draftKey}
            showComposer={showComposer}
            canMessage={canMessage}
            connected={connected}
            draftsReady={draftsReady}
            draft={draft}
            onDraftChange={value => { setDraft(value); setSent(false); }}
            onFocusChange={setInputFocused}
            currentTargetAvailable={!!currentTarget}
            onSend={send}
            sendBusy={sendCommand.busy}
            sendLocked={sendCommand.locked}
            sendConflict={sendCommand.conflict}
            sendCommand={sendCommand}
            onReview={refreshProject}
            blockedReason={blockedReason}
            sent={sent}
            isLiveRunning={isLiveRunning}
            queuedItems={workerQueue.items}
            queuePaused={workerQueue.paused}
            editingQueuedIndex={editingQueuedIndex}
            onCancelEditQueued={cancelEditQueuedWorker}
            onEditQueued={beginEditQueuedWorker}
            onRemoveQueued={workerQueue.remove}
            onSendQueuedNow={sendQueuedWorkerNow}
            onToggleQueuePaused={() => workerQueue.setPaused(!workerQueue.paused)}
            canStop={Boolean(canStop)}
            onStop={stop}
            stopDisabled={!connected || controlCommand.locked || controlCommand.conflict}
            stopBusy={controlCommand.busy}
            modelLabel={modelLabel}
            configuredModel={instance?.configured_model}
            canChooseModel={canChooseModel}
            onChooseModel={anchor => {
              setModelPickerAnchor(anchor);
              setModelPickerOpen(true);
            }}
            instanceRuntime={instance?.runtime}
            reasoningEffort={nativeTurn?.observed_effort ?? nativeTurn?.requested_effort ?? instance?.reasoning_effort ?? null}
            contextUsage={runContext}
            onReturnToMainChat={close}
            returnDisabled={pending}
          />
        )}
      </div>
    <div className="worker-detail-body" role="tabpanel" id={`${tabId}-${tab === 'transcript' ? 'inactive' : tabGroup}-panel`} aria-labelledby={`${tabId}-${tabGroup}`} tabIndex={0} ref={viewport} hidden={tab === 'transcript'} onScroll={event => { if (surfaceVisible && tab !== 'transcript') positions.current[tab] = event.currentTarget.scrollTop; }}>{tab !== 'transcript' && readFailure}{materialNavigationError && tab !== 'transcript' && <Notice tone="warning" role="status">{materialNavigationError}</Notice>}
      {tab === 'changes' && (selectedRunId ? <TaskChanges api={api} projectId={projectId} taskId={worker.task_id} runId={selectedRunId} connected={connected} visible={surfaceVisible} instances={instances} onFailure={onFailure} onOpenFile={onOpenFile} onReferenceFile={onReferenceFile} onSubmitDiffReview={handleSubmitDiffReview} disabled={pending}/> : <p className="choice-help">此任务尚未派发，还没有运行改动记录。</p>)}
      {tab === 'run' && <div className="worker-run-controls"><div className="run-section-heading"><h3>已记录的运行事实</h3><p>送达、开工、采用与提交分别确认。</p></div>
        <StartupFailureNotice failure={startup}/>
        {facts && <div className="worker-facts"><span>送达：{facts.delivered ? '已确认' : '未确认'}</span><span>原生开始：{facts.started ? '已确认' : '未确认'}</span><span>退出：{facts.exit ? EXIT[facts.exit] : '未确认'}</span><span>本运行提交：{submissions.length ? `已收到 ${submissions.length} 份（${[...new Set(submissions.map(item => `r${item.revision}`))].join('、')}）` : !detail && cardRun && worker.submitted ? `已收到（r${worker.submission_revision}），详情待读取` : detail ? '未收到' : '待读取'}</span><span title={runContext ? contextTitle(runContext) : '该运行尚未收到 Agent 的上下文读数'}>上下文：{contextFact(runContext)}</span></div>}
        {selectedRunId && (traceSpans.length > 0 || runToolItems.length >= 2) && (
          <details
            className="worker-trace-disclosure"
            open={traceExpanded}
            onToggle={event => {
              if (event.target === event.currentTarget) setTraceExpanded(event.currentTarget.open);
            }}
          >
            <summary className="worker-trace-summary">
              <span>执行轨迹与耗时</span>
              <ChevronDown size={14} className="worker-trace-chevron" aria-hidden="true" />
            </summary>
            <div className="worker-trace-body">
              {runToolItems.length >= 2 && (
                <ToolCallGroupSummary
                  items={runToolItems}
                  defaultExpanded={false}
                  label="本运行操作过程摘要"
                  onSelectItem={item => focusTranscriptAnchor(`activity:${item.id}`)}
                />
              )}
              {traceSpans.length > 0 && (
                <RunTraceWaterfall
                  spans={traceSpans}
                  title="运行耗时瀑布"
                  onSelectSpan={span => {
                    if (span.id.startsWith('activity:') || span.id.startsWith('turn:')) {
                      focusTranscriptAnchor(span.id);
                    }
                  }}
                />
              )}
            </div>
          </details>
        )}
        {selectedRunId && <NativeProcessResources api={api} projectId={projectId} scope={{ kind: 'run', task_id: worker.task_id, run_id: selectedRunId }} connected={connected} visible={surfaceVisible} instanceId={instanceId} refreshKey={facts?.exit ?? undefined} onFailure={onFailure}/>}
        {selectedRunId && <NativeBackgroundWork api={api} projectId={projectId} scope={{ kind: 'run', task_id: worker.task_id, run_id: selectedRunId }} connected={connected} visible={surfaceVisible} instanceId={instanceId} refreshKey={facts?.exit ?? undefined} onFailure={onFailure}/>}
        {selectedRunId && <NativeQuotaWindows api={api} projectId={projectId} scope={{ kind: 'run', task_id: worker.task_id, run_id: selectedRunId }} connected={connected} visible={surfaceVisible} instanceId={instanceId} refreshKey={facts?.exit ?? undefined} onFailure={onFailure}/>}
        {project && detail && selectedRunId && <ScheduledChecks key={`${worker.task_id}:${selectedRunId}`} api={api} project={project} task={detail} runId={selectedRunId} connected={connected} visible={surfaceVisible} onSnapshot={next => onSnapshot?.(next)} onFailure={onFailure} onPendingChange={setCheckPending} onContinue={onTaskManagement ? manageTask : undefined} onOpenApproval={onOpenApproval} refreshKey={nativeTurn?.state}/>}
        {run && <RunRevisionFacts run={run} instances={instances} showIdentifiers={false}/>}{run && <RunPriceFacts value={run.usage_price} instances={instances}/>}{run && detail && <RunConfiguration task={detail} run={run} api={api.forProject(projectId)} connected={connected} onSaved={next => setDetail(current => newestDetail(current, next))} onFailure={onFailure} onPendingChange={setBudgetPending}/>}
        {!selectedRunId && <p className="choice-help">此任务尚未派发。任务获准后仍需显式派发，才会创建运行。</p>}
        <TechnicalDetails label="任务与运行标识" values={{ '任务 ID': worker.task_id, '运行 ID': selectedRunId, '助手 ID': instanceId, '派发时主控 ID': run?.coordinator_id }}/>
      </div>}
      {tab === 'artifacts' && <div className="worker-artifacts">
        <div className="worker-artifacts-toolbar">
          <div className="worker-artifacts-toolbar-copy">
            <span className="worker-artifacts-toolbar-label">交付与证据视图</span>
            <span className="worker-artifacts-toolbar-meta">
              {artifactCodeItems.length > 0
                ? `${artifactCodeItems.length} 个代码产物`
                : submissions.length > 0
                  ? `${submissions.length} 份正式提交`
                  : '按需展开实时输出与环境'}
            </span>
          </div>
          <Button
            size="sm"
            variant={artifactInspectorOpen ? 'primary' : 'secondary'}
            icon={<Layers size={14} aria-hidden="true"/>}
            aria-expanded={artifactInspectorOpen}
            aria-controls={`${tabId}-artifact-inspector`}
            onClick={() => setArtifactInspectorOpen(open => !open)}
          >
            {artifactInspectorOpen ? '收起工件检查器' : '五标签工件检查器'}
          </Button>
        </div>
        {artifactInspectorOpen && (
          <div id={`${tabId}-artifact-inspector`} className="worker-artifact-inspector-shell">
            <ArtifactInspector
              subtitle={artifactInspectorSubtitle}
              codeArtifacts={artifactCodeItems}
              logs={artifactLogLines}
              messages={artifactMessages}
              environment={artifactEnvironment}
              reviews={artifactReviews}
              onOpenFile={onOpenFile && !pending ? onOpenFile : undefined}
              onReferenceFile={onReferenceFile && !pending ? target => { onReferenceFile(target); } : undefined}
              onClose={() => setArtifactInspectorOpen(false)}
            />
          </div>
        )}
        {detail && selectedRunId && <SubmissionHistory task={detail} runId={selectedRunId} instances={instances}/>}
        {!detail && cardRun && worker.submitted && <section className="worker-submission-summary"><h3>已读取的提交摘要 · r{worker.submission_revision}</h3><p>{worker.summary}</p>{!!worker.artifacts.length && <ul>{worker.artifacts.map((item, index) => <li key={index}><code>{item}</code></li>)}</ul>}{!!worker.checks.length && <p>实际检查：{worker.checks.join('；')}</p>}{!!worker.remaining_work.length && <p>未完成项：{worker.remaining_work.join('；')}</p>}<p>完整提交和验收记录尚未载入。</p></section>}
        <TaskMaterialsSection api={api} projectId={projectId} taskId={worker.task_id} task={detail ?? undefined} runId={selectedRunId} connected={connected} instances={instances} onFailure={onFailure} embedded={embedded} visible={surfaceVisible} onPendingChange={setMaterialsPending} onOpenRun={onOpenRun ? openMaterialRun : undefined}/></div>}
      {tab === 'requirements' && detail && <><h3>当前要求 · r{detail.current_revision.number}</h3><RequirementView value={detail.current_revision.requirements}/><TaskSourceFacts task={detail}/>{selectedRunId && revision !== detail.current_revision.number && <><h3>{adoptedRevision === null ? '所选运行派发的要求' : '所选运行采用的要求'} · r{revision ?? '待读取'}</h3>{detail.revisions.find(item => item.number === revision) ? <RequirementView value={detail.revisions.find(item => item.number === revision)!.requirements}/> : <Notice tone="warning">此修订的要求尚未读到，请重新读取任务记录。</Notice>}</>}</>}
      {tab === 'requirements' && detail && <TaskCoordinatorHistory task={detail} instances={instances}/>}
      {tab !== 'transcript' && tab !== 'changes' && !detail && !error && <InlineLoading>正在读取任务详情…</InlineLoading>}
    </div>
    </div>
    </div><aside className={`run-inspector-context${contextExpanded ? ' expanded' : ''}`} data-has-action={hasContextAction ? 'true' : undefined} aria-label="所选运行上下文"><button type="button" className="run-context-toggle" aria-expanded={contextExpanded} aria-controls={`${tabId}-context`} onClick={() => setContextExpanded(value => !value)}><span className="run-context-toggle-label">运行状态与操作{hasContextAction && <span className="run-context-action-dot" aria-hidden="true"/>}</span><ChevronDown size={14}/></button><div className="run-context-body" id={`${tabId}-context`}>
      {compact ? [contextActions, contextFacts, contextSubmission] : [contextFacts, contextSubmission, contextActions]}
    </div></aside></div>
  </ContextSurface>
    {runOutputs && <RunOutputsDialog embedded={embedded} visible={visible} api={api} projectId={projectId} target={runOutputs} connected={connected} onClose={() => setRunOutputs(null)} onFailure={onFailure} returnLabel="返回运行记录"/>}
    {recovering && recovery && project && <SessionRecoveryDialog api={api} project={project} item={recovery} instances={instances} connected={connected} onClose={() => setRecovering(false)} onSaved={next => { setRecovering(false); onSnapshot?.(next); }} onRefresh={refreshProject} onFailure={onFailure}/>}
    {modelPickerOpen && instance && project && (
      <ChatModelPicker
        key={instance.instance_id}
        api={api}
        projectId={projectId}
        instance={instance}
        instances={instances}
        sessionActive={isLiveRunning}
        pendingRestart={instancePendingRestart}
        connected={connected}
        anchor={modelPickerAnchor}
        onClose={() => setModelPickerOpen(false)}
        onSaved={saved => {
          setModelPickerOpen(false);
          setSavedModelOverride({ instanceId: saved.instance_id, model: saved.model });
          void refreshProject().catch(() => undefined);
          refreshDetail.current();
        }}
        onRefresh={refreshProject}
        onFailure={onFailure}
      />
    )}
  </>;
}
