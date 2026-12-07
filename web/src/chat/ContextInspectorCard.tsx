import { useEffect, useRef, useState } from 'react';
import { RefreshCw, X } from 'lucide-react';
import type { ContextReading, TurnUsage } from './feed/types';
import { contextFact, contextPercent } from './contextUsage';

/** Every value the runtime did not report prints this instead of a guess. */
export const NOT_REPORTED = '原生未报告';

const BAR_WIDTH = 1000;
const BAR_HEIGHT = 10;

export type ContextInspectorSnapshot = {
  context: ContextReading | null;
  usage: TurnUsage | null;
  capturedAtMs: number;
  generation: number;
};

export type ContextInspectorCardProps = {
  /** Opening captures a frozen snapshot; background readings cannot move the numbers while it stays open. */
  open: boolean;
  /** Latest native session context reading; read once per snapshot. */
  context?: ContextReading | null;
  /** Latest native turn usage for the breakdown; read once per snapshot. */
  usage?: TurnUsage | null;
  /** Names the session or turn these facts belong to, verbatim. */
  sessionLabel?: string | null;
  onClose?: () => void;
};

export type HeadroomTone = 'quiet' | 'warning' | 'critical';

/** Both numbers must be reported; a guessed window never produces a tone. */
export function headroomTone(percent: number | null): HeadroomTone | null {
  if (percent === null) return null;
  if (percent >= 90) return 'critical';
  if (percent >= 80) return 'warning';
  return 'quiet';
}

export function formatTokenCount(value: number | null | undefined): string {
  return typeof value === 'number' && Number.isFinite(value) ? value.toLocaleString('en-US') : NOT_REPORTED;
}

export function formatReadingTime(value: number | null | undefined): string {
  return typeof value === 'number' && Number.isFinite(value)
    ? new Date(value).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', second: '2-digit' })
    : NOT_REPORTED;
}

export function scopeLabel(scope: TurnUsage['scope'] | null | undefined): string {
  switch (scope) {
    case 'turn_total': return '整轮累计';
    case 'last_request': return '最近一次请求';
    case 'last_message': return '最近一条消息';
    default: return NOT_REPORTED;
  }
}

export function includesCacheLabel(value: boolean | null | undefined): string {
  if (value === true) return '是';
  if (value === false) return '否';
  return NOT_REPORTED;
}

export function reasoningTokens(usage: TurnUsage | null | undefined): number | null {
  const reported = (usage?.metering as { reasoning_tokens?: number | null } | undefined)?.reasoning_tokens;
  return typeof reported === 'number' && Number.isFinite(reported) ? reported : null;
}

export type TokenSegment = {
  key: 'input' | 'cache-read' | 'cache-write' | 'output';
  label: string;
  tokens: number;
};

/**
 * Cache reads inside a cache-inclusive input count cannot exceed that count. When the runtime
 * reports a larger cache read, the pair is inconsistent and no proportion may be drawn from it.
 */
function cacheReadExceedsInput(usage: TurnUsage): boolean {
  const cacheRead = usage.metering?.cache_read_tokens ?? null;
  return (
    usage.input_includes_cache === true &&
    cacheRead !== null &&
    usage.input_tokens !== null &&
    cacheRead > usage.input_tokens
  );
}

/**
 * Proportions over the reported quantities only. Cache reads join input only when the runtime said whether input
 * already contains them; otherwise the count cannot be placed without double counting, so no bar is drawn.
 */
export function tokenComposition(usage: TurnUsage | null | undefined): { segments: TokenSegment[]; total: number } | null {
  if (!usage) return null;
  const input = usage.input_tokens;
  const output = usage.output_tokens;
  if (input === null || output === null) return null;
  const cacheRead = usage.metering?.cache_read_tokens ?? null;
  const cacheWrite = usage.metering?.cache_write_tokens ?? null;
  if (cacheRead !== null && usage.input_includes_cache === null) return null;
  // A cache read larger than the input that contains it cannot be split without inventing numbers.
  if (cacheReadExceedsInput(usage)) return null;
  const cached = cacheRead ?? 0;
  const plainInput = usage.input_includes_cache ? Math.max(0, input - cached) : input;
  const segments: TokenSegment[] = [];
  if (plainInput > 0) {
    segments.push({
      key: 'input',
      label: usage.input_includes_cache && cached > 0 ? '输入（不含缓存）' : '输入',
      tokens: plainInput,
    });
  }
  if (cached > 0) segments.push({ key: 'cache-read', label: '缓存读取', tokens: cached });
  if (cacheWrite !== null && cacheWrite > 0) segments.push({ key: 'cache-write', label: '缓存写入', tokens: cacheWrite });
  if (output > 0) segments.push({ key: 'output', label: '输出', tokens: output });
  const total = segments.reduce((sum, segment) => sum + segment.tokens, 0);
  return total > 0 ? { segments, total } : null;
}

