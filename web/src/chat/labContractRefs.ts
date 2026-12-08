/**
 * Pure parser & metadata helpers for PrismLab internal collaboration contract
 * references (`task-*`, `run-*`, `auto-<runtime>`, `instance-*`, `approval-*`,
 * `question-*`, `sub-*`, `mat-*`, `call-turn-*`, and unambiguous contract
 * status tokens) so assistant prose upgrades opaque contract IDs into crisp
 * interactive icon chips / links without touching fenced code, math, or URLs.
 */

export type LabContractKind =
  | 'task'
  | 'run'
  | 'instance'
  | 'approval'
  | 'question'
  | 'submission'
  | 'material'
  | 'call_turn'
  | 'status';

export type LabContractRef = {
  kind: LabContractKind;
  id: string;
};

export type LabContractSegment =
  | { kind: 'text'; value: string }
  | { kind: 'contract'; ref: LabContractRef; raw: string };

export type LabStatusTone = 'neutral' | 'running' | 'accent' | 'success' | 'warning' | 'danger';

export type LabStatusMeta = {
  label: string;
  tone: LabStatusTone;
};

/** Known PrismLab catalog/native runtime IDs that appear in `auto-<runtime>` instance IDs. */
const KNOWN_AUTO_RUNTIMES = [
  'claude',
  'codex',
  'opencode',
  'pi',
  'omp',
  'gemini',
  'antigravity',
  'hermes',
  'kimi',
  'grok-build',
  'codebuddy',
  'qwen',
  'copilot',
  'mimocode',
  'cline',
  'cursor',
  'devin',
  'junie',
  'kilocode',
  'kiro',
  'mistral',
  'qoder',
  'dsh',
  'goose',
  'amp',
  'minimax-code',
  'poolside',
  'commandcode',
  'glm-acp-agent',
  'stepcode',
  'droid',
  'dimcode',
  'roocode',
  'trae',
  'windsurf',
  'zed',
  'snow',
  'volcengine',
].sort((a, b) => b.length - a.length);

const AUTO_INSTANCE_PATTERN_SRC = `auto-(?:${KNOWN_AUTO_RUNTIMES.map(item => item.replace(/-/g, '\\-')).join('|')})`;

/** Unambiguous multi-word PrismLab contract status tokens safe to upgrade anywhere in prose / inline code. */
export const UNAMBIGUOUS_STATUS_META: Record<string, LabStatusMeta> = {
  awaiting_review: { label: '待验收', tone: 'accent' },
  needs_attention: { label: '待关注', tone: 'warning' },
  task_approved: { label: '已批准', tone: 'success' },
  coordinator_queued: { label: '已回流', tone: 'accent' },
  already_recorded: { label: '已登记', tone: 'success' },
  in_progress: { label: '执行中', tone: 'running' },
  no_change: { label: '无需改动', tone: 'neutral' },
  quota_exceeded: { label: '额度不足', tone: 'danger' },
};

/** Contextual status tokens upgraded only when explicitly labelled (`状态：queued` / `status: queued`). */
export const CONTEXTUAL_STATUS_META: Record<string, LabStatusMeta> = {
  queued: { label: '排队中', tone: 'neutral' },
  pending: { label: '待处理', tone: 'neutral' },
  running: { label: '执行中', tone: 'running' },
  submitted: { label: '已提交', tone: 'accent' },
  completed: { label: '已完成', tone: 'success' },
  done: { label: '已完成', tone: 'success' },
  blocked: { label: '已阻塞', tone: 'warning' },
  paused: { label: '已暂停', tone: 'warning' },
  failed: { label: '执行失败', tone: 'danger' },
  cancelled: { label: '已取消', tone: 'danger' },
  canceled: { label: '已取消', tone: 'danger' },
  ...UNAMBIGUOUS_STATUS_META,
};

export function statusMeta(value: string): LabStatusMeta | null {
  return CONTEXTUAL_STATUS_META[value.trim().toLowerCase()] ?? null;
}

const VALID_KINDS = new Set<LabContractKind>([
  'task',
  'run',
  'instance',
  'approval',
  'question',
  'submission',
  'material',
  'call_turn',
  'status',
]);

const EXACT_TASK_RE = /^(?:task-(?:call-turn|turn|plan|user|step|msg|review|check|direct)-[a-z0-9][a-z0-9_-]{2,}|task-[0-9a-f]{12,}[a-z0-9_-]*)$/i;
const EXACT_RUN_RE = /^(?:run-(?:call-turn|turn|plan|user|step|msg|review|check|direct)-[a-z0-9][a-z0-9_-]{2,}|run-[0-9a-f]{12,}[a-z0-9_-]*)$/i;
const EXACT_INSTANCE_RE = new RegExp(`^(?:${AUTO_INSTANCE_PATTERN_SRC}|instance-[a-z0-9][a-z0-9_-]{5,})$`, 'i');
const EXACT_APPROVAL_RE = /^approval-[a-z0-9][a-z0-9_-]{5,}$/i;
const EXACT_QUESTION_RE = /^question-[a-z0-9][a-z0-9_-]{5,}$/i;
const EXACT_SUBMISSION_RE = /^(?:sub|submission)-[a-z0-9][a-z0-9_-]{5,}$/i;
const EXACT_MATERIAL_RE = /^(?:mat|material)-[a-z0-9][a-z0-9_-]{5,}$/i;
const EXACT_CALL_TURN_RE = /^call-turn-[0-9a-f]{12,}[a-z0-9_-]*$/i;

