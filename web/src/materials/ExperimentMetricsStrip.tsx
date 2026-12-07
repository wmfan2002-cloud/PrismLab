import { ArrowUpRight } from 'lucide-react';

/**
 * A metric is shown only when a recorded value and a complete provenance identity are present. There is no empty
 * state and no sample data: a non-experiment task renders nothing, so the strip cannot leak into ordinary work.
 */
export type ExperimentMetricProvenance = {
  runId: string;
  taskId: string;
  /** Recorded material version, with or without a leading `v`. */
  materialVersion: string;
  environmentSummary?: string | null;
};

export type ExperimentMetric = {
  key: string;
  /** The value exactly as recorded; the component never recomputes or rounds it. */
  value: number | string;
  unit?: string | null;
  /** A recorded difference, not a value computed from other metrics. */
  delta?: number | null;
  /** Declared optimization direction; absent means no better/worse claim. */
  higherIsBetter?: boolean | null;
  provenance: ExperimentMetricProvenance;
};

export type ExperimentMetricsStripProps = {
  metrics?: readonly ExperimentMetric[] | null;
  onInspectProvenance?: (metric: ExperimentMetric) => void;
  className?: string;
};

export type DeltaTrend = 'better' | 'worse' | 'flat' | 'unknown';

function cleanText(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const trimmed = value.trim();
  return trimmed ? trimmed : null;
}

const NON_FINITE_TEXT = /^[+-]?(?:nan|infinity)$/iu;

/** Returns the recorded value verbatim; a non-finite number, non-finite literal text, or blank text is not a metric. */
export function formatMetricValue(value: number | string): string | null {
  if (typeof value === 'number') return Number.isFinite(value) ? String(value) : null;
  const text = cleanText(value);
  if (text === null || NON_FINITE_TEXT.test(text)) return null;
  return text;
}

function finiteDelta(value: number | null | undefined): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

export function isTraceableExperimentMetric(
  metric: ExperimentMetric | null | undefined,
): metric is ExperimentMetric {
  if (!metric || !cleanText(metric.key) || formatMetricValue(metric.value) === null) return false;
  const provenance = metric.provenance;
  return !!provenance
    && !!cleanText(provenance.runId)
    && !!cleanText(provenance.taskId)
    && !!cleanText(provenance.materialVersion);
}

export function metricDeltaTrend(metric: ExperimentMetric): DeltaTrend | null {
  const delta = finiteDelta(metric.delta);
  if (delta === null) return null;
  if (delta === 0) return 'flat';
  if (typeof metric.higherIsBetter !== 'boolean') return 'unknown';
  return (metric.higherIsBetter ? delta > 0 : delta < 0) ? 'better' : 'worse';
}

function trendMeaning(trend: DeltaTrend): string | null {
  switch (trend) {
    case 'better': return '改善';
    case 'worse': return '退化';
    case 'flat': return '持平';
    default: return null;
  }
}

function versionLabel(version: string): string {
  const value = version.trim();
  return /^v/i.test(value) ? value : `v${value}`;
}

function provenanceParts(metric: ExperimentMetric): string[] {
  const provenance = metric.provenance;
  const parts = [
    `Run ${provenance.runId.trim()}`,
    `Task ${provenance.taskId.trim()}`,
    `材料 ${versionLabel(provenance.materialVersion)}`,
  ];
  const environment = cleanText(provenance.environmentSummary);
  if (environment) parts.push(`环境 ${environment}`);
  return parts;
}

function ProvenanceSegments({ parts }: { parts: readonly string[] }) {
  return (
    <>
      {parts.map(part => (
        <span key={part} className="experiment-metrics-strip-prov">{part}</span>
      ))}
    </>
  );
}

function MetricItem({
  metric,
  onInspect,
}: {
  metric: ExperimentMetric;
  onInspect?: (metric: ExperimentMetric) => void;
}) {
  const value = formatMetricValue(metric.value);
  if (value === null) return null;

  const key = metric.key.trim();
  const unit = cleanText(metric.unit);
  const delta = finiteDelta(metric.delta);
  const trend = metricDeltaTrend(metric);
  const meaning = trend === null ? null : trendMeaning(trend);
  const direction = typeof metric.higherIsBetter === 'boolean'
    ? (metric.higherIsBetter ? '越高越好' : '越低越好')
    : null;
  const parts = provenanceParts(metric);
  const provenanceLabel = `${key} 的来源：${parts.join(' · ')}`;

  return (
    <li className="experiment-metrics-strip-item" data-trend={trend ?? undefined}>
      <div className="experiment-metrics-strip-reading">
        <span className="experiment-metrics-strip-key">{key}</span>
        {direction && (
          <span
            className="experiment-metrics-strip-direction"
            data-direction={metric.higherIsBetter ? 'higher' : 'lower'}
            role="img"
            aria-label={direction}
            title={direction}
          >
            {metric.higherIsBetter ? '↑' : '↓'}
          </span>
        )}
        <span className="experiment-metrics-strip-number">
          <strong className="experiment-metrics-strip-value">{value}</strong>
          {unit && <span className="experiment-metrics-strip-unit">{unit}</span>}
        </span>
        {delta !== null && (
          <span className="experiment-metrics-strip-delta" data-trend={trend ?? 'unknown'}>
            <span className="experiment-metrics-strip-delta-arrow" aria-hidden="true">
              {delta > 0 ? '↑' : delta < 0 ? '↓' : '→'}
            </span>
            <span className="experiment-metrics-strip-delta-change">{`${delta > 0 ? '+' : ''}${delta}`}</span>
            {meaning && <span className="experiment-metrics-strip-delta-meaning">{meaning}</span>}
          </span>
        )}
      </div>
      {onInspect ? (
        <button
          type="button"
          className="experiment-metrics-strip-provenance"
          aria-label={`查看 ${provenanceLabel}`}
          onClick={() => onInspect(metric)}
        >
          <ArrowUpRight className="experiment-metrics-strip-provenance-icon" size={12} aria-hidden="true" />
          <ProvenanceSegments parts={parts} />
        </button>
      ) : (
        <p className="experiment-metrics-strip-provenance experiment-metrics-strip-provenance--static">
          <ProvenanceSegments parts={parts} />
        </p>
      )}
    </li>
  );
}

/**
 * Renders only recorded, traceable experiment metrics. Empty or entirely untraceable input returns null, so an
 * ordinary coding task can mount this component without producing a shell or a placeholder.
 */
export default function ExperimentMetricsStrip({
  metrics,
  onInspectProvenance,
  className,
}: ExperimentMetricsStripProps) {
  const recorded = (metrics ?? []).filter(isTraceableExperimentMetric);
  if (!recorded.length) return null;

  const rootClassName = ['experiment-metrics-strip', className].filter(Boolean).join(' ');

  return (
    <section className={rootClassName} aria-label="实验指标">
      <header className="experiment-metrics-strip-head">
        <span className="experiment-metrics-strip-kicker">实验指标</span>
        <span className="experiment-metrics-strip-count">{recorded.length} 项已记录</span>
      </header>
      <ul className="experiment-metrics-strip-list">
        {recorded.map((metric, index) => (
          <MetricItem
            key={`${metric.key}:${metric.provenance.runId}:${metric.provenance.taskId}:${metric.provenance.materialVersion}:${index}`}
            metric={metric}
            onInspect={onInspectProvenance}
          />
        ))}
      </ul>
    </section>
  );
}
