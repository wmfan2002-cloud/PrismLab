import { StrictMode } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  DesktopCloseDialog,
  DesktopCloseDialogHost,
  type DesktopCloseRequestPayload,
} from './DesktopCloseDialog';

afterEach(() => {
  delete window.__PRISMLAB_DESKTOP_CLOSE__;
});

describe('DesktopCloseDialog (controlled)', () => {
  it('renders owned ownership copy, unchecked remember option, and autofocuses 最小化到托盘', () => {
    const onSelect = vi.fn();
    render(
      <DesktopCloseDialog
        open
        ownership="owned"
        onSelect={onSelect}
      />,
    );

    const dialog = screen.getByRole('dialog', { name: '关闭 PrismLab' });
    expect(dialog).toBeVisible();
    expect(
      screen.getByText(
        '最小化到系统托盘会保持本地服务、通知与后台 Agent 继续运行，随时可从托盘图标重新打开；直接退出会安全保存会话并停止本地协作服务（工作区修改与记录保留）。',
      ),
    ).toBeVisible();
    expect(screen.queryByText(/协作助手正在后台推进/)).not.toBeInTheDocument();

    const remember = screen.getByRole('checkbox', { name: '记住我的选择' });
    expect(remember).not.toBeChecked();

    const cancelButton = screen.getByRole('button', { name: '取消' });
    const quitButton = screen.getByRole('button', { name: '直接退出' });
    const trayButton = screen.getByRole('button', { name: '最小化到托盘' });

    expect(cancelButton).toHaveClass('secondary');
    expect(quitButton).toHaveClass('secondary');
    expect(quitButton).toBeEnabled();
    expect(trayButton).toHaveClass('primary');
    expect(trayButton).toHaveFocus();
  });

  it('renders attached ownership copy cleanly', () => {
    const onSelect = vi.fn();
    render(
      <DesktopCloseDialog
        open
        ownership="attached"
        onSelect={onSelect}
      />,
    );

    expect(
      screen.getByText(
        '最小化到系统托盘会保持通知与快捷入口，随时可从托盘图标重新打开；直接退出仅关闭桌面窗口，后台运行中的 Agent 不受影响。',
      ),
    ).toBeVisible();
    expect(screen.getByRole('button', { name: '直接退出' })).toBeEnabled();
  });

  it('shows a quiet activeAgents note without ever disabling 直接退出 or requiring extra checkboxes', () => {
    const onSelect = vi.fn();
    render(
      <DesktopCloseDialog
        open
        ownership="owned"
        activeAgents={3}
        onSelect={onSelect}
      />,
    );

    expect(
      screen.getByText('当前有 3 个协作助手正在后台推进，最小化到托盘可继续运行。'),
    ).toBeVisible();
    expect(screen.getAllByRole('checkbox')).toHaveLength(1);

    const quitButton = screen.getByRole('button', { name: '直接退出' });
    expect(quitButton).toBeEnabled();
    fireEvent.click(quitButton);
    expect(onSelect).toHaveBeenCalledExactlyOnceWith('quit', false);
  });

  it('passes remember=true for tray and quit when checked, but always remember=false for cancel and Escape', () => {
    const onSelect = vi.fn();
    render(
      <DesktopCloseDialog
        open
        ownership="owned"
        onSelect={onSelect}
      />,
    );

    const remember = screen.getByRole('checkbox', { name: '记住我的选择' });
    fireEvent.click(remember);
    expect(remember).toBeChecked();

    fireEvent.click(screen.getByRole('button', { name: '最小化到托盘' }));
    expect(onSelect).toHaveBeenNthCalledWith(1, 'tray', true);

    fireEvent.click(screen.getByRole('button', { name: '直接退出' }));
    expect(onSelect).toHaveBeenNthCalledWith(2, 'quit', true);

    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(onSelect).toHaveBeenNthCalledWith(3, 'cancel', false);

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(onSelect).toHaveBeenNthCalledWith(4, 'cancel', false);
  });

  it('omits 最小化到托盘 when trayAvailable is false while keeping 直接退出 enabled', () => {
    const onSelect = vi.fn();
    render(
      <DesktopCloseDialog
        open
        ownership="owned"
        trayAvailable={false}
        onSelect={onSelect}
      />,
    );

    expect(screen.queryByRole('button', { name: '最小化到托盘' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '取消' })).toHaveFocus();
    const quitButton = screen.getByRole('button', { name: '直接退出' });
    expect(quitButton).toBeEnabled();
    fireEvent.click(quitButton);
    expect(onSelect).toHaveBeenCalledExactlyOnceWith('quit', false);
  });

  it('renders nothing when closed', () => {
    render(
      <DesktopCloseDialog
        open={false}
        ownership="owned"
        onSelect={vi.fn()}
      />,
    );

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
});

describe('DesktopCloseDialogHost (__PRISMLAB_DESKTOP_CLOSE__ bridge)', () => {
  it('supports request -> pending status -> decided tray/quit/cancel lifecycle and resets remember across requests', () => {
    const onDecision = vi.fn();
    render(<DesktopCloseDialogHost onDecision={onDecision} />);

    const bridge = window.__PRISMLAB_DESKTOP_CLOSE__;
    expect(bridge).toBeDefined();
    expect(bridge!.status('req-1')).toEqual({ state: 'idle' });

    act(() => {
      expect(
        bridge!.request({
          requestId: 'req-1',
          ownership: 'owned',
          activeAgents: 2,
          trayAvailable: true,
        }),
      ).toEqual({ accepted: true });
    });

    expect(bridge!.status('req-1')).toEqual({ state: 'pending' });
    expect(screen.getByRole('dialog', { name: '关闭 PrismLab' })).toBeVisible();
    expect(screen.getByText('当前有 2 个协作助手正在后台推进，最小化到托盘可继续运行。')).toBeVisible();

    fireEvent.click(screen.getByRole('checkbox', { name: '记住我的选择' }));
    fireEvent.click(screen.getByRole('button', { name: '最小化到托盘' }));

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(bridge!.status('req-1')).toEqual({
      state: 'decided',
      action: 'tray',
      remember: true,
    });
    expect(onDecision).toHaveBeenCalledWith({
      requestId: 'req-1',
      action: 'tray',
      remember: true,
    });

    // Duplicate request with an already-decided ID is ignored without reopening.
    act(() => {
      expect(bridge!.request({ requestId: 'req-1', ownership: 'owned' })).toEqual({
        accepted: false,
      });
    });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    // New request opens with fresh unchecked remember checkbox.
    act(() => {
      expect(
        bridge!.request({
          requestId: 'req-2',
          ownership: 'attached',
          activeAgents: 0,
        }),
      ).toEqual({ accepted: true });
    });

    expect(bridge!.status('req-2')).toEqual({ state: 'pending' });
    expect(screen.getByRole('checkbox', { name: '记住我的选择' })).not.toBeChecked();

    fireEvent.click(screen.getByRole('button', { name: '直接退出' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(bridge!.status('req-2')).toEqual({
      state: 'decided',
      action: 'quit',
      remember: false,
    });

    // Escape records cancel with remember=false even if checkbox was ticked.
    act(() => {
      expect(bridge!.request({ requestId: 'req-3', ownership: 'owned' })).toEqual({
        accepted: true,
      });
    });
    fireEvent.click(screen.getByRole('checkbox', { name: '记住我的选择' }));
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(bridge!.status('req-3')).toEqual({
      state: 'decided',
      action: 'cancel',
      remember: false,
    });
  });

  it('clears the active dialog cleanly via cancel(requestId) and cancel(), ignoring mismatched IDs', () => {
    render(<DesktopCloseDialogHost />);
    const bridge = window.__PRISMLAB_DESKTOP_CLOSE__!;

    act(() => {
      bridge.request({ requestId: 'req-active', ownership: 'owned' });
    });
    expect(screen.getByRole('dialog', { name: '关闭 PrismLab' })).toBeVisible();

    act(() => {
      bridge.cancel('req-other');
    });
    expect(screen.getByRole('dialog', { name: '关闭 PrismLab' })).toBeVisible();
    expect(bridge.status('req-active')).toEqual({ state: 'pending' });

    act(() => {
      bridge.cancel('req-active');
    });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(bridge.status('req-active')).toEqual({ state: 'idle' });

    // Re-open and dismiss with parameterless cancel().
    act(() => {
      expect(bridge.request({ requestId: 'req-second', ownership: 'attached' })).toEqual({
        accepted: true,
      });
    });
    expect(screen.getByRole('dialog', { name: '关闭 PrismLab' })).toBeVisible();

    act(() => {
      bridge.cancel();
    });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(bridge.status('req-second')).toEqual({ state: 'idle' });
  });

  it('rejects malformed or hostile payloads safely and cleans up under StrictMode', () => {
    const view = render(
      <StrictMode>
        <DesktopCloseDialogHost />
      </StrictMode>,
    );

    const bridge = window.__PRISMLAB_DESKTOP_CLOSE__!;
    expect(bridge).toBeDefined();

    const hostile = {
      get requestId() {
        throw new Error('untrusted');
      },
      ownership: 'owned',
    } as unknown as DesktopCloseRequestPayload;

    for (const bad of [
      null,
      {},
      { requestId: '', ownership: 'owned' },
      { requestId: 'req-bad', ownership: 'external' },
      hostile,
    ]) {
      expect(bridge.request(bad as DesktopCloseRequestPayload)).toEqual({ accepted: false });
    }
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    view.unmount();
    expect(window.__PRISMLAB_DESKTOP_CLOSE__).toBeUndefined();
    expect(bridge.request({ requestId: 'after-unmount', ownership: 'owned' })).toEqual({
      accepted: false,
    });
    expect(bridge.status('after-unmount')).toEqual({ state: 'idle' });
  });
});