/** Why no composition bar is drawn, naming the exact unreported field instead of implying a zero. */
export function compositionGap(usage: TurnUsage | null | undefined): string {
  if (!usage) return '本轮无 Token 分项。';
  if (usage.input_tokens === null || usage.output_tokens === null) {
    return '输入或输出原生未报告。';
  }
  if ((usage.metering?.cache_read_tokens ?? null) !== null && usage.input_includes_cache === null) {
    return '输入是否含缓存原生未报告。';
  }
  if (cacheReadExceedsInput(usage)) {
    return '缓存读取量大于已报告输入量。';
  }
  return '已报告分项不足以构成比例。';
}

/** Names the breakdown for the window the runtime reported; never asserts a wider scope than that. */
export function compositionHeading(scope: TurnUsage['scope'] | null | undefined): {
  kicker: string;
  title: string;
} {
  switch (scope) {
    case 'turn_total':
      return { kicker: '本轮分项', title: '本轮已报告 Token 构成' };
    case 'last_request':
      return { kicker: '最近请求分项', title: '最近一次请求已报告 Token 构成' };
    case 'last_message':
      return { kicker: '最近消息分项', title: '最近一条消息已报告 Token 构成' };
    default:
      return { kicker: '已报告 Token 分项', title: '已报告 Token 构成' };
  }
}

function capture(context: ContextReading | null | undefined, usage: TurnUsage | null | undefined, generation: number): ContextInspectorSnapshot {
  return { context: context ?? null, usage: usage ?? null, capturedAtMs: Date.now(), generation };
}

/**
 * Read-only context facts, frozen when the surface opens (OMP Studio `context.view.open` mechanism, PrismLab surface).
 * It shows only what the runtime reported: no category split, no estimated window, no compaction action.
 */
