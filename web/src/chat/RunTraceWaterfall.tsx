import { formatDuration } from './transcript/presentation';

export type RunTraceCategory = 'llm' | 'tool' | 'wait' | 'review' | 'other';
export type RunTraceStatus = 'running' | 'done' | 'error';

export type RunTraceSpan = {
  id: string;
  label: string;
  category?: RunTraceCategory;
  startMs: number;
  endMs?: number | null;
  status: RunTraceStatus;
};

export type RunTraceWaterfallProps = {
  spans: readonly RunTraceSpan[];
  title?: string;
  onSelectSpan?: (span: RunTraceSpan) => void;
  className?: string;
};

export const WATERFALL_VIEWBOX_WIDTH = 240;
export const WATERFALL_VIEWBOX_HEIGHT = 16;
const MIN_BAR_WIDTH = 4;
const UNRECORDED_BAR_WIDTH = 8;
const OPEN_RUNNING_DEFAULT_WIDTH = 24;

const CATEGORY_LABEL: Record<RunTraceCategory, string> = {
  llm: '模型',
  tool: '工具',
  wait: '等待',
  review: '审查',
  other: '其他',
};

const BAR_CLASS_BY_CATEGORY: Record<RunTraceCategory, string> = {
  llm: 'rtw-bar-llm',
  tool: 'rtw-bar-tool',
  wait: 'rtw-bar-wait',
  review: 'rtw-bar-review',
  other: 'rtw-bar-other',
};

export type ComputedWaterfallSpan = {
  span: RunTraceSpan;
  category: RunTraceCategory;
  categoryLabel: string;
  barClass: string;
  x: number;
  width: number;
  durationMs: number | null;
  durationText: string;
  isRunning: boolean;
};

export type ComputedWaterfallLayout = {
  minStartMs: number;
  maxEndMs: number;
  observedWindowMs: number;
  hasRunning: boolean;
  allClosed: boolean;
  totalLabel: string;
  rows: ComputedWaterfallSpan[];
};

function round2(value: number): number {
  return Math.round(value * 100) / 100;
}

function isFiniteMs(value: number | null | undefined): value is number {
  return typeof value === 'number' && Number.isFinite(value);
}

function normalizeCategory(category?: RunTraceCategory): RunTraceCategory {
  return category && category in CATEGORY_LABEL ? category : 'other';
}

export function computeWaterfallLayout(spans: readonly RunTraceSpan[]): ComputedWaterfallLayout | null {
  if (spans.length === 0) return null;

  let minStartMs = Number.POSITIVE_INFINITY;
  let maxEndMs = Number.NEGATIVE_INFINITY;
  let hasRunning = false;
  let allClosed = true;

  for (const span of spans) {
    const start = Number.isFinite(span.startMs) ? span.startMs : 0;
    if (start < minStartMs) minStartMs = start;
    if (start > maxEndMs) maxEndMs = start;

    if (isFiniteMs(span.endMs)) {
      const clampedEnd = Math.max(start, span.endMs);
      if (clampedEnd > maxEndMs) maxEndMs = clampedEnd;
    } else {
      allClosed = false;
    }

    if (span.status === 'running') {
      hasRunning = true;
    }
  }

  if (!Number.isFinite(minStartMs)) minStartMs = 0;
  if (!Number.isFinite(maxEndMs) || maxEndMs < minStartMs) maxEndMs = minStartMs;

  const observedWindowMs = Math.max(0, maxEndMs - minStartMs);

  const rows: ComputedWaterfallSpan[] = spans.map(span => {
    const category = normalizeCategory(span.category);
    const start = Number.isFinite(span.startMs) ? span.startMs : minStartMs;
    const endMs = isFiniteMs(span.endMs) ? span.endMs : null;
    const isRunning = span.status === 'running';
    const durationMs = endMs !== null ? Math.max(0, endMs - start) : null;
    const durationText = durationMs !== null
      ? formatDuration(durationMs)
      : isRunning
        ? '进行中'
        : '耗时未记录';

    let x: number;
    let width: number;

    if (observedWindowMs === 0) {
      x = 0;
      width = durationMs !== null ? MIN_BAR_WIDTH : isRunning ? OPEN_RUNNING_DEFAULT_WIDTH : UNRECORDED_BAR_WIDTH;
    } else {
      const rawX = ((start - minStartMs) / observedWindowMs) * WATERFALL_VIEWBOX_WIDTH;
      if (durationMs !== null) {
        const clampedX = Math.min(Math.max(0, rawX), WATERFALL_VIEWBOX_WIDTH - MIN_BAR_WIDTH);
        const rawWidth = (durationMs / observedWindowMs) * WATERFALL_VIEWBOX_WIDTH;
        const maxAvailable = WATERFALL_VIEWBOX_WIDTH - clampedX;
        x = round2(clampedX);
        width = round2(Math.min(maxAvailable, Math.max(MIN_BAR_WIDTH, rawWidth)));
      } else if (isRunning) {
        const clampedX = Math.min(Math.max(0, rawX), WATERFALL_VIEWBOX_WIDTH - MIN_BAR_WIDTH);
        x = round2(clampedX);
        width = round2(Math.max(MIN_BAR_WIDTH, WATERFALL_VIEWBOX_WIDTH - clampedX));
      } else {
        const clampedX = Math.min(Math.max(0, rawX), WATERFALL_VIEWBOX_WIDTH - UNRECORDED_BAR_WIDTH);
        x = round2(clampedX);
        width = UNRECORDED_BAR_WIDTH;
      }
    }

    const baseBarClass = span.status === 'error' ? 'rtw-bar-error' : BAR_CLASS_BY_CATEGORY[category];
    const barClass = isRunning
      ? `rtw-bar ${baseBarClass} rtw-bar-running`
      : durationMs === null
        ? `rtw-bar ${baseBarClass} rtw-bar-unrecorded`
        : `rtw-bar ${baseBarClass}`;

    return {
      span,
      category,
      categoryLabel: CATEGORY_LABEL[category],
      barClass,
      x,
      width,
      durationMs,
      durationText,
      isRunning,
    };
  });

  const totalLabel = allClosed && !hasRunning
    ? `总计 ${formatDuration(observedWindowMs)}`
    : observedWindowMs > 0
      ? `进行中 · 已观测 ${formatDuration(observedWindowMs)}`
      : '进行中';

  return {
    minStartMs,
    maxEndMs,
    observedWindowMs,
    hasRunning,
    allClosed,
    totalLabel,
    rows,
  };
}

