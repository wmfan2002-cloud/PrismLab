import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import ExperimentMetricsStrip, {
  formatMetricValue,
  isTraceableExperimentMetric,
  metricDeltaTrend,
  type ExperimentMetric,
} from './ExperimentMetricsStrip';

const sourcePath = (name: string) => existsSync(resolve(process.cwd(), 'src/materials', name))
  ? resolve(process.cwd(), 'src/materials', name)
  : resolve(process.cwd(), 'web/src/materials', name);

function metric(overrides: Partial<ExperimentMetric> = {}): ExperimentMetric {
  return {
    key: 'accuracy',
    value: 0.913,
    unit: '%',
    delta: 0.021,
    higherIsBetter: true,
    provenance: {
      runId: 'run-7',
      taskId: 'task-4',
      materialVersion: '12',
      environmentSummary: 'A100 · CUDA 12.4',
    },
    ...overrides,
  };
}

describe('ExperimentMetricsStrip', () => {
  it('renders nothing without recorded metrics, so non-experiment tasks get no shell', () => {
    const { container: withoutProp } = render(<ExperimentMetricsStrip />);
    expect(withoutProp).toBeEmptyDOMElement();
    expect(screen.queryByLabelText('实验指标')).not.toBeInTheDocument();

    const { container: empty } = render(<ExperimentMetricsStrip metrics={[]} />);
    expect(empty).toBeEmptyDOMElement();
    expect(empty.textContent).not.toMatch(/暂无|尚无|没有指标|未记录/);
  });

  it('renders the exact value, unit, delta and full provenance of a recorded metric', () => {
    const recorded = metric();
    render(<ExperimentMetricsStrip metrics={[recorded]} onInspectProvenance={vi.fn()} />);

    expect(screen.getByLabelText('实验指标')).toBeInTheDocument();
    expect(screen.getByText('实验指标')).toBeInTheDocument();
    expect(screen.getByText('1 项已记录')).toBeInTheDocument();
    expect(screen.getByText('accuracy')).toBeInTheDocument();
    expect(screen.getByText('0.913')).toBeInTheDocument();
    expect(screen.getByText('%')).toBeInTheDocument();
    expect(screen.getByText('+0.021')).toBeInTheDocument();
    expect(screen.getByText('改善')).toBeInTheDocument();
    expect(screen.getByRole('img', { name: '越高越好' })).toBeInTheDocument();

    expect(screen.getByText('Run run-7')).toBeInTheDocument();
    expect(screen.getByText('Task task-4')).toBeInTheDocument();
    expect(screen.getByText('材料 v12')).toBeInTheDocument();
    expect(screen.getByText('环境 A100 · CUDA 12.4')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /accuracy 的来源/ })).toHaveAccessibleName(
      '查看 accuracy 的来源：Run run-7 · Task task-4 · 材料 v12 · 环境 A100 · CUDA 12.4',
    );

    expect(formatMetricValue(recorded.value)).toBe('0.913');
  });

  it('hands the whole metric to provenance inspection', async () => {
    const user = userEvent.setup();
    const recorded = metric();
    const onInspectProvenance = vi.fn();
    render(<ExperimentMetricsStrip metrics={[recorded]} onInspectProvenance={onInspectProvenance} />);

    await user.click(screen.getByRole('button', { name: /查看 accuracy 的来源/ }));
    expect(onInspectProvenance).toHaveBeenCalledTimes(1);
    expect(onInspectProvenance).toHaveBeenCalledWith(recorded);
  });

  it('keeps provenance visible but non-interactive when no inspect handler is supplied', () => {
    render(<ExperimentMetricsStrip metrics={[metric()]} />);

    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    expect(screen.getByText('Run run-7')).toBeInTheDocument();
    expect(screen.getByText('Task task-4')).toBeInTheDocument();
    expect(screen.getByText('材料 v12')).toBeInTheDocument();
  });

  it('labels a delta as better, worse or flat only when the direction is declared', () => {
    expect(metricDeltaTrend(metric({ delta: 0.02, higherIsBetter: true }))).toBe('better');
    expect(metricDeltaTrend(metric({ delta: -0.02, higherIsBetter: true }))).toBe('worse');
    expect(metricDeltaTrend(metric({ delta: -0.02, higherIsBetter: false }))).toBe('better');
    expect(metricDeltaTrend(metric({ delta: 0 }))).toBe('flat');
    expect(metricDeltaTrend(metric({ delta: -0.02, higherIsBetter: null }))).toBe('unknown');
    expect(metricDeltaTrend(metric({ delta: Number.NaN }))).toBeNull();
    expect(metricDeltaTrend(metric({ delta: null }))).toBeNull();

    render(<ExperimentMetricsStrip metrics={[
      metric({ key: 'higher-gain', delta: 0.02, higherIsBetter: true }),
      metric({ key: 'higher-loss', delta: -0.02, higherIsBetter: true }),
      metric({ key: 'lower-gain', delta: -0.02, higherIsBetter: false }),
      metric({ key: 'steady', delta: 0 }),
      metric({ key: 'direction-absent', delta: -0.02, higherIsBetter: null }),
    ]} />);

    expect(screen.getAllByText('改善')).toHaveLength(2);
    expect(screen.getAllByText('退化')).toHaveLength(1);
    expect(screen.getAllByText('持平')).toHaveLength(1);
    const directionAbsent = screen.getByText('direction-absent').closest('li');
    expect(directionAbsent).toHaveAttribute('data-trend', 'unknown');
    expect(directionAbsent).not.toHaveTextContent('改善');
    expect(directionAbsent).not.toHaveTextContent('退化');
    expect(directionAbsent?.querySelector('.experiment-metrics-strip-direction')).toBeNull();
    expect(screen.getAllByRole('img', { name: '越高越好' })).toHaveLength(3);
    expect(screen.getByRole('img', { name: '越低越好' })).toBeInTheDocument();
  });

  it('keeps a recorded zero and exact formatted ranges while rejecting stringified non-finite numbers', () => {
    const nonFiniteStrings = [
      'NaN',
      ' nan ',
      '+NaN',
      '-NaN',
      'Infinity',
      ' -Infinity ',
      '+Infinity',
      'INFINITY',
    ];
    for (const raw of nonFiniteStrings) {
      expect(formatMetricValue(raw)).toBeNull();
      expect(isTraceableExperimentMetric(metric({ key: `bad-${raw}`, value: raw }))).toBe(false);
    }

    expect(formatMetricValue('0.82 ± 0.03')).toBe('0.82 ± 0.03');
    expect(formatMetricValue('12–15 ms')).toBe('12–15 ms');

    render(<ExperimentMetricsStrip metrics={[
      metric({ key: 'zero', value: 0, unit: '', delta: 0 }),
      metric({ key: 'interval', value: '0.82 ± 0.03', unit: null, delta: null }),
      metric({ key: 'latency-range', value: '12–15 ms', unit: null, delta: null }),
      ...nonFiniteStrings.map((raw, index) => metric({ key: `invalid-${index}`, value: raw })),
    ]} />);

    expect(screen.getAllByText('0')).toHaveLength(2);
    expect(screen.getByText('0.82 ± 0.03')).toBeInTheDocument();
    expect(screen.getByText('12–15 ms')).toBeInTheDocument();
    expect(screen.getByText('3 项已记录')).toBeInTheDocument();
    expect(screen.getAllByRole('img', { name: '越高越好' })).toHaveLength(3);
    expect(screen.queryByText(/NaN|Infinity/i)).not.toBeInTheDocument();
  });

  it('drops untraceable, blank and non-finite entries instead of showing unattributed numbers', () => {
    const valid = metric();
    const missingRun = metric({ key: 'missing-run', provenance: { ...valid.provenance, runId: '  ' } });
    const missingTask = metric({ key: 'missing-task', provenance: { ...valid.provenance, taskId: '' } });
    const missingVersion = metric({ key: 'missing-version', provenance: { ...valid.provenance, materialVersion: '' } });
    const blankValue = metric({ key: 'blank', value: '   ' });
    const nonFinite = metric({ key: 'non-finite', value: Number.POSITIVE_INFINITY });
    const blankKey = metric({ key: '  ' });
    const deltaGap = metric({ key: 'delta-gap', delta: Number.NaN });
    const dropped = [missingRun, missingTask, missingVersion, blankValue, nonFinite, blankKey];

    for (const entry of dropped) {
      expect(isTraceableExperimentMetric(entry)).toBe(false);
    }
    expect(isTraceableExperimentMetric(deltaGap)).toBe(true);

    render(<ExperimentMetricsStrip metrics={[...dropped, valid, deltaGap]} />);

    expect(screen.getByText('2 项已记录')).toBeInTheDocument();
    expect(screen.getByText('accuracy')).toBeInTheDocument();
    expect(screen.getByText('delta-gap')).toBeInTheDocument();
    for (const key of ['missing-run', 'missing-task', 'missing-version', 'blank', 'non-finite']) {
      expect(screen.queryByText(key)).not.toBeInTheDocument();
    }
    expect(screen.queryByText(/NaN|Infinity/)).not.toBeInTheDocument();
    expect(screen.getByText('delta-gap').closest('li')?.querySelector('.experiment-metrics-strip-delta')).toBeNull();

    const { container } = render(<ExperimentMetricsStrip metrics={dropped} />);
    expect(container).toBeEmptyDOMElement();
  });

  it('normalizes a version label without altering the recorded number and omits an unreported environment', () => {
    render(<ExperimentMetricsStrip metrics={[
      metric({
        key: 'with-v',
        higherIsBetter: null,
        provenance: { runId: 'r1', taskId: 't1', materialVersion: 'v7', environmentSummary: null },
      }),
    ]} />);

    expect(screen.getByText('材料 v7')).toBeInTheDocument();
    expect(screen.queryByText('材料 vv7')).not.toBeInTheDocument();
    expect(screen.queryByText(/^环境 /)).not.toBeInTheDocument();
    expect(screen.queryByRole('img', { name: '越高越好' })).not.toBeInTheDocument();
    expect(screen.queryByRole('img', { name: '越低越好' })).not.toBeInTheDocument();
  });

  it('stays CSP-safe and leaves CSS registration to the central stylesheet', () => {
    const { container } = render(<ExperimentMetricsStrip metrics={[metric()]} />);
    expect(container.innerHTML).not.toContain('style=');

    for (const file of ['ExperimentMetricsStrip.tsx', 'experiment-metrics-strip.css']) {
      const text = readFileSync(sourcePath(file), 'utf8');
      expect(text).not.toContain('style={');
      expect(text).not.toContain('<style');
      expect(text).not.toContain('dangerouslySetInnerHTML');
    }

    const component = readFileSync(sourcePath('ExperimentMetricsStrip.tsx'), 'utf8');
    expect(component).not.toMatch(/from\s+['"][^'"]*\.css['"]/);
    expect(component).not.toMatch(/import\s+['"][^'"]*\.css['"]/);

    const css = readFileSync(sourcePath('experiment-metrics-strip.css'), 'utf8');
    expect(css).toContain('.experiment-metrics-strip {');
    expect(css).toContain('var(--color-line)');
    expect(css).toMatch(/@media\s*\(pointer:\s*coarse\)[\s\S]*button\.experiment-metrics-strip-provenance[\s\S]*min-height:\s*(?:var\(--touch-target,\s*44px\)|44px)/);
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b/i);
  });
});
