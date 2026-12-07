import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ToastHost, clearToastHistory } from '../ui';
import SessionActionsMenu from './SessionActionsMenu';

describe('SessionActionsMenu', () => {
  const writeText = vi.fn<(text: string) => Promise<void>>();

  beforeEach(() => {
    clearToastHistory();
    writeText.mockReset().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    clearToastHistory();
  });

  it('renders nothing when no session properties or callbacks are provided', () => {
    const { container } = render(<SessionActionsMenu />);
    expect(container.firstChild).toBeNull();
  });

  it('renders conditional actions with truncated previews, CSP-safe classes, and copy feedback', async () => {
    const onRegenerateTitle = vi.fn();
    const { container } = render(
      <>
        <ToastHost />
        <SessionActionsMenu
          conversationId="conv_a1b2c3d4e5f6"
          nativeSessionId="sess_998877665544"
          runtimeLabel="Claude Code"
          resumeCommand="claude --resume sess_998877665544"
          onRegenerateTitle={onRegenerateTitle}
          compact
        />
      </>,
    );

    const group = screen.getByRole('group', { name: '对话操作' });
    expect(group).toHaveAttribute('data-compact', 'true');
    expect(container.querySelector('[style]')).toBeNull();
    expect(container.querySelector('style')).toBeNull();

    const convBtn = screen.getByRole('button', { name: /复制对话 ID/ });
    expect(convBtn).toHaveTextContent('conv_a1b2c…');

    const nativeBtn = screen.getByRole('button', { name: /复制原生会话 ID/ });
    expect(nativeBtn).toHaveTextContent('Claude Code · sess_99887…');

    const resumeBtn = screen.getByRole('button', { name: /复制终端 Resume 命令/ });
    expect(resumeBtn).toHaveTextContent('claude --resume sess…');

    fireEvent.click(convBtn);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('conv_a1b2c3d4e5f6'));
    expect(convBtn).toHaveAttribute('data-copied', 'true');
    expect(await screen.findByText('已复制对话 ID')).toBeVisible();

    fireEvent.click(nativeBtn);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('sess_998877665544'));
    expect(nativeBtn).toHaveAttribute('data-copied', 'true');
    expect(await screen.findByText('已复制原生会话 ID')).toBeVisible();

    fireEvent.click(resumeBtn);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('claude --resume sess_998877665544'));
    expect(resumeBtn).toHaveAttribute('data-copied', 'true');
    expect(await screen.findByText('已复制终端 Resume 命令')).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '重新生成对话标题' }));
    expect(onRegenerateTitle).toHaveBeenCalledTimes(1);
  });

  it('omits optional actions when their values are null or blank', () => {
    render(<SessionActionsMenu conversationId="conv_only" nativeSessionId="   " resumeCommand={null} />);
    expect(screen.getByRole('button', { name: /复制对话 ID/ })).toBeVisible();
    expect(screen.queryByRole('button', { name: /复制原生会话 ID/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /复制终端 Resume 命令/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '重新生成对话标题' })).not.toBeInTheDocument();
  });

  it('resets copied Check state after timeout and reports clipboard errors cleanly', async () => {
    vi.useFakeTimers();
    render(
      <>
        <ToastHost />
        <SessionActionsMenu conversationId="conv_1234567890" />
      </>,
    );

    const convBtn = screen.getByRole('button', { name: /复制对话 ID/ });
    await act(async () => {
      fireEvent.click(convBtn);
      await Promise.resolve();
    });
    expect(convBtn).toHaveAttribute('data-copied', 'true');

    act(() => {
      vi.advanceTimersByTime(1900);
    });
    expect(convBtn).not.toHaveAttribute('data-copied');

    writeText.mockRejectedValueOnce(new Error('Permission denied'));
    await act(async () => {
      fireEvent.click(convBtn);
      await Promise.resolve();
    });
    expect(convBtn).not.toHaveAttribute('data-copied');
    expect(screen.getByText('复制失败，请检查剪贴板权限。')).toBeVisible();
  });
});
