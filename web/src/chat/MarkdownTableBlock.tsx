import { Children, isValidElement, useEffect, useMemo, useRef, useState, type ComponentPropsWithoutRef, type ReactNode } from 'react';
import type { ExtraProps } from 'react-markdown';
import { BarChart3, Check, Copy, LineChart, Table2 } from 'lucide-react';
import { Hint } from '../ui/Hint';

export interface ParsedTableData {
  headers: string[];
  rows: string[][];
}

export interface TableChartSeries {
  name: string;
  colIndex: number;
  values: Array<number | null>;
  rawTexts: string[];
  isPercent: boolean;
}

export interface TableChartData {
  categoryHeader: string;
  categories: string[];
  series: TableChartSeries[];
  defaultChartKind: 'bar' | 'line';
  allPercent: boolean;
}

const CHART_PALETTE = [
  'var(--color-accent, #6e56cf)',
  'var(--color-syn-type, #0e7490)',
  'var(--color-syn-keyword, #7c3aed)',
  'var(--color-syn-number, #b45309)',
  'var(--color-danger-dot, #dc2626)',
  'var(--color-syn-string, #15803d)',
  'var(--color-syn-operator, #be185d)',
  'var(--color-ink-muted, #5b6270)',
] as const;

const SEQUENTIAL_HEADER_RE = /^(?:epoch|step|iter|iteration|round|turn|stage|phase|year|month|day|date|time|t|k|n|size|batch|lr|layer|rank|seq)$/i;

type HastNodeLike = {
  type?: string;
  tagName?: string;
  value?: string;
  properties?: { className?: string[] | string };
  children?: HastNodeLike[];
};

function hasClassName(node: HastNodeLike, target: string): boolean {
  const cls = node.properties?.className;
  if (Array.isArray(cls)) return cls.includes(target);
  if (typeof cls === 'string') return cls.split(/\s+/).includes(target);
  return false;
}

function hastText(node: HastNodeLike): string {
  if (node.type === 'text') return node.value ?? '';
  if (node.type !== 'element') return '';
  // Skip KaTeX MathML mirror so math cell text is never duplicated.
  if (node.tagName === 'annotation' || hasClassName(node, 'katex-mathml')) return '';
  if (node.tagName === 'br') return ' ';
  return (node.children ?? []).map(hastText).join('');
}

function collectHastRows(node: HastNodeLike, out: HastNodeLike[]): void {
  if (node.type !== 'element') return;
  if (node.tagName === 'tr') {
    out.push(node);
    return;
  }
  for (const child of node.children ?? []) {
    collectHastRows(child, out);
  }
}

function extractFromHast(tableNode: HastNodeLike): ParsedTableData | null {
  const trNodes: HastNodeLike[] = [];
  collectHastRows(tableNode, trNodes);
  if (trNodes.length === 0) return null;

  const matrix: string[][] = [];
  for (const tr of trNodes) {
    const cells = (tr.children ?? [])
      .filter(child => child.type === 'element' && (child.tagName === 'th' || child.tagName === 'td'))
      .map(cell => hastText(cell).replace(/\s+/g, ' ').trim());
    if (cells.length > 0) matrix.push(cells);
  }
  if (matrix.length === 0) return null;

  const colCount = Math.max(...matrix.map(r => r.length));
  const normalizeRow = (row: string[]) => {
    const padded = [...row];
    while (padded.length < colCount) padded.push('');
    return padded;
  };

  return {
    headers: normalizeRow(matrix[0]),
    rows: matrix.slice(1).map(normalizeRow),
  };
}

function reactNodeText(node: ReactNode): string {
  if (node === null || node === undefined || typeof node === 'boolean') return '';
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(reactNodeText).join('');
  if (isValidElement<{ children?: ReactNode; className?: string }>(node)) {
    if (typeof node.props.className === 'string' && node.props.className.includes('katex-mathml')) {
      return '';
    }
    return reactNodeText(node.props.children);
  }
  return '';
}