export default function ContextInspectorCard({ open, context, usage, sessionLabel, onClose }: ContextInspectorCardProps) {
  const [snapshot, setSnapshot] = useState<ContextInspectorSnapshot | null>(
    () => (open ? capture(context, usage, 1) : null),
  );
  const latest = useRef({ context, usage });

  useEffect(() => {
    latest.current = { context, usage };
  });

  useEffect(() => {
    if (!open) {
      setSnapshot(null);
      return;
    }
    setSnapshot(current => current ?? capture(latest.current.context, latest.current.usage, 1));
  }, [open]);

  if (!open || !snapshot) return null;

  const reading = snapshot.context;
  const percent = reading ? contextPercent(reading) : null;
  const tone = headroomTone(percent);
  const composition = tokenComposition(snapshot.usage);
  const shownUsage = snapshot.usage;
  const heading = compositionHeading(shownUsage?.scope);

  function refresh() {
    setSnapshot(current => capture(latest.current.context, latest.current.usage, (current?.generation ?? 0) + 1));
  }

  const meta = [
    '只读',
    sessionLabel ?? null,
    `捕获 ${formatReadingTime(snapshot.capturedAtMs)}`,
    `快照 v${snapshot.generation}`,
  ].filter((part): part is string => !!part);

  return (
    <section
      className="context-inspector"
      data-tone={tone ?? undefined}
      data-generation={snapshot.generation}
      aria-label="上下文快照（只读）"
    >
      <header className="context-inspector-head">
        <div className="context-inspector-heading">
          <h3>上下文快照</h3>
          <p className="context-inspector-meta">{meta.join(' · ')}</p>
        </div>
        <div className="context-inspector-actions">
          <button type="button" className="context-inspector-action" onClick={refresh} aria-label="刷新快照">
            <RefreshCw size={14} strokeWidth={1.75} aria-hidden="true" />
            <span>刷新</span>
          </button>
          {onClose && (
            <button
              type="button"
              className="context-inspector-action context-inspector-action--icon"
              onClick={onClose}
              aria-label="关闭快照"
            >
              <X size={14} strokeWidth={1.75} aria-hidden="true" />
            </button>
          )}
        </div>
      </header>

      <section className="context-inspector-section" aria-label="窗口占用">
        <div className="context-inspector-section-head">
          <span className="context-inspector-kicker">窗口占用</span>
          {tone === 'critical' && <span className="context-inspector-chip" data-tone="critical">接近上限</span>}
          {tone === 'warning' && <span className="context-inspector-chip" data-tone="warning">余量偏低</span>}
        </div>
        <p className="context-inspector-occupancy">
          <span className="context-inspector-occupancy-value">{reading ? contextFact(reading) : '尚无原生读数'}</span>
          <span className="context-inspector-percent">{percent !== null ? `${percent}%` : '—'}</span>
        </p>
        <svg
          className="context-inspector-bar"
          viewBox={`0 0 ${BAR_WIDTH} ${BAR_HEIGHT}`}
          preserveAspectRatio="none"
          role="img"
          aria-label={percent !== null ? `上下文窗口已用 ${percent}%` : '上下文窗口占用原生未报告'}
        >
          <rect className="context-inspector-bar-track" x={0} y={0} width={BAR_WIDTH} height={BAR_HEIGHT} rx={BAR_HEIGHT / 2} />
          {percent !== null && percent > 0 && (
            <rect
              className="context-inspector-bar-fill"
              x={0}
              y={0}
              width={Math.min(100, percent) * (BAR_WIDTH / 100)}
              height={BAR_HEIGHT}
              rx={BAR_HEIGHT / 2}
            />
          )}
        </svg>
        <dl className="context-inspector-facts">
          <div>
            <dt>窗口上限</dt>
            <dd>{formatTokenCount(reading?.window_tokens)}</dd>
          </div>
          <div>
            <dt>剩余空间</dt>
            <dd>
              {reading && reading.used_tokens !== null && reading.window_tokens !== null
                ? formatTokenCount(Math.max(0, reading.window_tokens - reading.used_tokens))
                : NOT_REPORTED}
            </dd>
          </div>
          <div>
            <dt>原生观测</dt>
            <dd>{formatReadingTime(reading?.observed_at_ms)}</dd>
          </div>
        </dl>
      </section>

      <section className="context-inspector-section" aria-label={heading.title}>
        <div className="context-inspector-section-head">
          <span className="context-inspector-kicker">{heading.kicker}</span>
          <span className="context-inspector-scope">统计范围 {scopeLabel(shownUsage?.scope)}</span>
        </div>
        {composition ? (
          <>
            <svg
              className="context-inspector-composition"
              viewBox={`0 0 ${BAR_WIDTH} ${BAR_HEIGHT}`}
              preserveAspectRatio="none"
              role="img"
              aria-label={`${heading.title}，共 ${formatTokenCount(composition.total)} tokens`}
            >
              {composition.segments.map((segment, index) => {
                const before = composition.segments
                  .slice(0, index)
                  .reduce((sum, earlier) => sum + earlier.tokens, 0);
                return (
                  <rect
                    key={segment.key}
                    className="context-inspector-segment"
                    data-kind={segment.key}
                    x={before / composition.total * BAR_WIDTH}
                    y={0}
                    width={segment.tokens / composition.total * BAR_WIDTH}
                    height={BAR_HEIGHT}
                  />
                );
              })}
            </svg>
            <ul className="context-inspector-legend">
              {composition.segments.map(segment => (
                <li key={segment.key} className="context-inspector-legend-item">
                  <i className="context-inspector-swatch" data-kind={segment.key} aria-hidden="true" />
                  <span className="context-inspector-legend-label">{segment.label}</span>
                  <span className="context-inspector-legend-tokens">{formatTokenCount(segment.tokens)}</span>
                  <span className="context-inspector-legend-share">{Math.round(segment.tokens / composition.total * 100)}%</span>
                </li>
              ))}
            </ul>
            <p className="context-inspector-caption">比例只按已报告分项计算。</p>
          </>
        ) : (
          <p className="context-inspector-empty">{compositionGap(shownUsage)}</p>
        )}
        {shownUsage && (
          <dl className="context-inspector-facts">
            <div>
              <dt>输入</dt>
              <dd>{formatTokenCount(shownUsage.input_tokens)}</dd>
            </div>
            <div>
              <dt>输出</dt>
              <dd>{formatTokenCount(shownUsage.output_tokens)}</dd>
            </div>
            <div>
              <dt>缓存读取</dt>
              <dd>{formatTokenCount(shownUsage.metering?.cache_read_tokens)}</dd>
            </div>
            <div>
              <dt>缓存写入</dt>
              <dd>{formatTokenCount(shownUsage.metering?.cache_write_tokens)}</dd>
            </div>
            <div>
              <dt>推理</dt>
              <dd>{formatTokenCount(reasoningTokens(shownUsage))}</dd>
            </div>
            <div>
              <dt>输入含缓存</dt>
              <dd>{includesCacheLabel(shownUsage.input_includes_cache)}</dd>
            </div>
          </dl>
        )}
      </section>

      <footer className="context-inspector-foot">
        只读快照。
      </footer>
    </section>
  );
}
