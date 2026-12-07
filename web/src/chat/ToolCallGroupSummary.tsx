import { useEffect, useId, useRef, useState } from 'react';
import {
  Check,
  ChevronRight,
  CircleAlert,
  FilePen,
  FileText,
  LoaderCircle,
  Plug,
  Search,
  Terminal,
  Wrench,
  type LucideIcon,
} from 'lucide-react';
import { formatDuration } from './transcript/presentation';

export type ToolCallGroupKind = 'read' | 'edit' | 'command' | 'search' | 'mcp' | 'other';
export type ToolCallGroupStatus = 'running' | 'done' | 'error';

export type ToolCallGroupItem = {
  id: string;
  name: string;
  kind?: ToolCallGroupKind;
  target?: string;
  status: ToolCallGroupStatus;
  durationMs?: number;
};

export type ToolCallGroupSummaryProps = {
  items: readonly ToolCallGroupItem[];
  defaultExpanded?: boolean;
  label?: string;
  onSelectItem?: (item: ToolCallGroupItem) => void;
  className?: string;
};

export type ToolCallGroupBreakdown = {
  kind: ToolCallGroupKind;
  label: string;
  count: number;
};

export type ToolCallGroupStats = {
  total: number;
  runningCount: number;
  errorCount: number;
  doneCount: number;
  hasRunning: boolean;
  hasError: boolean;
  allDone: boolean;
  /** Exact sum when every item reports a finite non-negative durationMs; null otherwise (never fabricated). */
  totalDurationMs: number | null;
  breakdown: ToolCallGroupBreakdown[];
  summaryText: string;
};

const KIND_ORDER: readonly ToolCallGroupKind[] = ['read', 'edit', 'command', 'search', 'mcp', 'other'];

const KIND_META: Record<ToolCallGroupKind, { label: string; icon: LucideIcon }> = {
  read: { label: '读取', icon: FileText },
  edit: { label: '编辑', icon: FilePen },
  command: { label: '命令', icon: Terminal },
  search: { label: '搜索', icon: Search },
  mcp: { label: 'MCP', icon: Plug },
  other: { label: '其他', icon: Wrench },
};

const STATUS_LABEL: Record<ToolCallGroupStatus, string> = {
  running: '进行中',
  done: '已完成',
  error: '失败',
};

function isFiniteDuration(value: number | undefined): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0;
}

function normalizeKind(kind?: ToolCallGroupKind): ToolCallGroupKind {
  return kind && kind in KIND_META ? kind : 'other';
}

export function summarizeToolCallGroup(items: readonly ToolCallGroupItem[]): ToolCallGroupStats {
  const counts: Record<ToolCallGroupKind, number> = {
    read: 0,
    edit: 0,
    command: 0,
    search: 0,
    mcp: 0,
    other: 0,
  };
  let runningCount = 0;
  let errorCount = 0;
  let doneCount = 0;
  let durationSum = 0;
  let allHaveDuration = items.length > 0;

  for (const item of items) {
    counts[normalizeKind(item.kind)] += 1;
    if (item.status === 'running') runningCount += 1;
    else if (item.status === 'error') errorCount += 1;
    else doneCount += 1;

    if (isFiniteDuration(item.durationMs)) {
      durationSum += item.durationMs;
    } else {
      allHaveDuration = false;
    }
  }

  const breakdown: ToolCallGroupBreakdown[] = [];
  for (const kind of KIND_ORDER) {
    if (counts[kind] > 0) {
      breakdown.push({ kind, label: KIND_META[kind].label, count: counts[kind] });
    }
  }

  const hasRunning = runningCount > 0;
  const hasError = errorCount > 0;
  const allDone = items.length > 0 && doneCount === items.length;
  const lead = hasRunning ? `正在执行 ${items.length} 项操作` : `已执行 ${items.length} 项操作`;
  const summaryParts = [lead, ...breakdown.map(part => `${part.label} ${part.count}`)];

  return {
    total: items.length,
    runningCount,
    errorCount,
    doneCount,
    hasRunning,
    hasError,
    allDone,
    totalDurationMs: allHaveDuration ? durationSum : null,
    breakdown,
    summaryText: summaryParts.join(' · '),
  };
}

function resolveInitialExpanded(items: readonly ToolCallGroupItem[], defaultExpanded?: boolean): boolean {
  if (typeof defaultExpanded === 'boolean') return defaultExpanded;
  if (items.some(item => item.status === 'error')) return true;
  if (items.length >= 2 && items.every(item => item.status === 'done')) return false;
  return items.length < 2;
}

function ItemStatusIcon({ status }: { status: ToolCallGroupStatus }) {
  if (status === 'running') {
    return <LoaderCircle size={12} className="tcgs-item-status-icon tcgs-spin" aria-hidden="true" />;
  }
  if (status === 'error') {
    return <CircleAlert size={12} className="tcgs-item-status-icon tcgs-is-error" aria-hidden="true" />;
  }
  return <Check size={12} className="tcgs-item-status-icon tcgs-is-done" aria-hidden="true" />;
}

