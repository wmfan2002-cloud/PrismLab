import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { ContextReading, TurnUsage } from './feed/types';
import ContextInspectorCard, {
  NOT_REPORTED,
  compositionGap,
  headroomTone,
  tokenComposition,
} from './ContextInspectorCard';

const observedAt = Date.UTC(2026, 10, 26, 6, 15, 42);

function reading(used: number | null, window: number | null, at: number | null = observedAt): ContextReading {
  return { used_tokens: used, window_tokens: window, observed_at_ms: at };
}

function usage(overrides: Partial<TurnUsage> = {}): TurnUsage {
  return {
    source: 'upstream',
    scope: 'last_request',
    input_includes_cache: true,
    input_tokens: 30000,
    output_tokens: 1200,
    cost_usd: null,
    metering: {
      token_coverage: null,
      cache_read_tokens: 24000,
      cache_write_tokens: null,
      cost_usd: null,
      session_cost_usd: null,
      token_counter_regressed: false,
      cumulative_regressed: false,
    },
    ...overrides,
  };
}

const sourcePath = (name: string) => existsSync(resolve(process.cwd(), 'src/chat', name))
  ? resolve(process.cwd(), 'src/chat', name)
  : resolve(process.cwd(), 'web/src/chat', name);

describe('ContextInspectorCard', () => {
  it('renders only native facts and marks every unreported field', () => {
    const { container } = render(
      <ContextInspectorCard open context={reading(41200, 128000)} usage={usage()} sessionLabel="Codex · main" />,
    );

    expect(screen.getByText('上下文快照')).toBeInTheDocument();
    expect(screen.getByText('41,200 / 128,000 tokens（32%）')).toBeInTheDocument();
    expect(screen.getByText('32%')).toBeInTheDocument();
    expect(screen.getByText('剩余空间')).toBeInTheDocument();
    expect(screen.getByText('86,800')).toBeInTheDocument();

    // Reported cache facts drive the legend; unreported ones stay honest instead of becoming zero.
    expect(screen.getAllByText('缓存读取').length).toBeGreaterThanOrEqual(2);
    expect(screen.getAllByText(NOT_REPORTED).length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText('是')).toBeInTheDocument();
    expect(screen.getByText(/统计范围 最近一次请求/)).toBeInTheDocument();

    // No fabricated context categories.
    expect(container.textContent).not.toMatch(/系统提示|system prompt|工具定义|历史消息/);
  });

  it('keeps a reported zero distinct from an unreported field', () => {
    const zeroUsage = usage({
      input_tokens: 0,
      output_tokens: 0,
      input_includes_cache: false,
      metering: {
        token_coverage: null,
        cache_read_tokens: null,
        cache_write_tokens: null,
        cost_usd: null,
        session_cost_usd: null,
        token_counter_regressed: false,
        cumulative_regressed: false,
      },
    });
    const { container } = render(
      <ContextInspectorCard open context={reading(0, 200000)} usage={zeroUsage} />,
    );

    expect(screen.getByText('0 / 200,000 tokens（0%）')).toBeInTheDocument();
    expect(screen.getAllByText('200,000').length).toBeGreaterThanOrEqual(2);
    expect(screen.getAllByText('0').length).toBeGreaterThanOrEqual(2);
    expect(container.querySelector('svg.context-inspector-composition')).toBeNull();
    expect(screen.getByText(compositionGap(zeroUsage))).toBeInTheDocument();
  });

  it('shows no percentage or headroom status when the window is unreported', () => {
    render(<ContextInspectorCard open context={reading(50000, null)} usage={null} />);

    expect(screen.getByText('50,000 tokens（未报告窗口）')).toBeInTheDocument();
    expect(screen.getByText('—')).toBeInTheDocument();
    expect(screen.queryByText('余量偏低')).not.toBeInTheDocument();
    expect(screen.queryByText('接近上限')).not.toBeInTheDocument();
    expect(screen.getByText('本轮无 Token 分项。')).toBeInTheDocument();
  });

  it('freezes the snapshot on open and only moves after 刷新快照', async () => {
    const user = userEvent.setup();
    const { container, rerender } = render(
      <ContextInspectorCard open context={reading(10000, 100000)} usage={usage()} />,
    );
    const root = () => container.querySelector('.context-inspector');
    expect(root()?.getAttribute('data-generation')).toBe('1');
    expect(screen.getByText('10%')).toBeInTheDocument();

    // A background SSE tick updates the props while the reader keeps looking at the old numbers.
    rerender(<ContextInspectorCard open context={reading(95000, 100000)} usage={usage({ input_tokens: 90000 })} />);
    expect(screen.getByText('10%')).toBeInTheDocument();
    expect(root()?.getAttribute('data-generation')).toBe('1');
    expect(screen.queryByText('接近上限')).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '刷新快照' }));
    expect(screen.getByText('95%')).toBeInTheDocument();
    expect(root()?.getAttribute('data-generation')).toBe('2');
    expect(screen.getByText('接近上限')).toBeInTheDocument();
  });

  it('releases the snapshot on close and captures again on the next open', () => {
    const { container, rerender } = render(<ContextInspectorCard open context={reading(10000, 100000)} />);
    expect(screen.getByText('10%')).toBeInTheDocument();

    rerender(<ContextInspectorCard open={false} context={reading(10000, 100000)} />);
    expect(container.firstChild).toBeNull();

    rerender(<ContextInspectorCard open context={reading(55000, 100000)} />);
    expect(screen.getByText('55%')).toBeInTheDocument();
    expect(container.querySelector('.context-inspector')?.getAttribute('data-generation')).toBe('1');
  });

  it('reports headroom only at or above 80% / 90%, and only from two reported numbers', () => {
    expect(headroomTone(null)).toBeNull();
    expect(headroomTone(79)).toBe('quiet');
    expect(headroomTone(80)).toBe('warning');
    expect(headroomTone(89)).toBe('warning');
    expect(headroomTone(90)).toBe('critical');

    const { rerender } = render(<ContextInspectorCard open context={reading(80000, 100000)} />);
    expect(screen.getByText('余量偏低')).toBeInTheDocument();
    expect(screen.queryByText('接近上限')).not.toBeInTheDocument();

    rerender(<ContextInspectorCard open={false} />);
    rerender(<ContextInspectorCard open context={reading(90000, 100000)} />);
    expect(screen.getByText('接近上限')).toBeInTheDocument();
  });

  it('joins cache reads with input only when the runtime said input already contains them', () => {
    expect(tokenComposition(null)).toBeNull();
    expect(tokenComposition(usage())).toEqual({
      segments: [
        { key: 'input', label: '输入（不含缓存）', tokens: 6000 },
        { key: 'cache-read', label: '缓存读取', tokens: 24000 },
        { key: 'output', label: '输出', tokens: 1200 },
      ],
      total: 31200,
    });

    expect(tokenComposition(usage({ input_includes_cache: null }))).toBeNull();
    expect(tokenComposition(usage({ input_tokens: null }))).toBeNull();

    expect(tokenComposition(usage({
      input_includes_cache: false,
      metering: {
        token_coverage: null,
        cache_read_tokens: 24000,
        cache_write_tokens: 800,
        cost_usd: null,
        session_cost_usd: null,
        token_counter_regressed: false,
        cumulative_regressed: false,
      },
    }))?.segments.map(segment => segment.key)).toEqual(['input', 'cache-read', 'cache-write', 'output']);
  });

  it('refuses to compose a proportion when cache reads exceed a cache-inclusive input count', () => {
    const inconsistent = usage({
      input_tokens: 1000,
      input_includes_cache: true,
      metering: {
        token_coverage: null,
        cache_read_tokens: 4000,
        cache_write_tokens: null,
        cost_usd: null,
        session_cost_usd: null,
        token_counter_regressed: false,
        cumulative_regressed: false,
      },
    });

    expect(tokenComposition(inconsistent)).toBeNull();
    expect(compositionGap(inconsistent)).toBe('缓存读取量大于已报告输入量。');

    const { container } = render(<ContextInspectorCard open usage={inconsistent} />);
    expect(container.querySelector('svg.context-inspector-composition')).toBeNull();
    expect(screen.getByText('缓存读取量大于已报告输入量。')).toBeInTheDocument();
    // Both raw numbers stay as reported: no silent clamp of 4,000 down to 1,000.
    expect(screen.getByText('1,000')).toBeInTheDocument();
    expect(screen.getByText('4,000')).toBeInTheDocument();

    // An input that is entirely cache reads is consistent, so it still composes.
    expect(tokenComposition(usage({
      input_tokens: 24000,
      metering: {
        token_coverage: null,
        cache_read_tokens: 24000,
        cache_write_tokens: null,
        cost_usd: null,
        session_cost_usd: null,
        token_counter_regressed: false,
        cumulative_regressed: false,
      },
    }))?.segments.map(segment => segment.key)).toEqual(['cache-read', 'output']);
  });

  it('names the token breakdown for the scope the runtime reported', () => {
    const cases = [
      ['turn_total', '本轮分项', '本轮已报告 Token 构成'],
      ['last_request', '最近请求分项', '最近一次请求已报告 Token 构成'],
      ['last_message', '最近消息分项', '最近一条消息已报告 Token 构成'],
    ] as const;

    for (const [scope, kicker, title] of cases) {
      const { container, unmount } = render(
        <ContextInspectorCard open context={reading(1, 100)} usage={usage({ scope })} />,
      );
      expect(screen.getByText(kicker)).toBeInTheDocument();
      expect(screen.getByRole('region', { name: title })).toBeInTheDocument();
      expect(container.querySelector('svg.context-inspector-composition')?.getAttribute('aria-label'))
        .toBe(`${title}，共 31,200 tokens`);
      unmount();
    }

    const { container } = render(<ContextInspectorCard open usage={usage({ scope: null })} />);
    expect(screen.getByText('已报告 Token 分项')).toBeInTheDocument();
    expect(container.querySelector('svg.context-inspector-composition')?.getAttribute('aria-label'))
      .toBe('已报告 Token 构成，共 31,200 tokens');
  });

  it('draws the bars with SVG geometry only and keeps both files free of inline styles', () => {
    const { container } = render(<ContextInspectorCard open context={reading(41200, 128000)} usage={usage()} />);

    const bar = container.querySelector('svg.context-inspector-bar');
    expect(bar?.getAttribute('viewBox')).toBe('0 0 1000 10');
    expect(bar?.getAttribute('preserveAspectRatio')).toBe('none');
    expect(bar?.querySelector('.context-inspector-bar-fill')?.getAttribute('width')).toBe('320');

    const composition = container.querySelector('svg.context-inspector-composition');
    expect(composition?.getAttribute('viewBox')).toBe('0 0 1000 10');
    expect(composition?.querySelectorAll('rect')).toHaveLength(3);

    expect(container.innerHTML).not.toContain('style=');

    for (const file of ['ContextInspectorCard.tsx', 'context-inspector-card.css']) {
      const text = readFileSync(sourcePath(file), 'utf8');
      expect(text).not.toContain('style={');
      expect(text).not.toContain('<style');
    }
  });

  it('stays read-only: no editing, compaction or approval controls', () => {
    const onClose = vi.fn();
    render(<ContextInspectorCard open context={reading(41200, 128000)} usage={usage()} onClose={onClose} />);

    expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /压缩|编辑|清除|apply/i })).not.toBeInTheDocument();
    expect(screen.getAllByRole('button')).toHaveLength(2);
    expect(screen.getByText('只读快照。')).toBeInTheDocument();
  });

  it('closes through the quiet icon button', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(<ContextInspectorCard open context={reading(41200, 128000)} onClose={onClose} />);

    await user.click(screen.getByRole('button', { name: '关闭快照' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
