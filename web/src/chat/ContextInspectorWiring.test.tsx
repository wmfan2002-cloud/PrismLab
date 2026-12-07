import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { feedInstances, turnView } from '../test/feedFixtures';
import { ComposerContextIndicator } from './ComposerSelectors';
import { NOT_REPORTED } from './ContextInspectorCard';
import type { ContextReading, TurnUsage } from './feed/types';
import TurnInfoCard from './TurnInfoCard';

const observedAt = Date.UTC(2026, 10, 26, 8, 12, 30);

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

const sourcePath = (name: string) => (
  existsSync(resolve(process.cwd(), 'src/chat', name))
    ? resolve(process.cwd(), 'src/chat', name)
    : resolve(process.cwd(), 'web/src/chat', name)
);

describe('ContextInspectorCard wiring in ComposerContextIndicator', () => {
  it('preserves hover preview and pinned offline estimator, then opens a frozen snapshot that resists SSE updates until 刷新快照', async () => {
    const user = userEvent.setup();
    const { container, rerender } = render(
      <ComposerContextIndicator context={reading(12800, 128000)} usage={usage()} />,
    );

    const trigger = screen.getByRole('button', { name: /^上下文 \d/ });

    // Hover preview still shows live breakdown and click cue.
    await user.hover(trigger);
    expect(screen.getByRole('tooltip', { name: '上下文窗口预览' })).toBeInTheDocument();
    expect(screen.getByText('点击查看明细')).toBeInTheDocument();

    // Click pins the popover with the live overview and offline estimator intact.
    await user.click(trigger);
    const dialog = screen.getByRole('dialog', { name: '上下文与 Token 明细' });
    expect(within(dialog).getByRole('textbox', { name: '离线 Token 估算器' })).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: '实时概览' })).toHaveAttribute('aria-pressed', 'true');
    expect(within(dialog).getByRole('button', { name: '冻结快照' })).toHaveAttribute('aria-pressed', 'false');

    // Switch to frozen snapshot view.
    await user.click(within(dialog).getByRole('button', { name: '冻结快照' }));
    const inspector = within(dialog).getByRole('region', { name: '上下文快照（只读）' });
    expect(inspector).toHaveAttribute('data-generation', '1');
    expect(within(inspector).getByText('12,800 / 128,000 tokens（10%）')).toBeInTheDocument();
    expect(within(inspector).getByText(/当前对话/)).toBeInTheDocument();
    expect(container.innerHTML).not.toContain('style=');

    // Background SSE updates props, yet the frozen snapshot numbers stay fixed.
    rerender(
      <ComposerContextIndicator
        context={reading(115200, 128000)}
        usage={usage({ input_tokens: 96000, output_tokens: 4800 })}
      />,
    );
    expect(trigger).toHaveTextContent('90%');
    expect(within(inspector).getByText('12,800 / 128,000 tokens（10%）')).toBeInTheDocument();
    expect(inspector).toHaveAttribute('data-generation', '1');
    expect(within(inspector).queryByText('接近上限')).not.toBeInTheDocument();

    // Clicking 刷新快照 inside ContextInspectorCard must not dismiss the pinned popover via onPointerDown.
    await user.click(within(inspector).getByRole('button', { name: '刷新快照' }));
    expect(screen.getByRole('dialog', { name: '上下文与 Token 明细' })).toBeInTheDocument();
    expect(inspector).toHaveAttribute('data-generation', '2');
    expect(within(inspector).getByText('115,200 / 128,000 tokens（90%）')).toBeInTheDocument();
    expect(within(inspector).getByText('接近上限')).toBeInTheDocument();

    // Clicking 关闭快照 returns to live overview without dismissing the pinned popover.
    await user.click(within(inspector).getByRole('button', { name: '关闭快照' }));
    const stillPinned = screen.getByRole('dialog', { name: '上下文与 Token 明细' });
    expect(within(stillPinned).queryByRole('region', { name: '上下文快照（只读）' })).not.toBeInTheDocument();
    expect(within(stillPinned).getByRole('textbox', { name: '离线 Token 估算器' })).toBeInTheDocument();
  });

  it('closes the frozen snapshot popover cleanly on Escape and restores focus to the ring trigger', async () => {
    const user = userEvent.setup();
    render(<ComposerContextIndicator context={reading(41200, 128000)} usage={usage()} />);

    const trigger = screen.getByRole('button', { name: /^上下文 \d/ });
    await user.click(trigger);
    await user.click(screen.getByRole('button', { name: '冻结快照' }));
    expect(screen.getByRole('region', { name: '上下文快照（只读）' })).toBeInTheDocument();

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog', { name: '上下文与 Token 明细' })).not.toBeInTheDocument();
    expect(screen.queryByRole('region', { name: '上下文快照（只读）' })).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
  });

  it('dismisses on outside pointerdown and captures a fresh snapshot when reopened', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <ComposerContextIndicator context={reading(20000, 100000)} usage={usage()} />,
    );

    const trigger = screen.getByRole('button', { name: /^上下文 \d/ });
    await user.click(trigger);
    await user.click(screen.getByRole('button', { name: '冻结快照' }));
    expect(screen.getByText('20,000 / 100,000 tokens（20%）')).toBeInTheDocument();

    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole('dialog', { name: '上下文与 Token 明细' })).not.toBeInTheDocument();

    rerender(<ComposerContextIndicator context={reading(65000, 100000)} usage={usage()} />);
    await user.click(trigger);
    await user.click(screen.getByRole('button', { name: '冻结快照' }));
    const inspector = screen.getByRole('region', { name: '上下文快照（只读）' });
    expect(inspector).toHaveAttribute('data-generation', '1');
    expect(within(inspector).getByText('65,000 / 100,000 tokens（65%）')).toBeInTheDocument();
  });

  it('leaves Escape to the focused control when only the hover preview is open', async () => {
    const user = userEvent.setup();
    render(
      <>
        <ComposerContextIndicator context={reading(12800, 128000)} usage={usage()} />
        <input aria-label="草稿" />
      </>,
    );

    const trigger = screen.getByRole('button', { name: /^上下文 \d/ });
    const draft = screen.getByRole('textbox', { name: '草稿' });
    await user.hover(trigger);
    expect(screen.getByRole('tooltip', { name: '上下文窗口预览' })).toBeInTheDocument();

    draft.focus();
    expect(fireEvent.keyDown(draft, { key: 'Escape' })).toBe(true);
    expect(draft).toHaveFocus();
    expect(screen.queryByRole('tooltip', { name: '上下文窗口预览' })).not.toBeInTheDocument();
  });

  it('does not hijack Escape while a modal dialog is open', async () => {
    const user = userEvent.setup();
    render(
      <>
        <ComposerContextIndicator context={reading(41200, 128000)} usage={usage()} />
        <div role="dialog" aria-modal="true" aria-label="需要确认">
          <button type="button">确认</button>
        </div>
      </>,
    );

    await user.click(screen.getByRole('button', { name: /^上下文 \d/ }));
    expect(screen.getByRole('dialog', { name: '上下文与 Token 明细' })).toBeInTheDocument();

    const confirm = screen.getByRole('button', { name: '确认' });
    confirm.focus();
    expect(fireEvent.keyDown(confirm, { key: 'Escape' })).toBe(true);
    expect(confirm).toHaveFocus();
    expect(screen.getByRole('dialog', { name: '上下文与 Token 明细' })).toBeInTheDocument();
  });

  it('drops pinned and snapshot state when the reading disappears, so the next reading starts closed', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <ComposerContextIndicator context={reading(20000, 100000)} usage={usage()} />,
    );

    await user.click(screen.getByRole('button', { name: /^上下文 \d/ }));
    await user.click(screen.getByRole('button', { name: '冻结快照' }));
    expect(screen.getByRole('region', { name: '上下文快照（只读）' })).toBeInTheDocument();

    rerender(<ComposerContextIndicator context={reading(null, 100000)} usage={null} />);
    expect(screen.queryByRole('button', { name: /^上下文 \d/ })).not.toBeInTheDocument();

    rerender(<ComposerContextIndicator context={reading(30000, 100000)} usage={usage()} />);
    expect(screen.getByRole('button', { name: /^上下文 \d/ })).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('dialog', { name: '上下文与 Token 明细' })).not.toBeInTheDocument();
    expect(screen.queryByRole('tooltip', { name: '上下文窗口预览' })).not.toBeInTheDocument();
    expect(screen.queryByRole('region', { name: '上下文快照（只读）' })).not.toBeInTheDocument();
  });
});