const EXTERNAL_URL_RE = /\b(?:https?|ftp|file|ssh|ws|wss):\/\/[^\s<>()"'\]）】》」』]+/gi;

const UNAMBIGUOUS_STATUS_SRC = Object.keys(UNAMBIGUOUS_STATUS_META).join('|');
const CONTEXTUAL_STATUS_SRC = Object.keys(CONTEXTUAL_STATUS_META).join('|');

// Primary token matcher (does not match inside URLs, paths, or longer alphanumeric identifiers).
const CONTRACT_TOKEN_RE = new RegExp(
  `(?<![A-Za-z0-9_./\\\\-])(` +
    `task-(?:call-turn|turn|plan|user|step|msg|review|check|direct)-[a-z0-9][a-z0-9_-]{2,}` +
    `|task-[0-9a-f]{12,}[a-z0-9_-]*` +
    `|run-(?:call-turn|turn|plan|user|step|msg|review|check|direct)-[a-z0-9][a-z0-9_-]{2,}` +
    `|run-[0-9a-f]{12,}[a-z0-9_-]*` +
    `|${AUTO_INSTANCE_PATTERN_SRC}` +
    `|instance-[a-z0-9][a-z0-9_-]{5,}` +
    `|approval-[a-z0-9][a-z0-9_-]{5,}` +
    `|question-[a-z0-9][a-z0-9_-]{5,}` +
    `|(?:sub|submission)-[a-z0-9][a-z0-9_-]{5,}` +
    `|(?:mat|material)-[a-z0-9][a-z0-9_-]{5,}` +
    `|call-turn-[0-9a-f]{12,}[a-z0-9_-]*` +
    `|${UNAMBIGUOUS_STATUS_SRC}` +
  `)(?![A-Za-z0-9_-]|\\/[A-Za-z0-9_-]|\\.[A-Za-z0-9_-])`,
  'gi',
);

// Matches explicit `状态：queued` / `status: running` without touching arbitrary prose words.
const LABELLED_STATUS_RE = new RegExp(
  `((?:状态|当前状态|任务状态|运行状态|status)\\s*[:：]\\s*)(${CONTEXTUAL_STATUS_SRC})(?![A-Za-z0-9_-])`,
  'gi',
);

export function buildLabContractUri(ref: LabContractRef): string {
  return `prismlab://contract/${ref.kind}/${encodeURIComponent(ref.id)}`;
}

export function parseLabContractUri(href: string): LabContractRef | null {
  const trimmed = href.trim();
  if (!trimmed.startsWith('prismlab://contract/')) return null;
  const rest = trimmed.slice('prismlab://contract/'.length);
  const slash = rest.indexOf('/');
  if (slash <= 0 || slash === rest.length - 1) return null;
  const kind = rest.slice(0, slash) as LabContractKind;
  if (!VALID_KINDS.has(kind)) return null;
  let id: string;
  try {
    id = decodeURIComponent(rest.slice(slash + 1)).trim();
  } catch {
    return null;
  }
  if (!id || id.length > 256 || /[\u0000-\u001f\u007f]/.test(id)) return null;
  return { kind, id };
}

/** Classifies a standalone inline token (for example an inline code span). */
export function classifyLabContractToken(raw: string): LabContractRef | null {
  const value = raw.trim();
  if (!value || value.length > 256 || /\s/.test(value)) return null;
  if (EXACT_TASK_RE.test(value)) return { kind: 'task', id: value };
  if (EXACT_RUN_RE.test(value)) return { kind: 'run', id: value };
  if (EXACT_INSTANCE_RE.test(value)) return { kind: 'instance', id: value };
  if (EXACT_APPROVAL_RE.test(value)) return { kind: 'approval', id: value };
  if (EXACT_QUESTION_RE.test(value)) return { kind: 'question', id: value };
  if (EXACT_SUBMISSION_RE.test(value)) return { kind: 'submission', id: value };
  if (EXACT_MATERIAL_RE.test(value)) return { kind: 'material', id: value };
  if (EXACT_CALL_TURN_RE.test(value)) return { kind: 'call_turn', id: value };
  if (Object.prototype.hasOwnProperty.call(UNAMBIGUOUS_STATUS_META, value.toLowerCase())) {
    return { kind: 'status', id: value.toLowerCase() };
  }
  return null;
}

/** Extracts the runtime slug from an `auto-<runtime>` instance ID, if applicable. */
export function runtimeFromAutoInstanceId(instanceId: string): string | null {
  const lower = instanceId.trim().toLowerCase();
  if (!lower.startsWith('auto-')) return null;
  const runtime = lower.slice(5);
  return KNOWN_AUTO_RUNTIMES.includes(runtime) ? runtime : null;
}

/** Compact readable suffix for long PrismLab generated IDs (full ID stays in tooltip / copy). */
export function formatShortContractId(kind: LabContractKind, id: string): string {
  const trimmed = id.trim();
  // e.g. `task-call-turn-0123456789abcdef0123456789abcdef-13-i0` -> `#13-i0`
  const indexedTail = /-(\d+-i\d+)$/i.exec(trimmed);
  if (indexedTail) return `#${indexedTail[1]}`;
  const turnTail = /-([0-9a-f]{4,})[0-9a-f]*-(\d+)$/i.exec(trimmed);
  if (turnTail) return `#${turnTail[1].slice(0, 4)}-${turnTail[2]}`;
  if (kind === 'instance') return trimmed;
  const parts = trimmed.split('-').filter(Boolean);
  const last = parts.at(-1) ?? trimmed;
  if (last.length >= 6) return `#${last.slice(0, 6)}`;
  return trimmed.length > 14 ? `#${trimmed.slice(-8)}` : `#${trimmed}`;
}

function findUrlRanges(text: string): Array<[number, number]> {
  if (!text.includes('://')) return [];
  const ranges: Array<[number, number]> = [];
  const pattern = new RegExp(EXTERNAL_URL_RE.source, EXTERNAL_URL_RE.flags);
  for (const match of text.matchAll(pattern)) {
    const start = match.index ?? 0;
    ranges.push([start, start + match[0].length]);
  }
  return ranges;
}

function insideRanges(start: number, end: number, ranges: ReadonlyArray<[number, number]>): boolean {
  return ranges.some(([rStart, rEnd]) => start < rEnd && end > rStart);
}

/**
 * Splits a markdown prose text node into plain text + structured PrismLab
 * contract spans (task, run, instance, approval, question, submission,
 * material, call-turn, and contract status badges).
 */
export function splitTextWithLabContracts(text: string): LabContractSegment[] {
  if (!text) return [];
  const urlRanges = findUrlRanges(text);

  type Span = { start: number; end: number; ref: LabContractRef; raw: string };
  const spans: Span[] = [];

  const tokenRe = new RegExp(CONTRACT_TOKEN_RE.source, CONTRACT_TOKEN_RE.flags);
  for (const match of text.matchAll(tokenRe)) {
    const raw = match[1];
    const start = match.index ?? 0;
    const end = start + raw.length;
    if (insideRanges(start, end, urlRanges)) continue;
    const ref = classifyLabContractToken(raw);
    if (!ref) continue;
    spans.push({ start, end, ref, raw });
  }

  const statusRe = new RegExp(LABELLED_STATUS_RE.source, LABELLED_STATUS_RE.flags);
  for (const match of text.matchAll(statusRe)) {
    const prefix = match[1];
    const rawStatus = match[2];
    const start = (match.index ?? 0) + prefix.length;
    const end = start + rawStatus.length;
    if (insideRanges(start, end, urlRanges)) continue;
    if (spans.some(existing => start < existing.end && end > existing.start)) continue;
    spans.push({
      start,
      end,
      ref: { kind: 'status', id: rawStatus.toLowerCase() },
      raw: rawStatus,
    });
  }

  if (spans.length === 0) return [{ kind: 'text', value: text }];
  spans.sort((a, b) => a.start - b.start);

  const segments: LabContractSegment[] = [];
  let cursor = 0;
  for (const span of spans) {
    if (span.start < cursor) continue;
    if (span.start > cursor) {
      segments.push({ kind: 'text', value: text.slice(cursor, span.start) });
    }
    segments.push({ kind: 'contract', ref: span.ref, raw: span.raw });
    cursor = span.end;
  }
  if (cursor < text.length) {
    segments.push({ kind: 'text', value: text.slice(cursor) });
  }
  return segments;
}

/** Quick pre-check to skip AST scanning on text nodes that cannot match any contract token. */
export function mayContainLabContract(text: string): boolean {
  const lower = text.toLowerCase();
  return (
    lower.includes('task-')
    || lower.includes('run-')
    || lower.includes('auto-')
    || lower.includes('instance-')
    || lower.includes('approval-')
    || lower.includes('question-')
    || lower.includes('sub-')
    || lower.includes('submission-')
    || lower.includes('mat-')
    || lower.includes('material-')
    || lower.includes('call-turn-')
    || lower.includes('awaiting_review')
    || lower.includes('needs_attention')
    || lower.includes('task_approved')
    || lower.includes('coordinator_queued')
    || lower.includes('already_recorded')
    || lower.includes('in_progress')
    || lower.includes('no_change')
    || lower.includes('quota_exceeded')
    || lower.includes('状态')
    || lower.includes('status')
  );
}