function extractFromReactChildren(children: ReactNode): ParsedTableData | null {
  const matrix: string[][] = [];

  const visit = (node: ReactNode): void => {
    Children.forEach(node, child => {
      if (!isValidElement<{ children?: ReactNode }>(child)) return;
      if (child.type === 'tr') {
        const cells: string[] = [];
        Children.forEach(child.props.children, cell => {
          if (isValidElement<{ children?: ReactNode }>(cell) && (cell.type === 'th' || cell.type === 'td')) {
            cells.push(reactNodeText(cell.props.children).replace(/\s+/g, ' ').trim());
          }
        });
        if (cells.length > 0) matrix.push(cells);
        return;
      }
      if (child.props.children !== undefined) {
        visit(child.props.children);
      }
    });
  };

  visit(children);
  if (matrix.length === 0) return null;
  const colCount = Math.max(...matrix.map(r => r.length));
  const normalizeRow = (row: string[]) => {
    const padded = [...row];
    while (padded.length < colCount) padded.push('');
    return padded;
  };
  return {
    headers: normalizeRow(matrix[0]),
    rows: matrix.slice(1).map(normalizeRow),
  };
}

/**
 * Parses table cell numeric strings cleanly: handles currency (`$`, `€`, `£`, `¥`),
 * thousands commas, percentages (`%`), Unicode minus (`−`), accounting negatives `(12.3)`,
 * scientific notation (`1.2e-4`, `3.1×10^-3`), and paper uncertainty suffixes (`92.4 ± 0.3%`).
 */
