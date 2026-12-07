import { act, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import RuntimeActivityNotice from './RuntimeActivityNotice';
import { QUIET_AFTER_MS } from './runtimeActivity';

const start = 1_000_000;
const label = '暂未收到新的输出或工具进展';
afterEach(() => vi.useRealTimers());

describe('native activity notice', () => {
  it('appears as time passes, disappears on a real update, and never adds an action', () => {
    vi.useFakeTimers(); vi.setSystemTime(start + QUIET_AFTER_MS - 1000);
    const { rerender } = render(<RuntimeActivityNotice state="running" lastActivityAt={start}/>);
    expect(screen.queryByText(label)).not.toBeInTheDocument();
    act(() => { vi.advanceTimersByTime(1000); });
    expect(screen.getByRole('status')).toHaveTextContent(label);
    expect(screen.getByRole('status')).not.toHaveTextContent('已');
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    rerender(<RuntimeActivityNotice state="running" lastActivityAt={Date.now()}/>);
    expect(screen.queryByText(label)).not.toBeInTheDocument();
  });
  it('suppresses and stops the display timer during pause, a pending answer or lost connectivity', () => {
    vi.useFakeTimers(); vi.setSystemTime(start + QUIET_AFTER_MS);
    const { rerender } = render(<RuntimeActivityNotice state="running" lastActivityAt={start}/>);
    expect(screen.getByText(label)).toBeVisible();
    rerender(<RuntimeActivityNotice state="running" lastActivityAt={start} enabled={false}/>);
    expect(screen.queryByText(label)).not.toBeInTheDocument(); expect(vi.getTimerCount()).toBe(0);
  });
  it('keeps legacy timestamps unknown and removes the notice when the native turn ends', () => {
    vi.useFakeTimers(); vi.setSystemTime(start + QUIET_AFTER_MS);
    const { rerender } = render(<RuntimeActivityNotice state="running" lastActivityAt={undefined}/>);
    expect(screen.queryByText(label)).not.toBeInTheDocument(); expect(vi.getTimerCount()).toBe(0);
    rerender(<RuntimeActivityNotice state="running" lastActivityAt={start}/>);
    expect(screen.getByText(label)).toBeVisible();
    rerender(<RuntimeActivityNotice state="completed" lastActivityAt={start}/>);
    expect(screen.queryByText(label)).not.toBeInTheDocument(); expect(vi.getTimerCount()).toBe(0);
  });
});
