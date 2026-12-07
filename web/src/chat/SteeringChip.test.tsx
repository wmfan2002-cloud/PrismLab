import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import {
  SteeringChip,
  SteeringTraceStrip,
  steeringChipMeta,
  type SteeringDeliveryMode,
  type SteeringReceiptState,
  type SteeringTraceItem,
} from './SteeringChip';

const sourcePath = (name: string) =>
  existsSync(resolve(process.cwd(), 'src/chat', name))
    ? resolve(process.cwd(), 'src/chat', name)
    : resolve(process.cwd(), 'web/src/chat', name);

describe('steeringChipMeta & SteeringChip', () => {
  const cases: Array<{
    mode: SteeringDeliveryMode;
    state: SteeringReceiptState;
    expectedLabel: string;
    expectedTone: string;
    expectedRole: 'status' | 'alert';
  }> = [
    {
      mode: 'next_turn',
      state: 'queued',
      expectedLabel: '下轮送达 · 排队中',
      expectedTone: 'neutral',
      expectedRole: 'status',
    },
    {
      mode: 'next_turn',
      state: 'delivered',
      expectedLabel: '下轮已送达',
      expectedTone: 'success',
      expectedRole: 'status',
    },
    {
      mode: 'steer_current_turn',
      state: 'queued',
      expectedLabel: '当前轮插话 · 投递中',
      expectedTone: 'live',
      expectedRole: 'status',
    },
    {
      mode: 'steer_current_turn',
      state: 'delivered',
      expectedLabel: '已注入当前轮',
      expectedTone: 'live',
      expectedRole: 'status',
    },
    {
      mode: 'steer_current_turn',
      state: 'failed_retained',
      expectedLabel: '插话未生效 · 已保留队列',
      expectedTone: 'warning',
      expectedRole: 'alert',
    },
  ];

  it.each(cases)(
    'renders honest label, tone, and ARIA role for $mode × $state',
    ({ mode, state, expectedLabel, expectedTone, expectedRole }) => {
      const meta = steeringChipMeta(mode, state);
      expect(meta.label).toBe(expectedLabel);
      expect(meta.tone).toBe(expectedTone);
      expect(meta.role).toBe(expectedRole);

      const { container } = render(<SteeringChip mode={mode} state={state} />);
      const badge = screen.getByRole(expectedRole);
      expect(badge).toHaveTextContent(expectedLabel);
      expect(badge).toHaveAttribute('data-mode', mode);
      expect(badge).toHaveAttribute('data-state', state);
      expect(badge).toHaveAttribute('data-tone', expectedTone);

      // Zero inline style attributes anywhere in the rendered tree.
      expect(container.querySelector('[style]')).toBeNull();
    },
  );

  it('surfaces truthful warning tooltip, SR description, and retry/move-to-next-turn actions on failed_retained', async () => {
    const user = userEvent.setup();
    const onRetry = vi.fn();
    const onMoveToNextTurn = vi.fn();
    const reason = '当前运行时未开放本轮实时写入，消息未丢弃';

    const { container } = render(
      <SteeringChip
        mode="steer_current_turn"
        state="failed_retained"
        reason={reason}
        onRetry={onRetry}
        onMoveToNextTurn={onMoveToNextTurn}
      />,
    );

    const alertChip = screen.getByRole('alert');
    expect(alertChip).toHaveTextContent('插话未生效 · 已保留队列');
    expect(alertChip).toHaveAttribute('title', `插话未生效 · 已保留队列：${reason}`);
    expect(alertChip).toHaveAccessibleDescription(reason);

    const retryBtn = screen.getByRole('button', { name: '重试插话' });
    const moveBtn = screen.getByRole('button', { name: '改送下轮' });
    expect(retryBtn).toBeVisible();
    expect(moveBtn).toBeVisible();

    await user.click(retryBtn);
    expect(onRetry).toHaveBeenCalledTimes(1);

    await user.click(moveBtn);
    expect(onMoveToNextTurn).toHaveBeenCalledTimes(1);

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('does not render recovery buttons when state is not failed_retained', () => {
    render(
      <SteeringChip
        mode="steer_current_turn"
        state="delivered"
        onRetry={vi.fn()}
        onMoveToNextTurn={vi.fn()}
      />,
    );

    expect(screen.queryByRole('button', { name: '重试插话' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '改送下轮' })).not.toBeInTheDocument();
  });
});

describe('SteeringTraceStrip', () => {
  it('returns null when items list is empty (zero idle layout bloat)', () => {
    const { container } = render(<SteeringTraceStrip items={[]} />);
    expect(container.firstChild).toBeNull();
  });

  it('renders a compact single-line bar for one failed steer item with honest reason, retry, move, and cancel', async () => {
    const user = userEvent.setup();
    const onCancelQueued = vi.fn();
    const onRetrySteer = vi.fn();
    const onMoveToNextTurn = vi.fn();

    const item: SteeringTraceItem = {
      id: 'steer-1',
      text: '先复核随机种子 42 的验证集结果，再跑消融',
      mode: 'steer_current_turn',
      state: 'failed_retained',
      reason: '原生通道拒绝当前轮插话（code 409），已保留在待发送队列',
      targetLabel: '@分析实例',
    };

    const { container } = render(
      <SteeringTraceStrip
        items={[item]}
        onCancelQueued={onCancelQueued}
        onRetrySteer={onRetrySteer}
        onMoveToNextTurn={onMoveToNextTurn}
      />,
    );

    expect(screen.getByRole('region', { name: '插话与排队投递追踪' })).toBeVisible();
    expect(screen.getByRole('alert')).toHaveTextContent('插话未生效 · 已保留队列');
    expect(screen.getByText('@分析实例')).toBeVisible();
    expect(screen.getByText(item.text)).toBeVisible();
    expect(screen.getByRole('note')).toHaveTextContent(item.reason!);

    await user.click(screen.getByRole('button', { name: '重试插话' }));
    expect(onRetrySteer).toHaveBeenCalledWith('steer-1');

    await user.click(screen.getByRole('button', { name: '改送下轮' }));
    expect(onMoveToNextTurn).toHaveBeenCalledWith('steer-1');

    await user.click(screen.getByRole('button', { name: /取消排队/ }));
    expect(onCancelQueued).toHaveBeenCalledWith('steer-1');

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('displays honest attachment/reference preview copy instead of （空消息） for blank-text queued messages', async () => {
    const user = userEvent.setup();
    const onCancelQueued = vi.fn();

    const { rerender } = render(
      <SteeringTraceStrip
        items={[{
          id: 'att-only-1',
          text: '   ',
          hasAttachments: true,
          mode: 'next_turn',
          state: 'queued',
        }]}
        onCancelQueued={onCancelQueued}
      />,
    );

    expect(screen.getByText('（仅附件/引用）')).toBeVisible();
    expect(screen.queryByText(/空消息/)).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '取消排队：（仅附件/引用）' }));
    expect(onCancelQueued).toHaveBeenCalledWith('att-only-1');

    rerender(
      <SteeringTraceStrip
        items={[
          { id: 'att-a', text: '', hasAttachments: true, mode: 'steer_current_turn', state: 'queued' },
          { id: 'att-b', text: '   ', hasAttachments: false, mode: 'next_turn', state: 'queued' },
        ]}
        onCancelQueued={onCancelQueued}
      />,
    );
    expect(screen.getByText('（仅附件/引用）')).toBeVisible();
    expect(screen.queryByText(/空消息/)).not.toBeInTheDocument();

    // Expanding shows both non-empty honest placeholders across rows
    await user.click(screen.getByRole('button', { name: /2 条追踪/ }));
    expect(screen.getAllByText('（仅附件/引用）').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByLabelText('取消排队：（无文本内容）')).toBeInTheDocument();

    rerender(
      <SteeringTraceStrip
        items={[{ id: 'att-b', text: '   ', hasAttachments: false, mode: 'steer_current_turn', state: 'queued' }]}
      />,
    );
    expect(screen.getByText('（无文本内容）')).toBeVisible();
    expect(screen.queryByText(/空消息/)).not.toBeInTheDocument();
  });

  it('supports keyboard expand/collapse (Enter, Space, Escape) and per-row actions across multiple items', async () => {
    const user = userEvent.setup();
    const onCancelQueued = vi.fn();
    const onRetrySteer = vi.fn();

    const items: SteeringTraceItem[] = [
      {
        id: 'q-1',
        text: '下轮补充基线对照表',
        mode: 'next_turn',
        state: 'queued',
      },
      {
        id: 's-1',
        text: '当前轮先停下下载大权重',
        mode: 'steer_current_turn',
        state: 'failed_retained',
        reason: '当前轮管道未就绪，已保留队列',
      },
      {
        id: 's-2',
        text: '只保留近三年文献',
        mode: 'steer_current_turn',
        state: 'delivered',
      },
    ];

    const { container } = render(
      <SteeringTraceStrip
        items={items}
        onCancelQueued={onCancelQueued}
        onRetrySteer={onRetrySteer}
      />,
    );

    // Collapsed by default, prioritizing the failed_retained warning in the single-line summary.
    const toggle = screen.getByRole('button', { name: /3 条追踪/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(toggle).toHaveTextContent('插话未生效 · 已保留队列');
    expect(toggle).toHaveTextContent('1 条未生效 · 1 条待送达 · 1 条已确认');
    expect(screen.queryByRole('list')).not.toBeInTheDocument();

    // Keyboard activation expands the tray.
    toggle.focus();
    await user.keyboard('{Enter}');
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('list')).toBeVisible();
    expect(screen.getAllByRole('listitem')).toHaveLength(3);

    // Delivered item does not expose cancel button; queued + failed_retained do.
    const cancelButtons = screen.getAllByRole('button', { name: /取消排队/ });
    expect(cancelButtons).toHaveLength(2);

    await user.click(screen.getByRole('button', { name: '取消排队：下轮补充基线对照表' }));
    expect(onCancelQueued).toHaveBeenCalledWith('q-1');

    await user.click(screen.getByRole('button', { name: '重试插话' }));
    expect(onRetrySteer).toHaveBeenCalledWith('s-1');

    // Pressing Escape inside the expanded tray collapses it cleanly.
    await user.keyboard('{Escape}');
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('list')).not.toBeInTheDocument();

    // Keyboard Space re-expands.
    toggle.focus();
    await user.keyboard(' ');
    expect(toggle).toHaveAttribute('aria-expanded', 'true');

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('enforces strict CSP, token-only CSS, font-weight <= 500, and hover/scrollbar guards', () => {
    const tsx = readFileSync(sourcePath('SteeringChip.tsx'), 'utf8');
    const css = readFileSync(sourcePath('steering-chip.css'), 'utf8');

    expect(tsx).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=/);
    expect(tsx).not.toMatch(/<style[\s>]/i);
    expect(tsx).not.toMatch(/\.css['"]/);
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(css).not.toMatch(/\brgba?\s*\(/i);
    expect(css).not.toMatch(/font-weight\s*:\s*(?:[6-9]00|bold|semibold)/i);
    expect(css).toContain('@media (hover: hover)');
    expect(css).toContain('@supports not selector(::-webkit-scrollbar)');
  });
});
