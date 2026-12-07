import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import FieldIdPopover, { compactFieldId } from './activity/FieldIdPopover';

const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');

afterEach(() => {
  cleanup();
  if (originalClipboard) {
    Object.defineProperty(navigator, 'clipboard', originalClipboard);
  } else {
    Reflect.deleteProperty(navigator, 'clipboard');
  }
  vi.useRealTimers();
});

function mockClipboard(writeText = vi.fn<(_text: string) => Promise<void>>().mockResolvedValue(undefined)) {
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: { writeText },
  });
  return writeText;
}

describe('FieldIdPopover', () => {
  it('keeps short IDs intact and compacts long opaque IDs', () => {
    expect(compactFieldId('task-1234567890')).toBe('task-1234567890');
    expect(compactFieldId('task-1234567890-abcdef1234567890')).toBe('task-…4567890');
    expect(compactFieldId('opaqueidentifierwithoutdash9876543')).toBe('opaqueiden…9876543');
  });

  it('renders trigger with accessible label and stays closed initially', () => {
    render(<FieldIdPopover label="任务" value="task-1234567890" />);

    const trigger = screen.getByRole('button', { name: '查看并复制任务 ID' });
    expect(trigger).toBeVisible();
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(trigger).toHaveAttribute('title', '任务 ID：task-1234567890');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('opens a dialog with full ID on click and toggles closed on second click', () => {
    render(<FieldIdPopover label="任务" value="task-1234567890" />);

    const trigger = screen.getByRole('button', { name: '查看并复制任务 ID' });
    fireEvent.click(trigger);

    const dialog = screen.getByRole('dialog', { name: '任务 ID' });
    expect(dialog).toBeVisible();
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    expect(dialog).toHaveTextContent('任务 ID');
    expect(dialog.querySelector('code.field-id-card-code')).toHaveTextContent('task-1234567890');

    fireEvent.click(trigger);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
  });

  it('copies the full ID to clipboard and resets copied indicator after timeout', async () => {
    vi.useFakeTimers();
    const writeText = mockClipboard();
    render(<FieldIdPopover label="任务" value="task-1234567890" />);

    fireEvent.click(screen.getByRole('button', { name: '查看并复制任务 ID' }));
    const copyButton = screen.getByRole('button', { name: '复制任务 ID' });
    expect(copyButton).toHaveTextContent('复制');

    await act(async () => {
      fireEvent.click(copyButton);
      await Promise.resolve();
    });

    expect(writeText).toHaveBeenCalledOnce();
    expect(writeText).toHaveBeenCalledWith('task-1234567890');
    expect(copyButton).toHaveTextContent('已复制');

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1600);
    });
    expect(copyButton).toHaveTextContent('复制');
  });

  it('handles clipboard rejection gracefully without false copied feedback', async () => {
    const writeText = mockClipboard(vi.fn<(_text: string) => Promise<void>>().mockRejectedValue(new Error('denied')));
    render(<FieldIdPopover label="任务" value="task-1234567890" />);

    fireEvent.click(screen.getByRole('button', { name: '查看并复制任务 ID' }));
    const copyButton = screen.getByRole('button', { name: '复制任务 ID' });

    await act(async () => {
      fireEvent.click(copyButton);
      await Promise.resolve();
    });

    expect(writeText).toHaveBeenCalledWith('task-1234567890');
    expect(copyButton).toHaveTextContent('复制');
  });

  it('closes on Escape key and outside pointerdown, while staying open on inside pointerdown', () => {
    render(
      <div>
        <FieldIdPopover label="任务" value="task-1234567890" />
        <button type="button">外部区域</button>
      </div>,
    );

    const trigger = screen.getByRole('button', { name: '查看并复制任务 ID' });
    fireEvent.click(trigger);
    expect(screen.getByRole('dialog', { name: '任务 ID' })).toBeVisible();

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(trigger).toHaveAttribute('aria-expanded', 'false');

    fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: '任务 ID' });
    fireEvent.pointerDown(dialog);
    expect(screen.getByRole('dialog', { name: '任务 ID' })).toBeVisible();

    fireEvent.pointerDown(screen.getByRole('button', { name: '外部区域' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
  });

  it('opens on mouse enter and closes after mouse leave delay', async () => {
    vi.useFakeTimers();
    const { container } = render(<FieldIdPopover label="运行" value="run-1234567890" />);

    const root = container.querySelector('.field-id-popover')!;
    fireEvent.mouseEnter(root);
    expect(screen.getByRole('dialog', { name: '运行 ID' })).toBeVisible();

    fireEvent.mouseLeave(root);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
});