/**
 * Pure-SVG Strict-CSP latency waterfall for observed execution spans.
 * All bar geometry is computed into SVG <rect> attributes inside viewBox="0 0 240 16" — zero inline styles.
 */
export default function RunTraceWaterfall({
  spans,
  title = '运行耗时瀑布',
  onSelectSpan,
  className,
}: RunTraceWaterfallProps) {
  const layout = computeWaterfallLayout(spans);

  if (!layout) {
    return (
      <section
        className={`rtw-root rtw-is-empty${className ? ` ${className}` : ''}`}
        aria-label={title}
      >
        <header className="rtw-header">
          <span className="rtw-title">{title}</span>
        </header>
        <p className="rtw-empty" role="status">暂无已观测的耗时片段。</p>
      </section>
    );
  }

  return (
    <section
      className={`rtw-root${className ? ` ${className}` : ''}`}
      data-running={layout.hasRunning ? 'true' : 'false'}
      aria-label={title}
    >
      <header className="rtw-header">
        <span className="rtw-title">{title}</span>
        <span className="rtw-total" title="已观测片段起止跨度">
          {layout.totalLabel}
        </span>
      </header>

      <ul className="rtw-rows" role="list">
        {layout.rows.map(row => {
          const barAria = `${row.span.label}（${row.categoryLabel}），${row.durationText}${row.span.status === 'error' ? '，失败' : ''}`;
          const rowContent = (
            <>
              <div className="rtw-meta">
                <span className="rtw-label" title={row.span.label}>
                  {row.span.label}
                </span>
                <span
                  className="rtw-chip"
                  data-category={row.category}
                  data-status={row.span.status}
                >
                  {row.categoryLabel}
                </span>
              </div>

              <div className="rtw-track-wrap">
                <svg
                  className="rtw-svg"
                  viewBox={`0 0 ${WATERFALL_VIEWBOX_WIDTH} ${WATERFALL_VIEWBOX_HEIGHT}`}
                  preserveAspectRatio="none"
                  role="img"
                  aria-label={barAria}
                >
                  <rect
                    className="rtw-track"
                    x={0}
                    y={6}
                    width={WATERFALL_VIEWBOX_WIDTH}
                    height={4}
                    rx="2"
                  />
                  <rect
                    className={row.barClass}
                    data-span-id={row.span.id}
                    data-status={row.span.status}
                    data-category={row.category}
                    x={row.x}
                    y={3}
                    width={row.width}
                    height={10}
                    rx="3"
                  />
                </svg>
              </div>

              <span
                className={`rtw-duration${row.isRunning ? ' is-running' : ''}${row.span.status === 'error' ? ' is-error' : ''}`}
              >
                {row.durationText}
              </span>
            </>
          );

          return (
            <li
              key={row.span.id}
              className="rtw-row-item"
              data-status={row.span.status}
              data-category={row.category}
            >
              {onSelectSpan ? (
                <button
                  type="button"
                  className="rtw-row rtw-row-btn"
                  onClick={() => onSelectSpan(row.span)}
                >
                  {rowContent}
                </button>
              ) : (
                <div className="rtw-row">{rowContent}</div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
