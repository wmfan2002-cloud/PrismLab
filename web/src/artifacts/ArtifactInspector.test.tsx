import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import {
  ArtifactInspector,
  MAX_ORX_LINE_BYTES,
  aggregateOrxLines,
  buildSparklinePoints,
  normalizeOrxStream,
  parseOrxLine,
  type ContextManifestView,
  type RustExperimentMetricStream,
} from './index';

describe('orxClient ::orx:: parser & aggregator', () => {
  it('parses metric, progress, artifact, and status lines with Rust parity', () => {
    const metric = parseOrxLine('  ::orx:: metric zeta=2.5 step=42 loss=0.25  ');
    expect(metric).toEqual({
      type: 'metric',
      step: 42,
      metrics: { loss: 0.25, zeta: 2.5 },
    });
    expect(metric?.type === 'metric' && Object.keys(metric.metrics)).toEqual(['loss', 'zeta']);

    // No-space shorthand matches Rust strip_prefix("::orx::").trim_start()
    expect(parseOrxLine('::orx::metric accuracy=0.95')).toEqual({
      type: 'metric',
      step: null,
      metrics: { accuracy: 0.95 },
    });

    expect(parseOrxLine('::orx:: progress done=3 total=10 unit=steps eta_sec=17')).toEqual({
      type: 'progress',
      done: 3,
      total: 10,
      unit: 'steps',
      etaSec: 17,
    });

    expect(
      parseOrxLine('::orx:: artifact path=results\\plots\\loss.png kind=figure label="Loss curve"'),
    ).toEqual({
      type: 'artifact',
      path: 'results/plots/loss.png',
      kind: 'figure',
      label: 'Loss curve',
    });

    expect(
      parseOrxLine('::orx:: status phase=training note="saved \\"best\\" to C:\\\\tmp"'),
    ).toEqual({
      type: 'status',
      phase: 'training',
      note: 'saved "best" to C:\\tmp',
    });
  });

  it('rejects non-finite metrics, oversized lines, malformed syntax, and unsafe artifact paths', () => {
    for (const bad of ['NaN', 'nan', 'Infinity', '-Infinity', 'inf', '-inf']) {
      expect(parseOrxLine(`::orx:: metric loss=${bad}`)).toBeNull();
    }
    expect(parseOrxLine('::orx:: metric step=1')).toBeNull();
    expect(parseOrxLine('::orx:: metric loss=1 loss=2')).toBeNull();
    expect(parseOrxLine('::orx:: metric 1bad=2')).toBeNull();
    expect(parseOrxLine('ordinary output ::orx:: metric loss=1')).toBeNull();
    expect(parseOrxLine('::ORX:: metric loss=1')).toBeNull();
    expect(parseOrxLine('::orx:: status phase=run note="unterminated')).toBeNull();
    expect(parseOrxLine('::orx:: status phase=run note="quoted"tail')).toBeNull();
    expect(parseOrxLine('::orx:: progress done=-1 total=10')).toBeNull();
    expect(parseOrxLine('::orx:: progress done=1 total=0')).toBeNull();
    expect(parseOrxLine('::orx:: progress done=1 total=2 extra=3')).toBeNull();

    const oversized = `::orx:: metric x=1${' '.repeat(MAX_ORX_LINE_BYTES)}`;
    expect(parseOrxLine(oversized)).toBeNull();

    for (const unsafePath of [
      '../secret.txt',
      'a/../secret.txt',
      '/etc/passwd',
      'C:\\windows\\win.ini',
      'C:relative.txt',
      'bad\u0000path',
    ]) {
      expect(parseOrxLine(`::orx:: artifact path="${unsafePath}"`)).toBeNull();
    }
  });

  it('computes factual estimatedEtaSec only from >= 2 strictly advancing observations', () => {
    // 1 observation => null ETA (never fabricated)
    const onePoint = aggregateOrxLines([
      { line: '::orx:: progress done=10 total=100', observedAtMs: 1_000 },
    ]);
    expect(onePoint.progress?.estimatedEtaSec).toBeNull();

    // Non-increasing done or timestamp => null ETA
    const stagnant = aggregateOrxLines([
      { line: '::orx:: progress done=10 total=100', observedAtMs: 1_000 },
      { line: '::orx:: progress done=10 total=100', observedAtMs: 5_000 },
    ]);
    expect(stagnant.progress?.estimatedEtaSec).toBeNull();

    const sameTime = aggregateOrxLines([
      { line: '::orx:: progress done=10 total=100', observedAtMs: 5_000 },
      { line: '::orx:: progress done=30 total=100', observedAtMs: 5_000 },
    ]);
    expect(sameTime.progress?.estimatedEtaSec).toBeNull();

    // 2 strictly increasing points: +20 done over 10s => 70 remaining => 35s
    const twoPoints = aggregateOrxLines([
      { line: '::orx:: progress done=10 total=100 eta_sec=999', observedAtMs: 1_000 },
      { line: '::orx:: progress done=30 total=100 eta_sec=42', observedAtMs: 11_000 },
    ]);
    expect(twoPoints.progress?.reportedEtaSec).toBe(42);
    expect(twoPoints.progress?.estimatedEtaSec).toBe(35);

    // Completed => 0
    const completed = aggregateOrxLines([
      { line: '::orx:: progress done=100 total=100', observedAtMs: 12_000 },
    ]);
    expect(completed.progress?.estimatedEtaSec).toBe(0);
  });

  it('normalizes Rust snake_case ExperimentMetricStream and generates SVG sparkline points', () => {
    const rustStream: RustExperimentMetricStream = {
      series: {
        loss: {
          name: 'loss',
          points: [
            { step: 1, value: 0.8, observed_at_ms: 1_000 },
            { step: 2, value: 0.4, observed_at_ms: 2_000 },
            { step: 3, value: 0.2, observed_at_ms: 3_000 },
          ],
          min: 0.2,
          max: 0.8,
          latest: 0.2,
          dropped_points: 0,
        },
      },
      progress: {
        done: 5,
        total: 10,
        unit: 'epochs',
        reported_eta_sec: null,
        estimated_eta_sec: 25,
        observed_at_ms: 3_000,
      },
      artifacts: [
        { path: 'plots/loss.svg', kind: 'figure', label: 'Loss', observed_at_ms: 3_000 },
      ],
      latest_status: { phase: 'training', note: 'epoch 5', observed_at_ms: 3_000 },
      dropped_series: 0,
    };

    const normalized = normalizeOrxStream(rustStream);
    expect(normalized.series).toHaveLength(1);
    expect(normalized.progress?.estimatedEtaSec).toBe(25);
    const pts = buildSparklinePoints(normalized.series[0]!.points);
    expect(pts.split(' ')).toHaveLength(3);
  });
});