export function parseTableNumber(raw: string): { value: number; isPercent: boolean } | null {
  let text = raw.trim();
  if (!text || text === '-' || text === '—' || text === '–' || /^(?:n\/a|na|null|none|nan|--)$/i.test(text)) {
    return null;
  }

  let isPercent = false;
  // Strip trailing ± uncertainty (e.g. "92.4 ± 0.3%" or "84.1 +/- 0.5")
  if (text.includes('%')) isPercent = true;
  text = text.replace(/\s*(?:±|\+\/-)\s*[^%\s]+%?\s*$/i, '').trim();

  // Normalize Unicode minus & spaces
  text = text.replace(/[\u2212\u2013]/g, '-').replace(/\s+/g, '');

  // Accounting parentheses: "(123.4)" -> "-123.4"
  let negative = false;
  if (text.startsWith('(') && text.endsWith(')') && text.length > 2) {
    negative = true;
    text = text.slice(1, -1);
  }

  // Leading sign + currency symbol
  if (text.startsWith('-')) {
    negative = !negative;
    text = text.slice(1);
  } else if (text.startsWith('+')) {
    text = text.slice(1);
  }
  text = text.replace(/^[$€£¥₹]/, '');
  if (text.startsWith('-')) {
    negative = !negative;
    text = text.slice(1);
  }

  if (text.endsWith('%')) {
    isPercent = true;
    text = text.slice(0, -1);
  }

  // Convert "1.5×10^-3" or "1.5x10-3" to standard scientific notation
  text = text.replace(/[×xX]10\^?([+-]?\d+)$/, 'e$1');

  // Remove thousands separators when valid comma grouping
  if (text.includes(',')) {
    if (!/^\d{1,3}(?:,\d{3})+(?:\.\d+)?(?:[eE][+-]?\d+)?$/.test(text)) {
      return null;
    }
    text = text.replace(/,/g, '');
  }

  if (!/^(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(text)) {
    return null;
  }

  const parsed = Number(text);
  if (!Number.isFinite(parsed)) return null;
  return { value: negative ? -parsed : parsed, isPercent };
}

export function extractTableChartData(table: ParsedTableData | null): TableChartData | null {
  if (!table || table.rows.length < 2 || table.headers.length < 2) return null;
  if (table.rows.length > 60) return null;

  const colCount = table.headers.length;
  const colParsed = Array.from({ length: colCount }, (_, colIdx) => {
    let nonEmpty = 0;
    let numericCount = 0;
    let percentCount = 0;
    const values: Array<number | null> = [];
    const rawTexts: string[] = [];

    for (const row of table.rows) {
      const cell = row[colIdx] ?? '';
      rawTexts.push(cell);
      if (cell.trim().length > 0) nonEmpty += 1;
      const parsed = parseTableNumber(cell);
      if (parsed !== null) {
        numericCount += 1;
        if (parsed.isPercent) percentCount += 1;
        values.push(parsed.value);
      } else {
        values.push(null);
      }
    }

    const isNumeric = nonEmpty >= 2 && numericCount >= 2 && numericCount / nonEmpty >= 0.7;
    return {
      colIndex: colIdx,
      isNumeric,
      isPercent: numericCount > 0 && percentCount / numericCount >= 0.5,
      values,
      rawTexts,
    };
  });

  // Prefer the first non-numeric column as category axis; if all columns are numeric (e.g. Epoch | Loss), use col 0.
  let categoryCol = colParsed.findIndex(col => !col.isNumeric);
  const categoryIsNumeric = categoryCol === -1;
  if (categoryCol === -1) categoryCol = 0;

  const series: TableChartSeries[] = colParsed
    .filter(col => col.colIndex !== categoryCol && col.isNumeric)
    .map(col => ({
      name: table.headers[col.colIndex] || `列 ${col.colIndex + 1}`,
      colIndex: col.colIndex,
      values: col.values,
      rawTexts: col.rawTexts,
      isPercent: col.isPercent,
    }));

  if (series.length < 1 || series.length > 8) return null;

  const categoryHeader = table.headers[categoryCol] || '类别';
  const categories = table.rows.map((row, idx) => row[categoryCol]?.trim() || `#${idx + 1}`);
  const defaultChartKind: 'bar' | 'line' =
    categoryIsNumeric || SEQUENTIAL_HEADER_RE.test(categoryHeader.trim()) ? 'line' : 'bar';

  return {
    categoryHeader,
    categories,
    series,
    defaultChartKind,
    allPercent: series.every(s => s.isPercent),
  };
}

export function serializeTableMarkdown(table: ParsedTableData): string {
  const escapeCell = (value: string) => value.replace(/\|/g, '\\|').replace(/\r?\n/g, ' ').trim();
  const headerLine = `| ${table.headers.map(escapeCell).join(' | ')} |`;
  const sepLine = `| ${table.headers.map(() => '---').join(' | ')} |`;
  const bodyLines = table.rows.map(row => `| ${row.map(escapeCell).join(' | ')} |`);
  return [headerLine, sepLine, ...bodyLines].join('\n');
}

export function serializeTableCsv(table: ParsedTableData): string {
  const escapeCsv = (value: string) => {
    const clean = value.replace(/\r?\n/g, ' ');
    if (/[",\r\n]/.test(clean)) {
      return `"${clean.replace(/"/g, '""')}"`;
    }
    return clean;
  };
  return [table.headers, ...table.rows].map(row => row.map(escapeCsv).join(',')).join('\n');
}

function computeNiceTicks(minVal: number, maxVal: number, tickCount = 5): { min: number; max: number; ticks: number[] } {
  let lo = minVal;
  let hi = maxVal;
  if (lo > 0) lo = 0;
  if (hi < 0) hi = 0;
  if (lo === hi) {
    hi = lo === 0 ? 1 : lo * 1.2;
    if (hi < lo) {
      const tmp = lo;
      lo = hi;
      hi = tmp;
    }
  }
  const range = hi - lo;
  const roughStep = range / Math.max(1, tickCount - 1);
  const mag = 10 ** Math.floor(Math.log10(Math.abs(roughStep) || 1));
  const residual = roughStep / mag;
  const niceFactor = residual <= 1.5 ? 1 : residual <= 3 ? 2 : residual <= 7 ? 5 : 10;
  const step = niceFactor * mag;

  const niceMin = Math.floor(lo / step) * step;
  const niceMax = Math.ceil(hi / step) * step;
  const ticks: number[] = [];
  for (let v = niceMin; v <= niceMax + step * 0.5; v += step) {
    const rounded = Math.abs(v) < step * 1e-9 ? 0 : Number(v.toPrecision(10));
    ticks.push(rounded);
    if (ticks.length > 10) break;
  }
  return { min: niceMin, max: niceMax, ticks };
}

function formatAxisTick(value: number, isPercent: boolean): string {
  const abs = Math.abs(value);
  let formatted: string;
  if (abs === 0) {
    formatted = '0';
  } else if (abs >= 1_000_000) {
    formatted = `${Number((value / 1_000_000).toFixed(1))}M`;
  } else if (abs >= 10_000) {
    formatted = `${Number((value / 1_000).toFixed(1))}k`;
  } else if (abs < 0.01) {
    formatted = value.toExponential(1);
  } else {
    formatted = Number(value.toFixed(2)).toString();
  }
  return isPercent ? `${formatted}%` : formatted;
}

function truncateLabel(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  return `${text.slice(0, Math.max(1, maxChars - 1))}…`;
}

function TableSvgChart({
  data,
  chartKind,
}: {
  data: TableChartData;
  chartKind: 'bar' | 'line';
}) {
  const width = 640;
  const height = 272;
  const padLeft = 58;
  const padRight = 20;
  const padTop = 18;
  const padBottom = 46;
  const plotW = width - padLeft - padRight;
  const plotH = height - padTop - padBottom;

  const allValues = data.series.flatMap(s => s.values).filter((v): v is number => v !== null);
  const rawMin = allValues.length > 0 ? Math.min(...allValues) : 0;
  const rawMax = allValues.length > 0 ? Math.max(...allValues) : 1;
  const scale = computeNiceTicks(rawMin, rawMax, 5);
  const span = scale.max - scale.min || 1;

  const yOf = (value: number) => padTop + ((scale.max - value) / span) * plotH;
  const zeroY = yOf(Math.max(scale.min, Math.min(scale.max, 0)));

  const catCount = data.categories.length;
  const groupStep = plotW / Math.max(1, catCount);
  const maxLabelChars = catCount > 10 ? 7 : catCount > 6 ? 10 : 16;
  const labelStride = catCount > 14 ? Math.ceil(catCount / 10) : 1;

  const barGroupW = Math.min(groupStep * 0.72, Math.max(24, data.series.length * 26));
  const barGap = data.series.length > 1 ? 3 : 0;
  const singleBarW = Math.max(4, (barGroupW - barGap * (data.series.length - 1)) / data.series.length);

  const chartLabel = `${chartKind === 'bar' ? '柱状图' : '折线图'}：${data.series.map(s => s.name).join('、')}`;

  return (
    <div className="md-table-chart-body">
      <svg
        className="md-table-chart-svg"
        viewBox={`0 0 ${width} ${height}`}
        role="img"
        aria-label={chartLabel}
      >
        {/* Horizontal gridlines & Y ticks */}
        {scale.ticks.map(tick => {
          const y = yOf(tick);
          const isZero = tick === 0;
          return (
            <g key={`y-${tick}`}>
              <line
                className={isZero ? 'md-table-chart-axis' : 'md-table-chart-grid'}
                x1={padLeft}
                y1={y}
                x2={width - padRight}
                y2={y}
                stroke={isZero ? 'var(--color-line-strong, rgba(15,20,32,0.16))' : 'var(--color-line, rgba(15,20,32,0.08))'}
                strokeWidth={1}
                strokeDasharray={isZero ? undefined : '3 3'}
              />
              <text
                className="md-table-chart-tick"
                x={padLeft - 8}
                y={y}
                textAnchor="end"
                dominantBaseline="middle"
                fontSize={11}
                fill="var(--color-ink-muted, #5b6270)"
              >
                {formatAxisTick(tick, data.allPercent)}
              </text>
            </g>
          );
        })}

        {/* Baseline axis */}
        <line
          className="md-table-chart-axis"
          x1={padLeft}
          y1={padTop + plotH}
          x2={width - padRight}
          y2={padTop + plotH}
          stroke="var(--color-line-strong, rgba(15,20,32,0.14))"
          strokeWidth={1}
        />

        {/* Bar chart */}
        {chartKind === 'bar' &&
          data.categories.map((category, rowIdx) => {
            const groupCenter = padLeft + groupStep * (rowIdx + 0.5);
            const groupLeft = groupCenter - barGroupW / 2;
            return (
              <g key={`cat-${rowIdx}`}>
                {data.series.map((series, sIdx) => {
                  const val = series.values[rowIdx];
                  if (val === null) return null;
                  const yVal = yOf(val);
                  const rectY = Math.min(yVal, zeroY);
                  const rectH = Math.max(1.5, Math.abs(zeroY - yVal));
                  const rectX = groupLeft + sIdx * (singleBarW + barGap);
                  const color = CHART_PALETTE[sIdx % CHART_PALETTE.length];
                  const rawLabel = series.rawTexts[rowIdx] || String(val);
                  return (
                    <rect
                      key={`bar-${rowIdx}-${sIdx}`}
                      className={`md-table-chart-bar md-table-chart-series-${sIdx}`}
                      x={rectX}
                      y={rectY}
                      width={singleBarW}
                      height={rectH}
                      rx={Math.min(3, singleBarW / 2)}
                      fill={color}
                      fillOpacity={0.88}
                    >
                      <title>{`${category} · ${series.name}: ${rawLabel}`}</title>
                    </rect>
                  );
                })}
              </g>
            );
          })}

        {/* Line chart */}
        {chartKind === 'line' &&
          data.series.map((series, sIdx) => {
            const color = CHART_PALETTE[sIdx % CHART_PALETTE.length];
            const segments: Array<Array<{ x: number; y: number }>> = [];
            let current: Array<{ x: number; y: number }> = [];

            series.values.forEach((val, rowIdx) => {
              if (val === null) {
                if (current.length > 0) {
                  segments.push(current);
                  current = [];
                }
                return;
              }
              const x =
                catCount === 1
                  ? padLeft + plotW / 2
                  : padLeft + groupStep * (rowIdx + 0.5);
              current.push({ x, y: yOf(val) });
            });
            if (current.length > 0) segments.push(current);

            return (
              <g key={`series-${sIdx}`} className={`md-table-chart-series-${sIdx}`}>
                {segments.map((seg, segIdx) =>
                  seg.length >= 2 ? (
                    <polyline
                      key={`seg-${segIdx}`}
                      className="md-table-chart-line"
                      fill="none"
                      stroke={color}
                      strokeWidth={2}
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      points={seg.map(pt => `${pt.x.toFixed(1)},${pt.y.toFixed(1)}`).join(' ')}
                    />
                  ) : null,
                )}
                {series.values.map((val, rowIdx) => {
                  if (val === null) return null;
                  const x =
                    catCount === 1
                      ? padLeft + plotW / 2
                      : padLeft + groupStep * (rowIdx + 0.5);
                  const y = yOf(val);
                  const rawLabel = series.rawTexts[rowIdx] || String(val);
                  return (
                    <circle
                      key={`dot-${rowIdx}`}
                      className="md-table-chart-dot"
                      cx={x}
                      cy={y}
                      r={3.5}
                      fill={color}
                      stroke="var(--color-surface, #ffffff)"
                      strokeWidth={1.5}
                    >
                      <title>{`${data.categories[rowIdx]} · ${series.name}: ${rawLabel}`}</title>
                    </circle>
                  );
                })}
              </g>
            );
          })}

        {/* X-axis category labels */}
        {data.categories.map((category, rowIdx) => {
          if (rowIdx % labelStride !== 0 && rowIdx !== catCount - 1) return null;
          const x = padLeft + groupStep * (rowIdx + 0.5);
          const y = padTop + plotH + 18;
          return (
            <text
              key={`x-${rowIdx}`}
              className="md-table-chart-xlabel"
              x={x}
              y={y}
              textAnchor="middle"
              fontSize={11}
              fill="var(--color-ink-muted, #5b6270)"
            >
              <title>{category}</title>
              {truncateLabel(category, maxLabelChars)}
            </text>
          );
        })}
      </svg>

      {/* Series legend */}
      <div className="md-table-chart-legend" role="list" aria-label="图表图例">
        {data.series.map((series, sIdx) => (
          <span key={series.colIndex} className="md-table-chart-legend-item" role="listitem">
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
              <rect
                x="1"
                y="1"
                width="8"
                height="8"
                rx="2"
                fill={CHART_PALETTE[sIdx % CHART_PALETTE.length]}
              />
            </svg>
            <span>{series.name}</span>
          </span>
        ))}
      </div>
    </div>
  );
}

/**
 * Interactive Markdown table wrapper with Copy Markdown, Copy CSV, and pure-SVG Chart toggle.
 * Strictly CSP-safe (zero inline `style=` attributes).
 */
export function MarkdownTableBlock({
  children,
  node,
  ...props
}: ComponentPropsWithoutRef<'table'> & ExtraProps) {
  const [copiedKind, setCopiedKind] = useState<'md' | 'csv' | null>(null);
  const [copyError, setCopyError] = useState(false);
  const [chartOpen, setChartOpen] = useState(false);
  const [chartKindOverride, setChartKindOverride] = useState<'bar' | 'line' | null>(null);
  const copyTimerRef = useRef<number | undefined>(undefined);

  const parsedTable = useMemo<ParsedTableData | null>(() => {
    if (node) {
      const fromHast = extractFromHast(node as unknown as HastNodeLike);
      if (fromHast) return fromHast;
    }
    return extractFromReactChildren(children);
  }, [node, children]);

  const chartData = useMemo(() => extractTableChartData(parsedTable), [parsedTable]);
  const activeChartKind = chartKindOverride ?? chartData?.defaultChartKind ?? 'bar';

  useEffect(() => {
    return () => {
      window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  async function handleCopy(kind: 'md' | 'csv') {
    if (!parsedTable) return;
    const text = kind === 'md' ? serializeTableMarkdown(parsedTable) : serializeTableCsv(parsedTable);
    setCopyError(false);
    try {
      if (!navigator.clipboard?.writeText) throw new Error('clipboard_unavailable');
      await navigator.clipboard.writeText(text);
      setCopiedKind(kind);
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedKind(null);
      }, 2000);
    } catch {
      setCopiedKind(null);
      setCopyError(true);
    }
  }

  return (
    <div className="md-table-wrap" data-view={chartOpen && chartData ? 'chart' : 'table'}>
      {parsedTable && (
        <div
          className="md-table-toolbar"
          role="toolbar"
          aria-label="表格操作"
          data-active={copiedKind || copyError || chartOpen ? 'true' : undefined}
        >
          <div className="md-table-toolbar-actions">
            <Hint label={copiedKind === 'md' ? '已复制 Markdown' : '复制 Markdown'} side="top">
              <button
                type="button"
                className="md-table-btn"
                aria-label="复制 Markdown"
                data-copied={copiedKind === 'md' ? 'true' : undefined}
                onClick={() => void handleCopy('md')}
              >
                {copiedKind === 'md' ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
                <span className="md-table-btn-label" aria-hidden="true">{copiedKind === 'md' ? '已复制' : 'MD'}</span>
              </button>
            </Hint>

            <Hint label={copiedKind === 'csv' ? '已复制 CSV' : '复制 CSV'} side="top">
              <button
                type="button"
                className="md-table-btn"
                aria-label="复制 CSV"
                data-copied={copiedKind === 'csv' ? 'true' : undefined}
                onClick={() => void handleCopy('csv')}
              >
                {copiedKind === 'csv' ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
                <span className="md-table-btn-label" aria-hidden="true">{copiedKind === 'csv' ? '已复制' : 'CSV'}</span>
              </button>
            </Hint>

            {chartData && (
              <Hint label={chartOpen ? '切回表格' : '显示图表'} side="top">
                <button
                  type="button"
                  className="md-table-btn md-table-chart-toggle"
                  aria-label={chartOpen ? '切回表格' : '显示图表'}
                  aria-pressed={chartOpen}
                  onClick={() => setChartOpen(open => !open)}
                >
                  {chartOpen ? (
                    <Table2 size={16} aria-hidden="true" />
                  ) : (
                    <BarChart3 size={16} aria-hidden="true" />
                  )}
                </button>
              </Hint>
            )}
          </div>

          {copyError && (
            <span className="md-table-feedback" role="status">
              复制未完成
            </span>
          )}
        </div>
      )}

      {chartOpen && chartData ? (
        <div className="md-table-chart">
          <div className="md-table-chart-header">
            <span className="md-table-chart-title">
              {chartData.categoryHeader} · {chartData.series.length} 组指标
            </span>
            <div className="md-table-chart-switch" role="group" aria-label="图表类型">
              <button
                type="button"
                className="md-table-chart-kind-btn"
                aria-pressed={activeChartKind === 'bar'}
                onClick={() => setChartKindOverride('bar')}
              >
                <BarChart3 size={12} aria-hidden="true" />
                <span>柱状图</span>
              </button>
              <button
                type="button"
                className="md-table-chart-kind-btn"
                aria-pressed={activeChartKind === 'line'}
                onClick={() => setChartKindOverride('line')}
              >
                <LineChart size={12} aria-hidden="true" />
                <span>折线图</span>
              </button>
            </div>
          </div>
          <TableSvgChart data={chartData} chartKind={activeChartKind} />
        </div>
      ) : (
        <div className="md-table-scroll">
          <table {...props}>{children}</table>
        </div>
      )}
    </div>
  );
}

export default MarkdownTableBlock;