describe('ContextInspectorCard wiring in TurnInfoCard', () => {
  it('omits the context snapshot trigger when a turn reports neither usage nor context', () => {
    render(<TurnInfoCard turn={turnView({ usage: null, context: null })} instances={feedInstances} onClose={vi.fn()} />);

    expect(screen.queryByRole('button', { name: '上下文快照' })).not.toBeInTheDocument();
  });

  it('opens a frozen snapshot for a turn with reported context and usage, stays frozen across background updates, and closes cleanly', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    const initialTurn = turnView({
      id: 'turn-live',
      state: 'running',
      ended_at_ms: null,
      context: reading(41200, 128000),
      usage: usage({ input_tokens: 30000, output_tokens: 1200 }),
    });

    const { container, rerender } = render(
      <TurnInfoCard turn={initialTurn} instances={feedInstances} turnIndex={1} totalTurns={3} onClose={onClose} />,
    );

    const card = screen.getByRole('complementary', { name: '本轮详情' });
    const snapshotTrigger = within(card).getByRole('button', { name: '上下文快照' });
    expect(snapshotTrigger).toHaveAttribute('aria-expanded', 'false');

    await user.click(snapshotTrigger);
    expect(snapshotTrigger).toHaveAttribute('aria-expanded', 'true');
    const inspector = within(card).getByRole('region', { name: '上下文快照（只读）' });
    expect(within(inspector).getByText('41,200 / 128,000 tokens（32%）')).toBeInTheDocument();
    expect(within(inspector).getByText(/分析实例 · 第 2 轮/)).toBeInTheDocument();
    expect(container.innerHTML).not.toContain('style=');

    // Same-turn live updates stay frozen until explicitly refreshed.
    rerender(
      <TurnInfoCard
        turn={{ ...initialTurn, context: reading(102400, 128000), usage: usage({ input_tokens: 80000, output_tokens: 3200 }) }}
        instances={feedInstances}
        turnIndex={1}
        totalTurns={3}
        onClose={onClose}
      />,
    );
    expect(within(inspector).getByText('41,200 / 128,000 tokens（32%）')).toBeInTheDocument();
    await user.click(within(inspector).getByRole('button', { name: '刷新快照' }));
    expect(within(inspector).getByText('102,400 / 128,000 tokens（80%）')).toBeInTheDocument();

    // Closing the snapshot keeps TurnInfoCard open and restores focus to its trigger.
    await user.click(within(inspector).getByRole('button', { name: '关闭快照' }));
    expect(onClose).not.toHaveBeenCalled();
    expect(within(card).queryByRole('region', { name: '上下文快照（只读）' })).not.toBeInTheDocument();
    expect(snapshotTrigger).toHaveAttribute('aria-expanded', 'false');
    expect(snapshotTrigger).toHaveFocus();
  });

  it('stays honest with 原生未报告 when a turn reports only partial usage without context, and resets when switching turns', async () => {
    const user = userEvent.setup();
    const firstTurn = turnView({
      id: 'turn-partial',
      context: null,
      usage: {
        source: 'upstream',
        scope: 'last_request',
        input_includes_cache: true,
        input_tokens: 12000,
        output_tokens: null,
        cost_usd: 0.0123,
      },
    });
    const secondTurn = turnView({
      id: 'turn-next',
      context: reading(64000, 128000),
      usage: null,
    });

    const { rerender } = render(
      <TurnInfoCard turn={firstTurn} instances={feedInstances} onClose={vi.fn()} />,
    );

    await user.click(screen.getByRole('button', { name: '上下文快照' }));
    const inspector = screen.getByRole('region', { name: '上下文快照（只读）' });
    expect(within(inspector).getByText('尚无原生读数')).toBeInTheDocument();
    expect(within(inspector).getAllByText(NOT_REPORTED).length).toBeGreaterThanOrEqual(4);
    expect(within(inspector).getByText('输入或输出原生未报告。')).toBeInTheDocument();

    // Navigating to another turn closes the old snapshot so facts never bleed across turns.
    rerender(<TurnInfoCard turn={secondTurn} instances={feedInstances} onClose={vi.fn()} />);
    expect(screen.queryByRole('region', { name: '上下文快照（只读）' })).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '上下文快照' }));
    expect(screen.getByText('64,000 / 128,000 tokens（50%）')).toBeInTheDocument();
    expect(screen.getByText('本轮无 Token 分项。')).toBeInTheDocument();
  });

  it('keeps ComposerSelectors.tsx and TurnInfoCard.tsx free of inline style attributes and style tags', () => {
    for (const file of ['ComposerSelectors.tsx', 'TurnInfoCard.tsx']) {
      const source = readFileSync(sourcePath(file), 'utf8');
      expect(source).not.toContain('style={');
      expect(source).not.toContain('<style');
    }
  });

  it('collapses the nested snapshot before the sheet on Escape, then restores focus to the inspected turn', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(
      <>
        <div className="transcript-turn" data-inspected="true">
          <button type="button" className="turn-details-toggle">详情</button>
        </div>
        <TurnInfoCard
          turn={turnView({ id: 'turn-esc', context: reading(41200, 128000), usage: usage() })}
          instances={feedInstances}
          onClose={onClose}
        />
      </>,
    );

    await user.click(screen.getByRole('button', { name: '上下文快照' }));
    expect(screen.getByRole('region', { name: '上下文快照（只读）' })).toBeInTheDocument();

    await user.keyboard('{Escape}');
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.queryByRole('region', { name: '上下文快照（只读）' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '上下文快照' })).toHaveFocus();

    await user.keyboard('{Escape}');
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('button', { name: '详情' })).toHaveFocus();
  });
});
