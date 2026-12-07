import { publishToast } from '../ui';
import { stripReferencedConversationsBlock } from './conversationRefs';
import type { AgentInstance, WorkerCard } from './types';
import type { TranscriptEntry, TurnItem } from './feed/feedStore';
import type { FeedMessage } from './feed/types';

export type SimpleTranscriptTurn = {
  readonly id?: string;
  readonly speaker?: string;
  readonly role?: 'user' | 'coordinator' | 'executor' | 'lab' | 'assistant' | (string & {});
  readonly instanceId?: string | null;
  readonly model?: string | null;
  readonly timestamp?: number | string | null;
  readonly text?: string;
  readonly toolCount?: number;
  readonly toolCounts?: Readonly<Record<string, number>>;
  readonly state?: string;
};

/** Accepts either raw `TranscriptEntry` items from `buildTranscript` or pre-projected turn records. */
export type TranscriptTurn = TranscriptEntry | SimpleTranscriptTurn;

export type ExportWorkerSummary = Pick<
  WorkerCard,
  'task_id' | 'label' | 'goal' | 'current_goal' | 'status' | 'revision' | 'current_revision' | 'submitted' | 'summary' | 'artifacts' | 'checks' | 'remaining_work' | 'exit'
> & {
  readonly run_id?: string | null;
  readonly instance_id?: string | null;
  readonly submission_outcome?: WorkerCard['submission_outcome'];
};

export type ExportTranscriptOptions = {
  title: string;
  projectName?: string;
  turns: readonly TranscriptTurn[];
  workers?: readonly ExportWorkerSummary[];
  instances?: readonly Pick<AgentInstance, 'instance_id' | 'label' | 'runtime' | 'runtime_label'>[];
};

type NormalizedTurn = {
  speaker: string;
  role: string;
  model: string | null;
  timestamp: string | null;
  state: string | null;
  text: string;
  toolSummary: {
    total: number;
    byKind: Record<string, number>;
  };
};

type NormalizedWorker = {
  taskId: string;
  label: string;
  goal: string;
  status: string;
  revision: number;
  exit: ExportWorkerSummary['exit'];
  submitted: boolean;
  submissionOutcome: ExportWorkerSummary['submission_outcome'] | null;
  summary: string | null;
  artifacts: string[];
  checks: string[];
  remainingWork: string[];
};

const ROLE_FALLBACK: Record<string, string> = {
  user: '用户',
  coordinator: '主控',
  executor: '执行者',
  lab: 'PrismLab',
  assistant: '助手',
};

const ENTRY_KINDS = new Set(['turn', 'message', 'legacy_tool', 'activity', 'summary', 'run']);

function isTranscriptEntry(value: TranscriptTurn): value is TranscriptEntry {
  return typeof value === 'object' && value !== null && 'kind' in value && typeof value.kind === 'string' && ENTRY_KINDS.has(value.kind);
}

function pad2(value: number): string {
  return String(value).padStart(2, '0');
}

function formatFilenameTimestamp(date: Date): string {
  return `${date.getFullYear()}${pad2(date.getMonth() + 1)}${pad2(date.getDate())}-${pad2(date.getHours())}${pad2(date.getMinutes())}`;
}

