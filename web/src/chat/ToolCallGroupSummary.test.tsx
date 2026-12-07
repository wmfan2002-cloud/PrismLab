import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import ToolCallGroupSummary, {
  summarizeToolCallGroup,
  type ToolCallGroupItem,
} from './ToolCallGroupSummary';
import RunTraceWaterfall, {
  WATERFALL_VIEWBOX_HEIGHT,
  WATERFALL_VIEWBOX_WIDTH,
  computeWaterfallLayout,
  type RunTraceSpan,
} from './RunTraceWaterfall';

const sourcePath = (name: string) => (
  existsSync(resolve(process.cwd(), 'src/chat', name))
    ? resolve(process.cwd(), 'src/chat', name)
    : resolve(process.cwd(), 'web/src/chat', name)
);

const SEVEN_DONE_ITEMS: ToolCallGroupItem[] = [
  { id: 't1', name: 'Read', kind: 'read', target: 'src/chat/ApprovalDialog.tsx', status: 'done', durationMs: 42 },
  { id: 't2', name: 'Read', kind: 'read', target: 'src/chat/QuestionDialog.tsx', status: 'done', durationMs: 38 },
  { id: 't3', name: 'Read', kind: 'read', target: 'src/styles/tokens.css', status: 'done', durationMs: 25 },
  { id: 't4', name: 'Read', kind: 'read', target: 'src/chat/turn-info-card.css', status: 'done', durationMs: 35 },
  { id: 't5', name: 'Edit', kind: 'edit', target: 'src/chat/ToolCallGroupSummary.tsx', status: 'done', durationMs: 160 },
  { id: 't6', name: 'Edit', kind: 'edit', target: 'src/chat/RunTraceWaterfall.tsx', status: 'done', durationMs: 200 },
  { id: 't7', name: 'Bash', kind: 'command', target: 'npm run check:ui-craft', status: 'done', durationMs: 900 },
];

