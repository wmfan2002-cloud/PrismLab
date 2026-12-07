import { Fragment, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from 'react';
import { FileDiff, MessageSquare, Pencil, Plus, Send, Trash2, X } from 'lucide-react';
import { Notice, errorDetail } from '../ui';

export type DiffLineKind = 'hunk' | 'add' | 'del' | 'context' | 'meta';

export type UnifiedDiffLine = {
  id: string;
  kind: DiffLineKind;
  oldLine: number | null;
  newLine: number | null;
  text: string;
};

export type DiffReviewSeverity = 'suggestion' | 'issue' | 'blocker';

export const DIFF_REVIEW_SEVERITY_LABELS: Readonly<Record<DiffReviewSeverity, string>> = {
  suggestion: '建议',
  issue: '问题',
  blocker: '阻塞',
};

const SEVERITY_ORDER: readonly DiffReviewSeverity[] = ['suggestion', 'issue', 'blocker'];

export type DiffInlineReviewDraft = {
  id: string;
  startLine: number;
  endLine: number;
  side?: 'new' | 'old';
  anchorRowId?: string;
  startRowIndex?: number;
  endRowIndex?: number;
  excerpt: string;
  comment: string;
  severity?: DiffReviewSeverity;
};

export type DiffReviewTarget = {
  id: string;
  label: string;
};

export type DiffInlineReviewSubmitPayload = {
  markdown: string;
  drafts: DiffInlineReviewDraft[];
  targetId: string;
};

export type DiffInlineReviewProps = {
  filePath: string;
  diffText: string;
  drafts?: readonly DiffInlineReviewDraft[];
  onDraftsChange?: (drafts: DiffInlineReviewDraft[]) => void;
  targets?: readonly DiffReviewTarget[];
  defaultTargetId?: string;
  onSubmitReview?: (payload: DiffInlineReviewSubmitPayload) => string | void | Promise<string | void>;
  clearOnSubmit?: boolean;
  disabled?: boolean;
  className?: string;
};

function isPromiseLike<T>(value: T | PromiseLike<T>): value is PromiseLike<T> {
  return typeof value === 'object' && value !== null && typeof (value as PromiseLike<T>).then === 'function';
}

const DEFAULT_TARGETS: readonly DiffReviewTarget[] = [
  { id: 'coordinator', label: '发送给主控' },
];

const MAX_EXCERPT_LINES = 8;
const HUNK_HEADER_RE = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/;
const FILE_META_PREFIXES = [
  'diff ',
  'index ',
  'old mode ',
  'new mode ',
  'deleted file mode ',
  'new file mode ',
  'copy from ',
  'copy to ',
  'rename from ',
  'rename to ',
  'similarity index ',
  'dissimilarity index ',
  'Binary files ',
] as const;

const LINE_SIGN: Record<DiffLineKind, string> = {
  add: '+',
  del: '-',
  context: ' ',
  hunk: '',
  meta: '',
};

/**
 * Pure parser for standard unified diff text.
 * Falls back gracefully to numbered context rows for plain text or malformed diffs without throwing.
 */
export function parseUnifiedDiffLines(diffText: string): UnifiedDiffLine[] {
  if (!diffText) return [];

  const normalized = diffText.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  const raw = normalized.split('\n');
  if (raw.at(-1) === '') raw.pop();
  if (raw.length === 0) return [];

  const hasValidHunk = raw.some(line => HUNK_HEADER_RE.test(line));
  if (!hasValidHunk) {
    return raw.map((line, index) => ({
      id: `diff-line-${index}`,
      kind: 'context' as const,
      oldLine: index + 1,
      newLine: index + 1,
      text: line,
    }));
  }

  const rows: UnifiedDiffLine[] = [];
  let oldLine = 0;
  let newLine = 0;
  let inHunk = false;

  for (let index = 0; index < raw.length; index += 1) {
    const line = raw[index];
    const id = `diff-line-${index}`;

    const hunk = HUNK_HEADER_RE.exec(line);
    if (hunk) {
      oldLine = Number(hunk[1]);
      newLine = Number(hunk[2]);
      inHunk = true;
      rows.push({ id, kind: 'hunk', oldLine: null, newLine: null, text: line });
      continue;
    }

    if (FILE_META_PREFIXES.some(prefix => line.startsWith(prefix))) {
      inHunk = false;
      rows.push({ id, kind: 'meta', oldLine: null, newLine: null, text: line });
      continue;
    }

    if (!inHunk && (line.startsWith('--- ') || line.startsWith('+++ '))) {
      rows.push({ id, kind: 'meta', oldLine: null, newLine: null, text: line });
      continue;
    }

    if (line.startsWith('\\')) {
      rows.push({ id, kind: 'meta', oldLine: null, newLine: null, text: line });
      continue;
    }

    if (inHunk && line.startsWith('+')) {
      rows.push({ id, kind: 'add', oldLine: null, newLine: newLine++, text: line.slice(1) });
      continue;
    }

    if (inHunk && line.startsWith('-')) {
      rows.push({ id, kind: 'del', oldLine: oldLine++, newLine: null, text: line.slice(1) });
      continue;
    }

    if (inHunk) {
      rows.push({
        id,
        kind: 'context',
        oldLine: oldLine++,
        newLine: newLine++,
        text: line.startsWith(' ') ? line.slice(1) : line,
      });
      continue;
    }

    rows.push({ id, kind: 'context', oldLine: null, newLine: null, text: line });
  }

  return rows;
}

function isCommentableRow(row: UnifiedDiffLine): boolean {
  return (row.kind === 'add' || row.kind === 'del' || row.kind === 'context')
    && (row.newLine !== null || row.oldLine !== null);
}

function primaryLineNumber(row: UnifiedDiffLine): number | null {
  if (row.kind === 'del') return row.oldLine ?? row.newLine;
  return row.newLine ?? row.oldLine;
}

function longestBacktickRun(value: string): number {
  let max = 0;
  for (const match of value.matchAll(/`+/g)) {
    if (match[0].length > max) max = match[0].length;
  }
  return max;
}

function formatInlineCode(value: string): string {
  const ticks = '`'.repeat(longestBacktickRun(value) + 1);
  const needsSpace = value.startsWith('`') || value.endsWith('`');
  return needsSpace ? `${ticks} ${value} ${ticks}` : `${ticks}${value}${ticks}`;
}

export function formatLineAnchor(startLine: number, endLine: number): string {
  const low = Math.min(startLine, endLine);
  const high = Math.max(startLine, endLine);
  return low === high ? `L${low}` : `L${low}-L${high}`;
}

function buildRangeSnapshot(
  rows: readonly UnifiedDiffLine[],
  startRowIndex: number,
  endRowIndex: number,
): {
  startLine: number;
  endLine: number;
  side: 'new' | 'old';
  startRowIndex: number;
  endRowIndex: number;
  anchorRowId: string;
  excerpt: string;
  totalSelectedCodeLines: number;
} {
  const low = Math.max(0, Math.min(startRowIndex, endRowIndex));
  const high = Math.min(rows.length - 1, Math.max(startRowIndex, endRowIndex));

  const selectedEntries: Array<{ row: UnifiedDiffLine; index: number }> = [];
  for (let i = low; i <= high; i += 1) {
    const row = rows[i];
    if (row && isCommentableRow(row)) {
      selectedEntries.push({ row, index: i });
    }
  }

  const allDeleted = selectedEntries.length > 0 && selectedEntries.every(entry => entry.row.kind === 'del');
  const side: 'new' | 'old' = allDeleted ? 'old' : 'new';

  const lineNumbers = selectedEntries
    .map(entry => (side === 'old' ? entry.row.oldLine : (entry.row.newLine ?? entry.row.oldLine)))
    .filter((num): num is number => num !== null);

  const startLine = lineNumbers.length > 0 ? Math.min(...lineNumbers) : 1;
  const endLine = lineNumbers.length > 0 ? Math.max(...lineNumbers) : startLine;

  const excerptLines = selectedEntries
    .slice(0, MAX_EXCERPT_LINES)
    .map(({ row }) => `${LINE_SIGN[row.kind]}${row.text}`);

  const anchorEntry = selectedEntries[selectedEntries.length - 1];
  return {
    startLine,
    endLine,
    side,
    startRowIndex: selectedEntries[0]?.index ?? low,
    endRowIndex: anchorEntry?.index ?? high,
    anchorRowId: anchorEntry?.row.id ?? rows[high]?.id ?? `diff-line-${high}`,
    excerpt: excerptLines.join('\n'),
    totalSelectedCodeLines: selectedEntries.length,
  };
}

function resolveDraftRowBounds(
  rows: readonly UnifiedDiffLine[],
  draft: DiffInlineReviewDraft,
): { startRowIndex: number; endRowIndex: number } | null {
  if (
    typeof draft.startRowIndex === 'number'
    && typeof draft.endRowIndex === 'number'
    && draft.startRowIndex >= 0
    && draft.endRowIndex >= 0
    && draft.startRowIndex < rows.length
    && draft.endRowIndex < rows.length
  ) {
    const low = Math.min(draft.startRowIndex, draft.endRowIndex);
    const high = Math.max(draft.startRowIndex, draft.endRowIndex);
    return { startRowIndex: low, endRowIndex: high };
  }

  const lowLine = Math.min(draft.startLine, draft.endLine);
  const highLine = Math.max(draft.startLine, draft.endLine);
  const matchedIndices: number[] = [];

  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i];
    if (!isCommentableRow(row)) continue;
    const candidate = draft.side === 'old'
      ? (row.kind === 'del' ? row.oldLine : null)
      : (row.kind === 'del' ? null : row.newLine);
    if (candidate !== null && candidate >= lowLine && candidate <= highLine) {
      matchedIndices.push(i);
    }
  }

  if (matchedIndices.length === 0) {
    for (let i = 0; i < rows.length; i += 1) {
      const row = rows[i];
      if (!isCommentableRow(row)) continue;
      const fallback = primaryLineNumber(row);
      if (fallback !== null && fallback >= lowLine && fallback <= highLine) {
        matchedIndices.push(i);
      }
    }
  }

  if (matchedIndices.length === 0) {
    if (draft.anchorRowId) {
      const exactIdx = rows.findIndex(row => row.id === draft.anchorRowId);
      if (exactIdx >= 0) return { startRowIndex: exactIdx, endRowIndex: exactIdx };
    }
    const firstCodeIdx = rows.findIndex(isCommentableRow);
    return firstCodeIdx >= 0 ? { startRowIndex: firstCodeIdx, endRowIndex: firstCodeIdx } : null;
  }

  return {
    startRowIndex: matchedIndices[0],
    endRowIndex: matchedIndices[matchedIndices.length - 1],
  };
}

/**
 * Formats queued inline diff review drafts into crisp, auditable Markdown
 * with exact file path, line/range anchor (`L12` or `L12-L18`), severity badge,
 * quoted diff snippet, and user comment.
 */
export function formatDiffReviewMarkdown(
  filePath: string,
  drafts: readonly DiffInlineReviewDraft[],
): string {
  if (drafts.length === 0) return '';

  const header = `### 代码评审意见：${formatInlineCode(filePath)}（共 ${drafts.length} 条）`;
  const blocks = drafts.map((draft, index) => {
    const anchor = formatLineAnchor(draft.startLine, draft.endLine);
    const location = `${filePath}:${anchor}`;
    const sideHint = draft.side === 'old' ? '（旧版本）' : '';
    const severityBadge = draft.severity
      ? ` · **[${DIFF_REVIEW_SEVERITY_LABELS[draft.severity]}]**`
      : '';

    const parts: string[] = [
      `${index + 1}. **${formatInlineCode(location)}**${sideHint}${severityBadge}`,
    ];

    const snippet = draft.excerpt.replace(/\r\n/g, '\n').trimEnd();
    if (snippet.length > 0) {
      const fence = '`'.repeat(Math.max(3, longestBacktickRun(snippet) + 1));
      parts.push(`${fence}diff\n${snippet}\n${fence}`);
    }

    parts.push(draft.comment.trim());
    return parts.join('\n\n');
  });

  return `${header}\n\n${blocks.join('\n\n')}`;
}

type ComposerState = {
  editingDraftId: string | null;
  anchorRowIndex: number;
  startRowIndex: number;
  endRowIndex: number;
  comment: string;
  severity?: DiffReviewSeverity;
};

/**
 * Precision desktop-grade unified diff inline reviewer.
 * Supports dual line gutters, hover/focus `+` commenting, Shift+Click range selection,
 * IME-safe Ctrl/Cmd+Enter saving, Esc cancellation, severity tagging, draft queue jump/highlight,
 * controlled/uncontrolled drafts, and batch Markdown submission.
 */
export function DiffInlineReview({
  filePath,
  diffText,
  drafts: controlledDrafts,
  onDraftsChange,
  targets,
  defaultTargetId,
  onSubmitReview,
  clearOnSubmit = false,
  disabled = false,
  className,
}: DiffInlineReviewProps) {
  const rows = useMemo(() => parseUnifiedDiffLines(diffText), [diffText]);
  const diffStats = useMemo(() => {
    let additions = 0;
    let deletions = 0;
    for (const row of rows) {
      if (row.kind === 'add') additions += 1;
      else if (row.kind === 'del') deletions += 1;
    }
    return { additions, deletions };
  }, [rows]);

  const effectiveTargets = useMemo<readonly DiffReviewTarget[]>(
    () => (targets && targets.length > 0 ? targets : DEFAULT_TARGETS),
    [targets],
  );

  const isControlled = controlledDrafts !== undefined;
  const [uncontrolledDrafts, setUncontrolledDrafts] = useState<DiffInlineReviewDraft[]>([]);
  const activeDrafts = useMemo(
    () => (isControlled ? [...controlledDrafts] : uncontrolledDrafts),
    [isControlled, controlledDrafts, uncontrolledDrafts],
  );

  const [selectedTargetId, setSelectedTargetId] = useState<string>(
    () => defaultTargetId ?? effectiveTargets[0].id,
  );
  const [composer, setComposer] = useState<ComposerState | null>(null);
  const [lastAnchorRowIndex, setLastAnchorRowIndex] = useState<number | null>(null);
  const [highlightedDraftId, setHighlightedDraftId] = useState<string | null>(null);
  const [submittedNotice, setSubmittedNotice] = useState<string | null>(null);
  const [submitError, setSubmitError] = useState<{ summary: string; detail: string } | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const nextIdSeq = useRef(1);
  const rowRefs = useRef(new Map<number, HTMLTableRowElement>());
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const resolvedTargetId = useMemo(() => {
    if (effectiveTargets.some(target => target.id === selectedTargetId)) return selectedTargetId;
    if (defaultTargetId && effectiveTargets.some(target => target.id === defaultTargetId)) return defaultTargetId;
    return effectiveTargets[0].id;
  }, [effectiveTargets, selectedTargetId, defaultTargetId]);

  useEffect(() => {
    if (composer && textareaRef.current) {
      textareaRef.current.focus();
    }
  }, [composer?.anchorRowIndex, composer?.editingDraftId]);

  const draftPlacements = useMemo(() => {
    const byEndRow = new Map<number, DiffInlineReviewDraft[]>();
    const boundsByDraftId = new Map<string, { startRowIndex: number; endRowIndex: number }>();
    const draftCoveredRows = new Set<number>();

    for (const draft of activeDrafts) {
      const bounds = resolveDraftRowBounds(rows, draft);
      if (!bounds) continue;
      boundsByDraftId.set(draft.id, bounds);
      const list = byEndRow.get(bounds.endRowIndex) ?? [];
      list.push(draft);
      byEndRow.set(bounds.endRowIndex, list);
      for (let idx = bounds.startRowIndex; idx <= bounds.endRowIndex; idx += 1) {
        if (rows[idx] && isCommentableRow(rows[idx])) {
          draftCoveredRows.add(idx);
        }
      }
    }

    return { byEndRow, boundsByDraftId, draftCoveredRows };
  }, [activeDrafts, rows]);

  const highlightedBounds = highlightedDraftId
    ? draftPlacements.boundsByDraftId.get(highlightedDraftId) ?? null
    : null;

  const composerSnapshot = useMemo(() => {
    if (!composer) return null;
    return buildRangeSnapshot(rows, composer.startRowIndex, composer.endRowIndex);
  }, [composer, rows]);

  function commitDrafts(next: DiffInlineReviewDraft[]) {
    if (!isControlled) {
      setUncontrolledDrafts(next);
    }
    onDraftsChange?.(next);
    setSubmittedNotice(null);
    setSubmitError(null);
  }

  function openOrExtendRange(rowIndex: number, shiftKey: boolean) {
    if (disabled || submitting) return;
    const targetRow = rows[rowIndex];
    if (!targetRow || !isCommentableRow(targetRow)) return;

    setSubmittedNotice(null);
    setSubmitError(null);

    if (shiftKey) {
      const baseAnchor = composer ? composer.anchorRowIndex : lastAnchorRowIndex;
      if (baseAnchor !== null) {
        const startRowIndex = Math.min(baseAnchor, rowIndex);
        const endRowIndex = Math.max(baseAnchor, rowIndex);
        setComposer(prev => ({
          editingDraftId: prev?.editingDraftId ?? null,
          anchorRowIndex: baseAnchor,
          startRowIndex,
          endRowIndex,
          comment: prev?.comment ?? '',
          severity: prev?.severity,
        }));
        return;
      }
    }

    setLastAnchorRowIndex(rowIndex);
    setComposer({
      editingDraftId: null,
      anchorRowIndex: rowIndex,
      startRowIndex: rowIndex,
      endRowIndex: rowIndex,
      comment: '',
      severity: undefined,
    });
  }

  function handleLineTriggerClick(event: MouseEvent<HTMLButtonElement>, rowIndex: number) {
    event.stopPropagation();
    if (event.shiftKey) event.preventDefault();
    openOrExtendRange(rowIndex, event.shiftKey);
  }

  function handleCodeRowClick(event: MouseEvent<HTMLTableRowElement>, rowIndex: number) {
    if (disabled) return;
    const row = rows[rowIndex];
    if (!row || !isCommentableRow(row)) return;
    if (event.shiftKey && (composer !== null || lastAnchorRowIndex !== null)) {
      event.preventDefault();
      openOrExtendRange(rowIndex, true);
    }
  }

  function handleGutterClick(event: MouseEvent<HTMLTableCellElement>, rowIndex: number) {
    if (disabled) return;
    const row = rows[rowIndex];
    if (!row || !isCommentableRow(row)) return;
    event.stopPropagation();
    if (event.shiftKey) {
      event.preventDefault();
      openOrExtendRange(rowIndex, true);
      return;
    }
    setLastAnchorRowIndex(rowIndex);
  }

  function saveComposerDraft() {
    if (disabled || submitting || !composer || !composerSnapshot) return;
    const trimmed = composer.comment.trim();
    if (!trimmed) return;

    const draftPayload: DiffInlineReviewDraft = {
      id: composer.editingDraftId ?? `review-draft-${nextIdSeq.current++}`,
      startLine: composerSnapshot.startLine,
      endLine: composerSnapshot.endLine,
      side: composerSnapshot.side,
      anchorRowId: composerSnapshot.anchorRowId,
      startRowIndex: composerSnapshot.startRowIndex,
      endRowIndex: composerSnapshot.endRowIndex,
      excerpt: composerSnapshot.excerpt,
      comment: trimmed,
      ...(composer.severity ? { severity: composer.severity } : {}),
    };

    const next = composer.editingDraftId
      ? activeDrafts.map(item => (item.id === composer.editingDraftId ? draftPayload : item))
      : [...activeDrafts, draftPayload];

    commitDrafts(next);
    setHighlightedDraftId(draftPayload.id);
    setLastAnchorRowIndex(composerSnapshot.endRowIndex);
    setComposer(null);
  }

  function cancelComposer() {
    setComposer(null);
  }

  function handleComposerKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;

    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      event.nativeEvent?.stopPropagation?.();
      cancelComposer();
      return;
    }

    if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
      event.preventDefault();
      saveComposerDraft();
    }
  }

  function startEditDraft(draft: DiffInlineReviewDraft) {
    if (disabled || submitting) return;
    const bounds = draftPlacements.boundsByDraftId.get(draft.id);
    if (!bounds) return;
    setHighlightedDraftId(draft.id);
    setLastAnchorRowIndex(bounds.startRowIndex);
    setComposer({
      editingDraftId: draft.id,
      anchorRowIndex: bounds.startRowIndex,
      startRowIndex: bounds.startRowIndex,
      endRowIndex: bounds.endRowIndex,
      comment: draft.comment,
      severity: draft.severity,
    });
  }

  function deleteDraft(draftId: string) {
    if (disabled || submitting) return;
    const next = activeDrafts.filter(item => item.id !== draftId);
    commitDrafts(next);
    if (highlightedDraftId === draftId) setHighlightedDraftId(null);
    if (composer?.editingDraftId === draftId) setComposer(null);
  }

  function highlightDraft(draft: DiffInlineReviewDraft) {
    setHighlightedDraftId(draft.id);
    const bounds = draftPlacements.boundsByDraftId.get(draft.id);
    if (!bounds) return;
    rowRefs.current.get(bounds.startRowIndex)?.scrollIntoView?.({
      block: 'center',
      behavior: 'smooth',
    });
  }

  async function handleSubmitReview() {
    if (disabled || submitting || activeDrafts.length === 0) return;
    const draftsSnapshot = [...activeDrafts];
    const targetId = resolvedTargetId;
    const markdown = formatDiffReviewMarkdown(filePath, draftsSnapshot);
    const targetLabel = effectiveTargets.find(item => item.id === targetId)?.label ?? targetId;

    setSubmitError(null);
    setSubmittedNotice(null);

    const finishSuccess = () => {
      if (clearOnSubmit) {
        commitDrafts([]);
        setHighlightedDraftId(null);
        setComposer(null);
      }
      setSubmittedNotice(`已汇总 ${draftsSnapshot.length} 条评审（${targetLabel}）`);
    };

    const finishFailure = (failure: unknown) => {
      // A caller's own Chinese sentence ("连接已断开…") is shown as is; a thrown error keeps its raw text behind 「详情」.
      if (typeof failure === 'string' && failure.trim()) { setSubmitError({ summary: failure.trim(), detail: '' }); return; }
      setSubmitError({ summary: '评审意见没有发送，请重试。', detail: errorDetail(failure) });
    };

    let rawResult: string | void | Promise<string | void>;
    try {
      rawResult = onSubmitReview?.({
        markdown,
        drafts: draftsSnapshot,
        targetId,
      });
    } catch (failure) {
      finishFailure(failure);
      return;
    }

    if (!isPromiseLike(rawResult)) {
      if (typeof rawResult === 'string' && rawResult.trim().length > 0) {
        finishFailure(rawResult);
        return;
      }
      finishSuccess();
      return;
    }

    setSubmitting(true);
    try {
      const awaited = await rawResult;
      if (!mountedRef.current) return;
      if (typeof awaited === 'string' && awaited.trim().length > 0) {
        finishFailure(awaited);
        return;
      }
      finishSuccess();
    } catch (failure) {
      if (!mountedRef.current) return;
      finishFailure(failure);
    } finally {
      if (mountedRef.current) {
        setSubmitting(false);
      }
    }
  }

  const rootClassName = className ? `diff-inline-review ${className}` : 'diff-inline-review';

  return (
    <section className={rootClassName} aria-label={`${filePath} 行内差异评审`}>
      <header className="diff-inline-review-header">
        <div className="diff-inline-review-file-meta">
          <span className="diff-inline-review-file-title">
            <FileDiff size={14} aria-hidden="true" />
            <code className="diff-inline-review-path" title={filePath}>{filePath}</code>
          </span>
          <span
            className="diff-inline-review-stats"
            aria-label={`新增 ${diffStats.additions} 行，删除 ${diffStats.deletions} 行`}
          >
            <span className="diff-inline-review-stat-add">+{diffStats.additions}</span>
            <span className="diff-inline-review-stat-del">−{diffStats.deletions}</span>
          </span>
          <span
            className="diff-inline-review-draft-badge"
            data-has-drafts={activeDrafts.length > 0 ? 'true' : 'false'}
            role="status"
            aria-live="polite"
          >
            <MessageSquare size={12} aria-hidden="true" />
            <span>{activeDrafts.length} 条草稿</span>
          </span>
        </div>

        <div className="diff-inline-review-controls">
          <label className="diff-inline-review-target-field">
            <span className="sr-only">评审发送对象</span>
            <select
              className="diff-inline-review-target-select"
              aria-label="评审发送对象"
              value={resolvedTargetId}
              disabled={disabled || submitting}
              onChange={event => setSelectedTargetId(event.target.value)}
            >
              {effectiveTargets.map(target => (
                <option key={target.id} value={target.id}>
                  {target.label}
                </option>
              ))}
            </select>
          </label>
          <button
            type="button"
            className="diff-inline-review-submit-btn"
            disabled={disabled || submitting || activeDrafts.length === 0}
            aria-busy={submitting || undefined}
            onClick={() => void handleSubmitReview()}
          >
            <Send size={13} aria-hidden="true" />
            <span>{submitting ? '正在发送评审…' : `汇总发送评审 (${activeDrafts.length})`}</span>
          </button>
        </div>
      </header>

      {submitError && (
        <Notice compact tone="error" role="alert" detail={submitError.detail}>
          {submitError.summary}
        </Notice>
      )}

      {submittedNotice && (
        <p className="diff-inline-review-status" role="status" aria-live="polite">
          {submittedNotice}
        </p>
      )}

      {activeDrafts.length > 0 && (
        <div className="diff-inline-review-queue" role="list" aria-label="待发送评审草稿队列">
          {activeDrafts.map(draft => {
            const anchor = formatLineAnchor(draft.startLine, draft.endLine);
            const isHighlighted = highlightedDraftId === draft.id;
            const preview = draft.comment.replace(/\s+/g, ' ').trim();
            return (
              <div key={draft.id} className="diff-inline-review-queue-item" role="listitem">
                <button
                  type="button"
                  className="diff-inline-review-queue-pill"
                  data-highlighted={isHighlighted ? 'true' : undefined}
                  aria-pressed={isHighlighted}
                  onClick={() => highlightDraft(draft)}
                >
                  <span className="diff-inline-review-queue-anchor">{anchor}</span>
                  {draft.severity && (
                    <span
                      className="diff-inline-review-severity-chip"
                      data-severity={draft.severity}
                    >
                      {DIFF_REVIEW_SEVERITY_LABELS[draft.severity]}
                    </span>
                  )}
                  <span className="diff-inline-review-queue-preview">{preview}</span>
                </button>
              </div>
            );
          })}
        </div>
      )}

      {rows.length === 0 ? (
        <p className="diff-inline-review-empty">当前没有可评审的差异内容。</p>
      ) : (
        <div className="diff-inline-review-scroll" role="region" aria-label={`${filePath} 差异代码区`} tabIndex={0}>
          <table className="diff-inline-review-table">
            <tbody>
              {rows.map((row, rowIndex) => {
                const commentable = isCommentableRow(row);
                const inComposingRange = composer !== null
                  && commentable
                  && rowIndex >= composer.startRowIndex
                  && rowIndex <= composer.endRowIndex;
                const inHighlightedRange = highlightedBounds !== null
                  && commentable
                  && rowIndex >= highlightedBounds.startRowIndex
                  && rowIndex <= highlightedBounds.endRowIndex;
                const hasDraft = draftPlacements.draftCoveredRows.has(rowIndex);
                const rowDrafts = draftPlacements.byEndRow.get(rowIndex) ?? [];
                const showComposerHere = composer !== null && composerSnapshot !== null && composer.endRowIndex === rowIndex;
                const displayLine = primaryLineNumber(row);

                return (
                  <Fragment key={row.id}>
                    <tr
                      ref={element => {
                        if (element) rowRefs.current.set(rowIndex, element);
                        else rowRefs.current.delete(rowIndex);
                      }}
                      className={`diff-inline-review-row is-${row.kind}`}
                      data-row-id={row.id}
                      data-line-kind={row.kind}
                      data-selected={inComposingRange ? 'true' : undefined}
                      data-highlighted={inHighlightedRange ? 'true' : undefined}
                      data-has-draft={hasDraft ? 'true' : undefined}
                      onClick={commentable ? event => handleCodeRowClick(event, rowIndex) : undefined}
                    >
                      {row.kind === 'hunk' || row.kind === 'meta' ? (
                        <td className="diff-inline-review-banner-cell" colSpan={5}>
                          {row.text}
                        </td>
                      ) : (
                        <>
                          <td className="diff-inline-review-action-cell">
                            {commentable && (
                              <button
                                type="button"
                                className="diff-inline-review-add-btn"
                                aria-label={`在第 ${displayLine ?? rowIndex + 1} 行添加评审意见`}
                                title="添加评审意见 · Shift+点击连选多行"
                                disabled={disabled || submitting}
                                onClick={event => handleLineTriggerClick(event, rowIndex)}
                              >
                                <Plus size={12} aria-hidden="true" />
                              </button>
                            )}
                          </td>
                          <td
                            className="diff-inline-review-gutter diff-inline-review-gutter-old"
                            onClick={commentable ? event => handleGutterClick(event, rowIndex) : undefined}
                          >
                            {row.oldLine ?? ''}
                          </td>
                          <td
                            className="diff-inline-review-gutter diff-inline-review-gutter-new"
                            onClick={commentable ? event => handleGutterClick(event, rowIndex) : undefined}
                          >
                            {row.newLine ?? ''}
                          </td>
                          <td className="diff-inline-review-sign" aria-hidden="true">
                            {LINE_SIGN[row.kind]}
                          </td>
                          <td className="diff-inline-review-code">{row.text}</td>
                        </>
                      )}
                    </tr>

                    {showComposerHere && composer && composerSnapshot && (
                      <tr className="diff-inline-review-thread-row">
                        <td colSpan={5}>
                          <div
                            className="diff-inline-review-composer"
                            role="region"
                            aria-label="行内评审草稿编辑区"
                            onKeyDown={handleComposerKeyDown}
                          >
                            <div className="diff-inline-review-composer-head">
                              <span className="diff-inline-review-anchor-tag">
                                {formatLineAnchor(composerSnapshot.startLine, composerSnapshot.endLine)}
                                {composerSnapshot.side === 'old' ? ' · 旧版本' : ''}
                              </span>
                              <span className="diff-inline-review-composer-hint">
                                Shift+点击其他行可调整范围
                              </span>
                              <div className="diff-inline-review-severity-group" role="group" aria-label="严重程度标签">
                                {SEVERITY_ORDER.map(level => {
                                  const selected = composer.severity === level;
                                  return (
                                    <button
                                      key={level}
                                      type="button"
                                      className="diff-inline-review-severity-btn"
                                      data-severity={level}
                                      aria-pressed={selected}
                                      disabled={disabled}
                                      onClick={() => setComposer(prev => (
                                        prev
                                          ? { ...prev, severity: prev.severity === level ? undefined : level }
                                          : null
                                      ))}
                                    >
                                      {DIFF_REVIEW_SEVERITY_LABELS[level]}
                                    </button>
                                  );
                                })}
                              </div>
                            </div>

                            {composerSnapshot.excerpt && (
                              <div className="diff-inline-review-excerpt-wrap">
                                <pre className="diff-inline-review-excerpt"><code>{composerSnapshot.excerpt}</code></pre>
                                {composerSnapshot.totalSelectedCodeLines > MAX_EXCERPT_LINES && (
                                  <span className="diff-inline-review-excerpt-note">
                                    已截取前 {MAX_EXCERPT_LINES} 行（共 {composerSnapshot.totalSelectedCodeLines} 行）
                                  </span>
                                )}
                              </div>
                            )}

                            <textarea
                              ref={textareaRef}
                              className="diff-inline-review-textarea"
                              aria-label="评审意见内容"
                              placeholder="写下针对该代码片段的评审意见…"
                              rows={3}
                              value={composer.comment}
                              disabled={disabled}
                              onChange={event => {
                                const nextText = event.target.value;
                                setComposer(prev => (prev ? { ...prev, comment: nextText } : null));
                              }}
                            />

                            <div className="diff-inline-review-composer-foot">
                              <span className="diff-inline-review-shortcuts">
                                <kbd>Ctrl/Cmd+Enter</kbd> 保存 · <kbd>Esc</kbd> 取消
                              </span>
                              <div className="diff-inline-review-composer-actions">
                                <button
                                  type="button"
                                  className="diff-inline-review-btn"
                                  disabled={disabled}
                                  onClick={cancelComposer}
                                >
                                  <X size={13} aria-hidden="true" />
                                  <span>取消</span>
                                </button>
                                <button
                                  type="button"
                                  className="diff-inline-review-btn is-primary"
                                  disabled={disabled || composer.comment.trim().length === 0}
                                  onClick={saveComposerDraft}
                                >
                                  <span>{composer.editingDraftId ? '更新草稿' : '保存草稿'}</span>
                                </button>
                              </div>
                            </div>
                          </div>
                        </td>
                      </tr>
                    )}

                    {rowDrafts.map(draft => {
                      const anchor = formatLineAnchor(draft.startLine, draft.endLine);
                      const isEditingThis = composer?.editingDraftId === draft.id;
                      if (isEditingThis) return null;
                      const isHighlighted = highlightedDraftId === draft.id;
                      return (
                        <tr key={draft.id} className="diff-inline-review-thread-row">
                          <td colSpan={5}>
                            <article
                              className="diff-inline-review-draft-card"
                              data-draft-id={draft.id}
                              data-highlighted={isHighlighted ? 'true' : undefined}
                            >
                              <div className="diff-inline-review-draft-head">
                                <button
                                  type="button"
                                  className="diff-inline-review-anchor-btn"
                                  title="点击高亮关联代码行"
                                  onClick={() => highlightDraft(draft)}
                                >
                                  {anchor}
                                  {draft.side === 'old' ? ' · 旧版本' : ''}
                                </button>
                                {draft.severity && (
                                  <span
                                    className="diff-inline-review-severity-chip"
                                    data-severity={draft.severity}
                                  >
                                    {DIFF_REVIEW_SEVERITY_LABELS[draft.severity]}
                                  </span>
                                )}
                                <div className="diff-inline-review-draft-actions">
                                  <button
                                    type="button"
                                    className="diff-inline-review-icon-btn"
                                    aria-label={`编辑 ${anchor} 评审草稿`}
                                    disabled={disabled || submitting}
                                    onClick={() => startEditDraft(draft)}
                                  >
                                    <Pencil size={12} aria-hidden="true" />
                                    <span>编辑</span>
                                  </button>
                                  <button
                                    type="button"
                                    className="diff-inline-review-icon-btn is-danger"
                                    aria-label={`删除 ${anchor} 评审草稿`}
                                    disabled={disabled || submitting}
                                    onClick={() => deleteDraft(draft.id)}
                                  >
                                    <Trash2 size={12} aria-hidden="true" />
                                    <span>删除</span>
                                  </button>
                                </div>
                              </div>
                              <p className="diff-inline-review-draft-body">{draft.comment}</p>
                            </article>
                          </td>
                        </tr>
                      );
                    })}
                  </Fragment>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

export default DiffInlineReview;