/**
 * High-density single-line process collapser (`cc-switch` / `pi` density):
 * summarizes chronological tool operations into one scannable pill and expands into a dense list.
 * Strict CSP: zero inline styles.
 */
export default function ToolCallGroupSummary({
  items,
  defaultExpanded,
  label = '操作过程摘要',
  onSelectItem,
  className,
}: ToolCallGroupSummaryProps) {
  const panelId = useId();
  const [expanded, setExpanded] = useState<boolean>(() => resolveInitialExpanded(items, defaultExpanded));
  const userToggledRef = useRef(false);
  const stats = summarizeToolCallGroup(items);
  const prevHasErrorRef = useRef(stats.hasError);

  useEffect(() => {
    const transitionedToError = stats.hasError && !prevHasErrorRef.current;
    prevHasErrorRef.current = stats.hasError;
    if (typeof defaultExpanded === 'boolean') return;
    if (transitionedToError && !userToggledRef.current) {
      setExpanded(true);
    }
  }, [stats.hasError, defaultExpanded]);

  if (items.length === 0) return null;

  const groupTone: ToolCallGroupStatus = stats.hasError
    ? 'error'
    : stats.hasRunning
      ? 'running'
      : 'done';

  function handleToggle() {
    userToggledRef.current = true;
    setExpanded(current => !current);
  }

  return (
    <section
      className={`tcgs-root${className ? ` ${className}` : ''}`}
      data-status={groupTone}
      data-expanded={expanded ? 'true' : 'false'}
      aria-label={label}
    >
      <button
        type="button"
        className="tcgs-trigger"
        aria-expanded={expanded}
        aria-controls={panelId}
        onClick={handleToggle}
      >
        <span className="tcgs-trigger-lead">
          {stats.hasRunning ? (
            <LoaderCircle size={13} className="tcgs-trigger-icon tcgs-spin" aria-hidden="true" />
          ) : stats.hasError ? (
            <CircleAlert size={13} className="tcgs-trigger-icon tcgs-is-error" aria-hidden="true" />
          ) : (
            <Check size={13} className="tcgs-trigger-icon tcgs-is-done" aria-hidden="true" />
          )}
          <span className="tcgs-summary-text" title={stats.summaryText}>
            {stats.summaryText}
          </span>
        </span>

        <span className="tcgs-trigger-meta">
          {stats.hasRunning && (
            <span className="tcgs-badge tcgs-badge-running">
              <span className="tcgs-live-dot" aria-hidden="true" />
              <span>进行中 {stats.runningCount}</span>
            </span>
          )}
          {stats.hasError && (
            <span className="tcgs-badge tcgs-badge-error">
              {stats.errorCount} 项失败
            </span>
          )}
          {stats.totalDurationMs !== null && (
            <span className="tcgs-duration" title="已记录操作耗时合计">
              {formatDuration(stats.totalDurationMs)}
            </span>
          )}
          <ChevronRight
            size={13}
            className={`tcgs-chevron${expanded ? ' is-open' : ''}`}
            aria-hidden="true"
          />
        </span>
      </button>

      {expanded && (
        <div id={panelId} className="tcgs-panel">
          <ul className="tcgs-list" role="list">
            {items.map(item => {
              const kind = normalizeKind(item.kind);
              const KindIcon = KIND_META[kind].icon;
              const durationText = isFiniteDuration(item.durationMs)
                ? formatDuration(item.durationMs)
                : null;

              const rowBody = (
                <>
                  <ItemStatusIcon status={item.status} />
                  <span className="sr-only">{STATUS_LABEL[item.status]}</span>
                  <KindIcon size={12} className="tcgs-item-kind-icon" aria-hidden="true" />
                  <span className="tcgs-item-name">{item.name}</span>
                  {item.target && (
                    <code className="tcgs-item-target" title={item.target}>
                      {item.target}
                    </code>
                  )}
                  <span className="tcgs-item-tail">
                    {item.status === 'error' && (
                      <span className="tcgs-item-state tcgs-item-state-error">失败</span>
                    )}
                    {item.status === 'running' && (
                      <span className="tcgs-item-state tcgs-item-state-running">进行中</span>
                    )}
                    {durationText !== null && (
                      <span className="tcgs-item-duration">{durationText}</span>
                    )}
                  </span>
                </>
              );

              return (
                <li
                  key={item.id}
                  className="tcgs-item"
                  data-status={item.status}
                  data-kind={kind}
                >
                  {onSelectItem ? (
                    <button
                      type="button"
                      className="tcgs-item-row tcgs-item-btn"
                      onClick={() => onSelectItem(item)}
                    >
                      {rowBody}
                    </button>
                  ) : (
                    <div className="tcgs-item-row">{rowBody}</div>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </section>
  );
}