function formatReadableTimestamp(value: number | string | null | undefined): string | null {
  if (value == null || value === '') return null;
  const date = typeof value === 'number' ? new Date(value) : new Date(value);
  if (Number.isNaN(date.getTime())) {
    return typeof value === 'string' ? value : null;
  }
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

function slugifyTitle(title: string): string {
  const cleaned = title
    .trim()
    .replace(/[\u0000-\u001f<>:"/\\|?*]+/g, ' ')
    .replace(/\s+/g, '-')
    .replace(/-+/g, '-')
    .replace(/^-|-$/g, '')
    .slice(0, 48)
    .replace(/-$/g, '');
  return cleaned || 'conversation';
}

function resolveSpeaker(
  instanceId: string | null | undefined,
  role: string,
  instanceLabels: ReadonlyMap<string, string>,
): string {
  if (role === 'user') return ROLE_FALLBACK.user;
  if (role === 'lab') return ROLE_FALLBACK.lab;
  if (instanceId && instanceLabels.has(instanceId)) {
    return instanceLabels.get(instanceId)!;
  }
  return ROLE_FALLBACK[role] ?? role;
}

function safeMessageText(message: FeedMessage): string {
  if (message.kind === 'tool') return '';
  // Skip machine-only internal resource routing JSON lines from prose text.
  if (message.author === 'lab' && message.kind === 'status' && message.display_text == null) {
    const trimmed = message.text.trim();
    if (trimmed.startsWith('{') && trimmed.includes('"resource_routing"')) return '';
  }
  return stripReferencedConversationsBlock(message.display_text ?? message.text ?? '').trim();
}

function extractTurnContent(
  items: readonly TurnItem[],
  reportSummary: string | null,
  reportDetail: string | null,
  instanceLabels: ReadonlyMap<string, string>,
): { text: string; total: number; byKind: Record<string, number> } {
  const paragraphs: string[] = [];
  const byKind: Record<string, number> = {};
  let total = 0;

  if (reportSummary?.trim()) {
    paragraphs.push(reportSummary.trim());
    if (reportDetail?.trim()) paragraphs.push(reportDetail.trim());
  }

  for (const item of items) {
    if (item.kind === 'text') {
      const text = item.message.text.trim();
      if (text) paragraphs.push(text);
    } else if (item.kind === 'message') {
      const text = safeMessageText(item.message);
      if (!text) continue;
      if (item.message.author === 'user') {
        paragraphs.push(`[用户补充] ${text}`);
      } else if (item.message.author === 'executor') {
        const who = resolveSpeaker(item.message.instance_id, 'executor', instanceLabels);
        paragraphs.push(`[${who}] ${text}`);
      } else {
        paragraphs.push(text);
      }
    } else if (item.kind === 'legacy_tool') {
      total += 1;
      byKind.tool = (byKind.tool ?? 0) + 1;
    } else if (item.kind === 'activity') {
      if (item.activity.kind === 'reasoning') continue;
      const kind = item.activity.kind || 'other';
      total += 1;
      byKind[kind] = (byKind[kind] ?? 0) + 1;
    }
  }

  return { text: paragraphs.join('\n\n'), total, byKind };
}

function normalizeTurns(
  turns: readonly TranscriptTurn[],
  instances?: ExportTranscriptOptions['instances'],
  workers?: ExportTranscriptOptions['workers'],
): NormalizedTurn[] {
  const instanceLabels = new Map<string, string>();
  for (const worker of workers ?? []) {
    if (worker.instance_id && worker.label) {
      instanceLabels.set(worker.instance_id, worker.label);
    }
  }
  for (const instance of instances ?? []) {
    if (instance.instance_id && instance.label) {
      instanceLabels.set(instance.instance_id, instance.label);
    }
  }

  const normalized: NormalizedTurn[] = [];
  for (const entry of turns) {
    if (isTranscriptEntry(entry)) {
      switch (entry.kind) {
        case 'message': {
          const text = safeMessageText(entry.message);
          if (!text) continue;
          normalized.push({
            speaker: resolveSpeaker(entry.message.instance_id, entry.message.author, instanceLabels),
            role: entry.message.author,
            model: null,
            timestamp: formatReadableTimestamp(entry.message.observed_at_ms),
            state: null,
            text,
            toolSummary: { total: 0, byKind: {} },
          });
          break;
        }
        case 'turn': {
          const extracted = extractTurnContent(
            entry.items,
            entry.report?.summary ?? null,
            entry.report?.detail ?? null,
            instanceLabels,
          );
          if (!extracted.text && extracted.total === 0 && !entry.turn.error) continue;
          const failureNote = entry.turn.error
            ? `[轮次失败：${entry.turn.error.category}${entry.turn.error.message ? ` · ${entry.turn.error.message}` : ''}]`
            : '';
          const text = [extracted.text, failureNote].filter(Boolean).join('\n\n');
          normalized.push({
            speaker: resolveSpeaker(entry.turn.instance_id, entry.turn.role, instanceLabels),
            role: entry.turn.role,
            model: entry.turn.observed_model ?? null,
            timestamp: formatReadableTimestamp(entry.turn.started_at_ms ?? entry.turn.ended_at_ms),
            state: entry.turn.state,
            text,
            toolSummary: { total: extracted.total, byKind: extracted.byKind },
          });
          break;
        }
        case 'summary': {
          const text = [entry.report.summary.trim(), entry.report.detail?.trim() ?? ''].filter(Boolean).join('\n\n');
          if (!text) continue;
          normalized.push({
            speaker: resolveSpeaker(entry.report.coordinator_id, 'coordinator', instanceLabels),
            role: 'coordinator',
            model: null,
            timestamp: null,
            state: entry.report.status,
            text,
            toolSummary: { total: 0, byKind: {} },
          });
          break;
        }
        case 'activity': {
          if (entry.activity.kind === 'reasoning') continue;
          const kind = entry.activity.kind || 'other';
          normalized.push({
            speaker: resolveSpeaker(entry.activity.instance_id, entry.activity.role, instanceLabels),
            role: entry.activity.role,
            model: null,
            timestamp: formatReadableTimestamp(entry.activity.started_at_ms ?? entry.activity.ended_at_ms),
            state: entry.activity.status,
            text: '',
            toolSummary: { total: 1, byKind: { [kind]: 1 } },
          });
          break;
        }
        case 'legacy_tool': {
          normalized.push({
            speaker: resolveSpeaker(entry.message.instance_id, entry.message.author, instanceLabels),
            role: entry.message.author,
            model: null,
            timestamp: formatReadableTimestamp(entry.message.observed_at_ms),
            state: null,
            text: '',
            toolSummary: { total: 1, byKind: { tool: 1 } },
          });
          break;
        }
        case 'run':
          // Worker cards are serialized in the dedicated workers summary section.
          break;
      }
      continue;
    }

    const role = entry.role ?? 'assistant';
    const speaker = entry.speaker?.trim() || resolveSpeaker(entry.instanceId, role, instanceLabels);
    const byKind: Record<string, number> = {};
    let total = 0;
    if (entry.toolCounts) {
      for (const [kind, count] of Object.entries(entry.toolCounts)) {
        if (typeof count === 'number' && Number.isFinite(count) && count > 0) {
          const whole = Math.floor(count);
          byKind[kind] = whole;
          total += whole;
        }
      }
    }
    if (typeof entry.toolCount === 'number' && Number.isFinite(entry.toolCount) && entry.toolCount > total) {
      total = Math.floor(entry.toolCount);
    }
    const text = stripReferencedConversationsBlock(entry.text ?? '').trim();
    if (!text && total === 0) continue;
    normalized.push({
      speaker,
      role,
      model: entry.model ?? null,
      timestamp: formatReadableTimestamp(entry.timestamp),
      state: entry.state ?? null,
      text,
      toolSummary: { total, byKind },
    });
  }

  return normalized;
}

function normalizeWorkers(workers?: readonly ExportWorkerSummary[]): NormalizedWorker[] {
  if (!workers?.length) return [];
  return workers.map(worker => ({
    taskId: worker.task_id,
    label: worker.label,
    goal: (worker.current_goal || worker.goal || '').trim(),
    status: worker.status,
    revision: worker.current_revision || worker.revision,
    exit: worker.exit ?? null,
    submitted: Boolean(worker.submitted),
    submissionOutcome: worker.submission_outcome ?? null,
    summary: worker.summary?.trim() ? worker.summary.trim() : null,
    artifacts: [...(worker.artifacts ?? [])],
    checks: [...(worker.checks ?? [])],
    remainingWork: [...(worker.remaining_work ?? [])],
  }));
}

function formatToolSummary(summary: NormalizedTurn['toolSummary']): string | null {
  if (summary.total <= 0) return null;
  const parts = Object.entries(summary.byKind).map(([kind, count]) => `${kind}×${count}`);
  return parts.length
    ? `工具调用 ${summary.total} 次（${parts.join('，')}）`
    : `工具调用 ${summary.total} 次`;
}

function triggerDownload(content: string, mimeType: string, filename: string) {
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = filename;
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 4000);
}

export function exportConversationMarkdown(opts: ExportTranscriptOptions): void {
  const now = new Date();
  const title = opts.title.trim() || '未命名对话';
  const turns = normalizeTurns(opts.turns, opts.instances, opts.workers);
  const workers = normalizeWorkers(opts.workers);

  const lines: string[] = [`# ${title}`, ''];
  if (opts.projectName?.trim()) lines.push(`- 项目：${opts.projectName.trim()}`);
  lines.push(`- 导出时间：${formatReadableTimestamp(now.getTime())}`);
  lines.push(`- 对话记录：${turns.length} 条`);
  if (workers.length) lines.push(`- 任务摘要：${workers.length} 项`);
  lines.push('');

  if (turns.length) {
    lines.push('## 对话记录', '');
    for (const turn of turns) {
      const meta = [
        turn.model ? `模型 ${turn.model}` : null,
        turn.timestamp,
        turn.state && turn.state !== 'completed' ? `状态 ${turn.state}` : null,
        formatToolSummary(turn.toolSummary),
      ].filter(Boolean);
      lines.push(`### ${turn.speaker}${meta.length ? ` · ${meta.join(' · ')}` : ''}`, '');
      if (turn.text) {
        lines.push(turn.text, '');
      }
    }
  }

  if (workers.length) {
    lines.push('## 任务与执行摘要', '');
    for (const worker of workers) {
      lines.push(`### ${worker.goal || worker.taskId}`, '');
      const meta = [
        `执行者：${worker.label}`,
        `状态：${worker.status}`,
        `修订：r${worker.revision}`,
        worker.exit ? `退出：${worker.exit}` : null,
        worker.submissionOutcome ? `提交结论：${worker.submissionOutcome}` : null,
      ].filter(Boolean);
      lines.push(`- ${meta.join(' | ')}`);
      if (worker.summary) lines.push(`- 摘要：${worker.summary}`);
      if (worker.artifacts.length) lines.push(`- 产物：${worker.artifacts.join('，')}`);
      if (worker.checks.length) lines.push(`- 检查：${worker.checks.join('，')}`);
      if (worker.remainingWork.length) lines.push(`- 剩余工作：${worker.remainingWork.join('；')}`);
      lines.push('');
    }
  }

  const filename = `${slugifyTitle(title)}-${formatFilenameTimestamp(now)}.md`;
  triggerDownload(lines.join('\n'), 'text/markdown;charset=utf-8', filename);
  publishToast({ message: '已导出对话记录', tone: 'success' });
}

export function exportConversationJson(opts: ExportTranscriptOptions): void {
  const now = new Date();
  const title = opts.title.trim() || '未命名对话';
  const turns = normalizeTurns(opts.turns, opts.instances, opts.workers);
  const workers = normalizeWorkers(opts.workers);

  const payload = {
    schemaVersion: 1,
    exportedAt: now.toISOString(),
    title,
    ...(opts.projectName?.trim() ? { projectName: opts.projectName.trim() } : {}),
    turns,
    workers,
  };

  const filename = `${slugifyTitle(title)}-${formatFilenameTimestamp(now)}.json`;
  triggerDownload(JSON.stringify(payload, null, 2), 'application/json;charset=utf-8', filename);
  publishToast({ message: '已导出对话记录', tone: 'success' });
}