describe('ToolCallGroupSummary', () => {
  it('groups categories accurately, defaults collapsed for >= 2 done items, and toggles expand/collapse', async () => {
    const user = userEvent.setup();
    const onSelectItem = vi.fn();
    const { container } = render(
      <ToolCallGroupSummary items={SEVEN_DONE_ITEMS} onSelectItem={onSelectItem} />,
    );

    const trigger = screen.getByRole('button', {
      name: /已执行 7 项操作 · 读取 4 · 编辑 2 · 命令 1/,
    });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    // Factual total duration: 42+38+25+35+160+200+900 = 1400ms => 1.4s
    expect(screen.getByText('1.4s')).toBeInTheDocument();
    expect(screen.queryByRole('list')).not.toBeInTheDocument();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    await user.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('list')).toBeInTheDocument();
    expect(screen.getAllByRole('listitem')).toHaveLength(7);
    expect(screen.getByText('npm run check:ui-craft').tagName).toBe('CODE');
    expect(screen.getByText('900ms')).toBeInTheDocument();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    await user.click(screen.getByRole('button', { name: /Bash.*npm run check:ui-craft/ }));
    expect(onSelectItem).toHaveBeenCalledTimes(1);
    expect(onSelectItem).toHaveBeenCalledWith(SEVEN_DONE_ITEMS[6]);

    await user.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('list')).not.toBeInTheDocument();
  });

  it('summarizes search, mcp, and omitted kind as other without fabricating missing durations', () => {
    const items: ToolCallGroupItem[] = [
      { id: 'a', name: 'Grep', kind: 'search', target: 'rtw-bar', status: 'done', durationMs: 120 },
      { id: 'b', name: 'mcp_docs', kind: 'mcp', target: 'docs.read', status: 'done' },
      { id: 'c', name: 'Custom', status: 'done', durationMs: 80 },
    ];
    const stats = summarizeToolCallGroup(items);
    expect(stats.summaryText).toBe('已执行 3 项操作 · 搜索 1 · MCP 1 · 其他 1');
    expect(stats.totalDurationMs).toBeNull();

    const { container } = render(<ToolCallGroupSummary items={items} defaultExpanded />);
    expect(screen.getByText('已执行 3 项操作 · 搜索 1 · MCP 1 · 其他 1')).toBeInTheDocument();
    expect(container.querySelector('.tcgs-duration')).toBeNull();
    // Individual known durations still appear inside rows, while missing duration stays absent.
    expect(screen.getByText('120ms')).toBeInTheDocument();
    expect(screen.getByText('80ms')).toBeInTheDocument();
  });

  it('shows live spinner and running badge when any item is running without fabricating duration', () => {
    const items: ToolCallGroupItem[] = [
      { id: 'r1', name: 'Read', kind: 'read', target: 'README.md', status: 'done', durationMs: 30 },
      { id: 'r2', name: 'Bash', kind: 'command', target: 'vitest run', status: 'running' },
    ];
    const { container } = render(<ToolCallGroupSummary items={items} />);

    const root = container.querySelector('.tcgs-root');
    expect(root).toHaveAttribute('data-status', 'running');
    expect(screen.getByText('正在执行 2 项操作 · 读取 1 · 命令 1')).toBeInTheDocument();
    expect(screen.getByText('进行中 1')).toBeInTheDocument();
    expect(container.querySelector('.tcgs-live-dot')).not.toBeNull();
    expect(container.querySelector('.tcgs-spin')).not.toBeNull();
    expect(container.querySelector('.tcgs-duration')).toBeNull();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('auto-expands and highlights error items by default, while honoring defaultExpanded={false}', async () => {
    const user = userEvent.setup();
    const items: ToolCallGroupItem[] = [
      { id: 'e1', name: 'Read', kind: 'read', target: 'src/index.ts', status: 'done', durationMs: 20 },
      { id: 'e2', name: 'Bash', kind: 'command', target: 'tsc -b', status: 'error', durationMs: 410 },
    ];

    const { container, unmount } = render(<ToolCallGroupSummary items={items} />);
    const trigger = screen.getByRole('button', { name: /已执行 2 项操作 · 读取 1 · 命令 1/ });
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('1 项失败')).toBeInTheDocument();
    expect(container.querySelector('.tcgs-item[data-status="error"]')).not.toBeNull();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // User can still manually collapse an errored group.
    await user.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    unmount();

    // Explicit defaultExpanded={false} keeps it collapsed initially while retaining error badge.
    render(<ToolCallGroupSummary items={items} defaultExpanded={false} />);
    expect(screen.getByRole('button', { name: /已执行 2 项操作/ })).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByText('1 项失败')).toBeInTheDocument();
  });

  it('renders nothing for an empty item list and stays strictly free of inline styles', () => {
    const { container } = render(<ToolCallGroupSummary items={[]} />);
    expect(container.firstChild).toBeNull();

    const source = readFileSync(sourcePath('ToolCallGroupSummary.tsx'), 'utf8');
    expect(source).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=\s*(?:\{|["'])/);
    expect(source).not.toContain('<style');
  });
});

describe('RunTraceWaterfall', () => {
  it('computes exact proportional SVG <rect> coordinates inside viewBox 0 0 240 16 with semantic classes and zero [style]', async () => {
    const user = userEvent.setup();
    const onSelectSpan = vi.fn();
    const spans: RunTraceSpan[] = [
      { id: 's1', label: '规划推理', category: 'llm', startMs: 1000, endMs: 1250, status: 'done' },
      { id: 's2', label: '读取与检索', category: 'tool', startMs: 1250, endMs: 1750, status: 'done' },
      { id: 's3', label: '等待审批', category: 'wait', startMs: 1500, endMs: 2000, status: 'done' },
      { id: 's4', label: '构建校验', category: 'review', startMs: 1750, endMs: 2000, status: 'error' },
    ];

    const layout = computeWaterfallLayout(spans);
    expect(layout?.observedWindowMs).toBe(1000);
    expect(layout?.totalLabel).toBe('总计 1.0s');

    const { container } = render(
      <RunTraceWaterfall spans={spans} onSelectSpan={onSelectSpan} />,
    );

    expect(screen.getByText('总计 1.0s')).toBeInTheDocument();
    expect(screen.getAllByText('250ms')).toHaveLength(2);
    expect(screen.getAllByText('500ms')).toHaveLength(2);

    const svgs = container.querySelectorAll('svg.rtw-svg');
    expect(svgs).toHaveLength(4);
    for (const svg of svgs) {
      expect(svg.getAttribute('viewBox')).toBe(`0 0 ${WATERFALL_VIEWBOX_WIDTH} ${WATERFALL_VIEWBOX_HEIGHT}`);
    }

    const bar1 = container.querySelector<SVGRectElement>('rect[data-span-id="s1"]')!;
    const bar2 = container.querySelector<SVGRectElement>('rect[data-span-id="s2"]')!;
    const bar3 = container.querySelector<SVGRectElement>('rect[data-span-id="s3"]')!;
    const bar4 = container.querySelector<SVGRectElement>('rect[data-span-id="s4"]')!;

    // s1: [1000..1250] => 0%..25% => x=0, width=60
    expect(bar1.getAttribute('x')).toBe('0');
    expect(bar1.getAttribute('width')).toBe('60');
    expect(bar1.getAttribute('rx')).toBe('3');
    expect(bar1.getAttribute('class')).toContain('rtw-bar-llm');

    // s2: [1250..1750] => 25%..75% => x=60, width=120
    expect(bar2.getAttribute('x')).toBe('60');
    expect(bar2.getAttribute('width')).toBe('120');
    expect(bar2.getAttribute('class')).toContain('rtw-bar-tool');

    // s3: [1500..2000] => 50%..100% => x=120, width=120
    expect(bar3.getAttribute('x')).toBe('120');
    expect(bar3.getAttribute('width')).toBe('120');
    expect(bar3.getAttribute('class')).toContain('rtw-bar-wait');

    // s4: [1750..2000], status='error' => x=180, width=60, error class overrides category color
    expect(bar4.getAttribute('x')).toBe('180');
    expect(bar4.getAttribute('width')).toBe('60');
    expect(bar4.getAttribute('class')).toContain('rtw-bar-error');

    await user.click(screen.getByRole('button', { name: /读取与检索/ }));
    expect(onSelectSpan).toHaveBeenCalledWith(spans[1]);

    // Strict CSP verification
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.innerHTML).not.toContain('style=');
  });

  it('renders a running span without endMs truthfully as 进行中 without fabricating duration', () => {
    const spans: RunTraceSpan[] = [
      { id: 'done-1', label: '上下文准备', category: 'tool', startMs: 5000, endMs: 5400, status: 'done' },
      { id: 'live-2', label: '模型生成', category: 'llm', startMs: 5200, endMs: null, status: 'running' },
    ];

    const { container, rerender } = render(<RunTraceWaterfall spans={spans} />);
    expect(screen.getByText('进行中 · 已观测 400ms')).toBeInTheDocument();
    expect(screen.getByText('400ms')).toBeInTheDocument();
    expect(screen.getByText('进行中')).toBeInTheDocument();

    const liveBar = container.querySelector<SVGRectElement>('rect[data-span-id="live-2"]')!;
    // startMs=5200 is halfway along [5000..5400], extending to trailing edge 240 => x=120, width=120
    expect(liveBar.getAttribute('x')).toBe('120');
    expect(liveBar.getAttribute('width')).toBe('120');
    expect(liveBar.getAttribute('class')).toContain('rtw-bar-llm');
    expect(liveBar.getAttribute('class')).toContain('rtw-bar-running');
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // Single running span with undefined endMs (no observed window yet)
    rerender(
      <RunTraceWaterfall
        spans={[{ id: 'solo', label: '启动中', category: 'wait', startMs: 9000, status: 'running' }]}
      />,
    );
    expect(screen.getAllByText('进行中').length).toBeGreaterThanOrEqual(2);
    const soloBar = container.querySelector<SVGRectElement>('rect[data-span-id="solo"]')!;
    expect(soloBar.getAttribute('x')).toBe('0');
    expect(Number(soloBar.getAttribute('width'))).toBeGreaterThan(0);
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('renders a non-running span with missing endMs as a short unrecorded marker without stretching to trailing edge', () => {
    const spans: RunTraceSpan[] = [
      { id: 'done-1', label: '上下文准备', category: 'tool', startMs: 1000, endMs: 1500, status: 'done' },
      { id: 'unrec-2', label: '历史调用', category: 'llm', startMs: 1100, endMs: null, status: 'done' },
      { id: 'unrec-err', label: '异常调用', category: 'wait', startMs: 1480, endMs: null, status: 'error' },
    ];

    const { container, rerender } = render(<RunTraceWaterfall spans={spans} />);
    expect(screen.getAllByText('耗时未记录')).toHaveLength(2);

    const unrecordedBar = container.querySelector<SVGRectElement>('rect[data-span-id="unrec-2"]')!;
    expect(unrecordedBar.getAttribute('x')).toBe('48');
    expect(unrecordedBar.getAttribute('width')).toBe('8');
    expect(unrecordedBar.getAttribute('class')).toContain('rtw-bar-unrecorded');
    expect(unrecordedBar.getAttribute('class')).not.toContain('rtw-bar-running');

    const nearEdgeBar = container.querySelector<SVGRectElement>('rect[data-span-id="unrec-err"]')!;
    expect(Number(nearEdgeBar.getAttribute('x')) + Number(nearEdgeBar.getAttribute('width'))).toBeLessThanOrEqual(WATERFALL_VIEWBOX_WIDTH);
    expect(nearEdgeBar.getAttribute('width')).toBe('8');
    expect(nearEdgeBar.getAttribute('class')).toContain('rtw-bar-error');
    expect(nearEdgeBar.getAttribute('class')).toContain('rtw-bar-unrecorded');

    // Solo completed span without endMs also stays compact instead of 24px open-running width
    rerender(
      <RunTraceWaterfall
        spans={[{ id: 'solo-done', label: '单独记录', category: 'tool', startMs: 9000, endMs: null, status: 'done' }]}
      />,
    );
    const soloDoneBar = container.querySelector<SVGRectElement>('rect[data-span-id="solo-done"]')!;
    expect(soloDoneBar.getAttribute('x')).toBe('0');
    expect(soloDoneBar.getAttribute('width')).toBe('8');
    expect(soloDoneBar.getAttribute('class')).toContain('rtw-bar-unrecorded');
    expect(soloDoneBar.getAttribute('class')).not.toContain('rtw-bar-running');
  });

  it('renders a clean truthful empty state when spans is empty and keeps source free of inline styles', () => {
    const { container } = render(<RunTraceWaterfall spans={[]} />);
    expect(screen.getByRole('status')).toHaveTextContent('暂无已观测的耗时片段。');
    expect(container.querySelector('svg')).toBeNull();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    const source = readFileSync(sourcePath('RunTraceWaterfall.tsx'), 'utf8');
    expect(source).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=\s*(?:\{|["'])/);
    expect(source).not.toContain('<style');
  });
});