describe('ArtifactInspector five-tab component', () => {
  const sampleManifest: ContextManifestView = {
    run_id: 'run-exp-09',
    task_id: 'task-ablation',
    revision: 3,
    executor_instance: 'claude-worker-2',
    digest_sha256: 'a1b2c3d4e5f60718293a4b5c6d7e8f901234567890abcdef1234567890abcdef',
    members: [
      { instance_id: 'codex-main', role: 'coordinator', display_name: 'Codex 主控', model: 'gpt-6.2' },
    ],
    materials: [
      {
        material_id: 'mat-paper',
        version: 4,
        display_name: 'ablation-notes.md',
        content_sha256: 'b'.repeat(64),
        injected_bytes: 512,
      },
    ],
    skills: [
      {
        skill_id: 'stats-integrity',
        version: '2',
        delivery_mode: 'full_injected',
        reference_path: 'skills/stats-integrity/SKILL.md',
        core_sha256: 'c'.repeat(64),
        injected_bytes: 2048,
      },
      {
        skill_id: 'publication-figures',
        version: '1',
        delivery_mode: 'on_demand_reference',
        reference_path: 'skills/publication-figures/SKILL.md',
        core_sha256: null,
        injected_bytes: 0,
      },
    ],
    mcp_servers: [
      {
        server_id: 'mcp-papers',
        display_name: 'Paper Search MCP',
        tools: ['search_papers', 'fetch_bibtex'],
        injected_bytes: 256,
      },
    ],
    total_injected_bytes: 2816,
    truncated: false,
  };

  it('renders all 5 tabs, supports full keyboard navigation, and enforces strict CSP (zero inline styles)', async () => {
    const user = userEvent.setup();
    const onOpenFile = vi.fn();
    const onReferenceFile = vi.fn();

    const { container } = render(
      <ArtifactInspector
        title="消融实验检查"
        subtitle="run-exp-09 · r3"
        codeArtifacts={[
          {
            path: 'scripts/train_ablation.py',
            language: 'python',
            additions: 42,
            deletions: 7,
            summary: '新增学习率预热与 ::orx:: 指标输出',
            snippet: 'print("::orx:: metric step=1 loss=0.42")',
          },
        ]}
        logs={[
          { text: 'Starting experiment run...', observedAtMs: 1_000 },
          { text: '::orx:: status phase=training note="warmup complete"', observedAtMs: 1_500 },
          { text: '::orx:: metric step=1 loss=0.82 accuracy=0.61', observedAtMs: 2_000 },
          { text: '::orx:: progress done=10 total=100 unit=epochs', observedAtMs: 2_000 },
          { text: '::orx:: metric step=2 loss=0.41 accuracy=0.84', observedAtMs: 12_000 },
          { text: '::orx:: progress done=30 total=100 unit=epochs', observedAtMs: 12_000 },
          {
            text: '::orx:: artifact path=outputs/loss_curve.png kind=figure label="Loss 曲线"',
            observedAtMs: 12_500,
          },
        ]}
        messages={[
          {
            id: 'm2',
            senderLabel: 'Worker #2',
            receiverLabel: 'Codex 主控',
            deliveryStatus: 'delivered',
            timestampMs: 15_000,
            text: '已完成 30 epochs，验证集准确率升至 0.84。',
            kindLabel: '汇报结果',
          },
          {
            id: 'm1',
            senderLabel: 'Codex 主控',
            receiverLabel: 'Worker #2',
            deliveryStatus: 'delivered',
            timestampMs: 1_000,
            text: '请运行消融实验并输出 ::orx:: 指标。',
            kindLabel: '派发任务',
          },
        ]}
        environment={{
          runtime: 'Claude Code',
          model: 'claude-sonnet-4-6',
          reasoningEffort: 'high',
          workingDir: 'D:/project/prismlab/experiments',
          runId: 'run-exp-09',
        }}
        contextManifest={sampleManifest}
        reviews={[
          {
            id: 'rev-1',
            severity: 'blocker',
            summary: '随机种子未在 DataLoader worker 中固定，结果不可复现。',
            evidencePath: 'scripts/train_ablation.py',
            evidenceLine: 88,
            evidenceEndLine: 95,
            suggestion: '在 worker_init_fn 中显式设置 numpy 与 torch 种子。',
            reviewerLabel: '独立审查 · Codex',
            reviewedAtMs: 18_000,
          },
          {
            id: 'rev-2',
            severity: 'note',
            summary: '建议把最终曲线同步写入实验台账。',
            reviewerLabel: '独立审查 · Codex',
          },
        ]}
        onOpenFile={onOpenFile}
        onReferenceFile={onReferenceFile}
      />,
    );

    const tablist = screen.getByRole('tablist', { name: '研究工件检查器标签' });
    const tabs = within(tablist).getAllByRole('tab');
    expect(tabs.map(t => t.textContent)).toEqual([
      '代码1',
      '日志2',
      '消息2',
      '环境4',
      '评审2',
    ]);

    // 1. Code tab active by default
    expect(screen.getByText('scripts/train_ablation.py')).toBeInTheDocument();
    expect(screen.getByText('python')).toBeInTheDocument();
    expect(screen.getByText('+42')).toBeInTheDocument();
    expect(screen.getByText('-7')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '打开文件' }));
    expect(onOpenFile).toHaveBeenCalledWith({ path: 'scripts/train_ablation.py' });
    await user.click(screen.getByRole('button', { name: '引用到对话' }));
    expect(onReferenceFile).toHaveBeenCalledWith({ path: 'scripts/train_ablation.py' });

    // Keyboard navigation: ArrowRight -> 日志
    tabs[0]!.focus();
    await user.keyboard('{ArrowRight}');
    expect(tabs[1]).toHaveFocus();
    expect(tabs[1]).toHaveAttribute('aria-selected', 'true');

    // 2. Log & ::orx:: tab
    const orxCard = screen.getByRole('region', { name: '::orx:: 实验指标卡' });
    expect(orxCard).toBeInTheDocument();
    expect(within(orxCard).getByText('training')).toBeInTheDocument();
    expect(within(orxCard).getByText('30 / 100 epochs')).toBeInTheDocument();
    expect(within(orxCard).getByText('35s')).toBeInTheDocument();
    const progressEl = within(orxCard).getByRole('progressbar', { name: '实验进度' });
    expect(progressEl).toHaveAttribute('value', '30');
    expect(progressEl).toHaveAttribute('max', '100');

    const polylines = orxCard.querySelectorAll('svg.ainsp-sparkline polyline');
    expect(polylines).toHaveLength(2);
    expect(polylines[0]!.getAttribute('points')).toMatch(/\d+\.\d,\d+\.\d \d+\.\d,\d+\.\d/);
    expect(within(orxCard).getByText('outputs/loss_curve.png')).toBeInTheDocument();
    expect(screen.getByText('Starting experiment run...')).toBeInTheDocument();

    // Keyboard navigation: ArrowRight -> 消息
    tabs[1]!.focus();
    await user.keyboard('{ArrowRight}');
    expect(tabs[2]).toHaveAttribute('aria-selected', 'true');

    // 3. Messages tab (chronological order: m1 before m2)
    const msgItems = screen.getByRole('tabpanel').querySelectorAll('li');
    expect(msgItems).toHaveLength(2);
    expect(msgItems[0]!.textContent).toContain('请运行消融实验并输出 ::orx:: 指标。');
    expect(msgItems[1]!.textContent).toContain('已完成 30 epochs');

    // Keyboard navigation: ArrowRight -> 环境
    tabs[2]!.focus();
    await user.keyboard('{ArrowRight}');
    expect(tabs[3]).toHaveAttribute('aria-selected', 'true');

    // 4. Environment & ContextManifest tab
    expect(screen.getByText('Claude Code')).toBeInTheDocument();
    expect(screen.getByText('claude-sonnet-4-6')).toBeInTheDocument();
    expect(screen.getByText('sha256:a1b2c3d4e5f6')).toBeInTheDocument();

    const fullSection = container.querySelector('[data-section="skills-full"]') as HTMLElement;
    const onDemandSection = container.querySelector('[data-section="skills-ondemand"]') as HTMLElement;
    expect(within(fullSection).getByText('stats-integrity@2')).toBeInTheDocument();
    expect(within(fullSection).getByText('2.0 KB')).toBeInTheDocument();
    expect(within(onDemandSection).getByText('publication-figures@1')).toBeInTheDocument();
    expect(within(onDemandSection).getByText('0 B')).toBeInTheDocument();
    expect(screen.getByText('Paper Search MCP')).toBeInTheDocument();
    expect(screen.getByText('ablation-notes.md')).toBeInTheDocument();

    // Keyboard navigation: End -> 评审, Home -> 代码, ArrowLeft wraps to 评审
    tabs[3]!.focus();
    await user.keyboard('{End}');
    expect(tabs[4]).toHaveAttribute('aria-selected', 'true');

    // 5. Review tab
    expect(screen.getByText('阻断 1')).toBeInTheDocument();
    expect(screen.getByText('备注 1')).toBeInTheDocument();
    expect(
      screen.getByText('随机种子未在 DataLoader worker 中固定，结果不可复现。'),
    ).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'scripts/train_ablation.py:88-95' }));
    expect(onOpenFile).toHaveBeenCalledWith({
      path: 'scripts/train_ablation.py',
      line: 88,
      endLine: 95,
    });

    tabs[4]!.focus();
    await user.keyboard('{Home}');
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    await user.keyboard('{ArrowLeft}');
    expect(tabs[4]).toHaveAttribute('aria-selected', 'true');

    // Strict CSP DOM check: zero inline style attributes anywhere
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('shows factual "未足够样本计算" ETA with single ::orx:: progress observation', () => {
    render(
      <ArtifactInspector
        defaultTab="log"
        logs={[{ text: '::orx:: progress done=5 total=50 unit=steps', observedAtMs: 5_000 }]}
      />,
    );

    expect(screen.getByText('5 / 50 steps')).toBeInTheDocument();
    expect(screen.getByText('未足够样本计算')).toBeInTheDocument();
  });

  it('renders calm truthful empty states across all 5 tabs when no data is provided', async () => {
    const user = userEvent.setup();
    render(<ArtifactInspector />);

    expect(screen.getByText('当前运行暂无代码产物或文件改动记录。')).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: '日志' }));
    expect(screen.getByText('当前运行暂无执行日志或 ::orx:: 指标输出。')).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: '::orx:: 实验指标卡' })).not.toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: '消息' }));
    expect(screen.getByText('当前运行暂无跨 Agent 协作消息记录。')).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: '环境' }));
    expect(screen.getByText('当前运行暂无环境元数据或 ContextManifest 审计清单。')).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: '评审' }));
    expect(screen.getByText('当前运行尚无独立评审记录。')).toBeInTheDocument();
  });
});
