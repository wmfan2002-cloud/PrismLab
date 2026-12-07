import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { DesktopBootGate } from './DesktopBootGate';
import {
  applyDesktopConnectionState,
  setRuntimeConnection,
} from '../runtimeConnection';
import {
  bootstrapDesktop,
  resetDesktopBridgeForTests,
} from './desktopBridge';

afterEach(() => {
  resetDesktopBridgeForTests();
  delete window.__TAURI_INTERNALS__;
  delete window.__TAURI_EVENT_PLUGIN_INTERNALS__;
  setRuntimeConnection({
    mode: 'browser',
    apiOrigin: '',
    token: '',
    serviceId: null,
    desktopState: null,
  });
  vi.restoreAllMocks();
});

describe('DesktopBootGate', () => {
  it('renders children untouched in browser mode with no boot overlay', () => {
    const { container } = render(
      <DesktopBootGate>
        <h1>主工作台</h1>
      </DesktopBootGate>,
    );
    expect(screen.getByRole('heading', { name: '主工作台' })).toBeVisible();
    expect(screen.queryByText('连接中')).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders connecting overlay in desktop mode before connection is established', () => {
    applyDesktopConnectionState({
      state: 'connecting',
      title: '正在打开工作台',
      message: '正在启动本地服务。',
    });

    const { container } = render(
      <DesktopBootGate version="0.2.9">
        <h1>主工作台</h1>
      </DesktopBootGate>,
    );
    expect(screen.getByText('连接中')).toBeVisible();
    expect(screen.getByRole('heading', { name: '正在打开工作台' })).toBeVisible();
    expect(screen.getByText('正在启动本地服务。')).toBeVisible();
    expect(screen.getByText('Desktop 0.2.9')).toBeVisible();
    expect(screen.queryByRole('heading', { name: '主工作台' })).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders installation_check with 重新检查 default focus and invokes chooseExistingService', async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    window.__TAURI_INTERNALS__ = { invoke };

    const promptId = 'a'.repeat(32);
    applyDesktopConnectionState({
      state: 'installation_check',
      promptId,
      title: '后台版本需要核对',
      message: '现有后台的程序版本与此安装包不同。',
      matched: 'different',
      version: '0.2.9',
    });

    const { container } = render(<DesktopBootGate />);
    const recheck = screen.getByRole('button', { name: '重新检查' });
    const openExisting = screen.getByRole('button', { name: '打开现有工作台处理退出' });
    expect(recheck).toHaveFocus();
    expect(screen.getByText('需要核对')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();

    fireEvent.click(openExisting);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('desktop_choose_existing_service', {
        promptId,
        useExisting: true,
      }),
    );
    expect(recheck).toBeDisabled();
    expect(openExisting).toBeDisabled();
  });

  it('shows an error alert and re-enables buttons when chooseExistingService fails', async () => {
    const invoke = vi.fn().mockRejectedValue(new Error('expired'));
    window.__TAURI_INTERNALS__ = { invoke };

    const promptId = 'b'.repeat(32);
    applyDesktopConnectionState({
      state: 'installation_check',
      promptId,
      title: '后台版本需要核对',
      message: '无法核对现有后台的版本。',
      matched: 'unverified',
    });

    render(<DesktopBootGate />);
    const recheck = screen.getByRole('button', { name: '重新检查' });
    fireEvent.click(recheck);

    expect(
      await screen.findByText('无法提交当前选择；此提示可能已失效。可重新检查，或关闭窗口后重新打开。'),
    ).toBeVisible();
    expect(recheck).toBeEnabled();
    expect(screen.getByRole('button', { name: '打开现有工作台处理退出' })).toBeEnabled();
  });

  it('renders error state with guidance unless the message already instructs reopening', () => {
    const { rerender, container } = render(
      <DesktopBootGate
        state={{
          state: 'error',
          title: '暂时无法打开工作台',
          message: '本地端口绑定失败。',
        }}
      />,
    );
    expect(screen.getByText('无法打开')).toBeVisible();
    expect(screen.getByRole('alert')).toHaveTextContent('本地端口绑定失败。');
    expect(screen.getByText('关闭此窗口后重新打开即可重试；已有项目与任务会保留。')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();

    rerender(
      <DesktopBootGate
        state={{
          state: 'error',
          title: '暂时无法打开工作台',
          message: '请关闭窗口后重新打开。',
        }}
      />,
    );
    expect(screen.queryByText('关闭此窗口后重新打开即可重试；已有项目与任务会保留。')).not.toBeInTheDocument();
  });

  it('shows a non-blocking top banner during recovering without unmounting workbench drafts', () => {
    applyDesktopConnectionState({
      state: 'connected',
      apiOrigin: 'http://127.0.0.1:43210',
      token: 'tok-1',
      serviceId: 'svc-1',
      mode: 'owned',
    });

    const { container } = render(
      <DesktopBootGate>
        <input aria-label="草稿输入" defaultValue="" />
      </DesktopBootGate>,
    );

    const input = screen.getByLabelText('草稿输入') as HTMLInputElement;
    fireEvent.change(input, { target: { value: '保留未发送的研究计划' } });
    expect(input.value).toBe('保留未发送的研究计划');

    act(() => {
      applyDesktopConnectionState({
        state: 'recovering',
        previousServiceId: 'svc-1',
        title: '正在恢复本地服务',
        message: '',
      });
    });

    expect(screen.getByRole('status')).toHaveTextContent('正在恢复本地服务，当前草稿与标签已保留…');
    // Same DOM node & draft value preserved without unmounting
    expect(screen.getByLabelText('草稿输入')).toBe(input);
    expect(input.value).toBe('保留未发送的研究计划');
    expect(container.querySelector('[style]')).toBeNull();

    // Recovering -> connected also preserves exact DOM node and draft
    act(() => {
      applyDesktopConnectionState({
        state: 'connected',
        apiOrigin: 'http://127.0.0.1:43211',
        token: 'tok-2',
        serviceId: 'svc-2',
        mode: 'owned',
      });
    });
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    expect(screen.getByLabelText('草稿输入')).toBe(input);
    expect(input.value).toBe('保留未发送的研究计划');
  });

  it('renders frameless window controls on the boot overlay when titlebar capability is enabled', async () => {
    const invoke = vi.fn(async (cmd: string) => {
      if (cmd === 'desktop_bootstrap_state') {
        return {
          capabilities: {
            titlebar: true,
            tray: true,
            pin: true,
            keepAwake: true,
            zoom: true,
            drop: true,
            notices: true,
            close: true,
            snapLayouts: true,
            pickers: true,
          },
          platform: 'windows',
          version: '0.2.9',
          smoke: false,
          connection: { state: 'connecting', title: '正在打开工作台', message: '请稍候' },
          closeBehavior: { behavior: 'ask', revision: 0 },
          appearance: { preference: 'system', resolved: 'light', zoom: 1 },
          maximized: false,
          alwaysOnTop: false,
          keepAwake: 'off',
        };
      }
      if (cmd === 'plugin:event|listen') return 1;
      return undefined;
    });
    window.__TAURI_INTERNALS__ = {
      invoke: invoke as NonNullable<Window['__TAURI_INTERNALS__']>['invoke'],
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
    };
    await bootstrapDesktop();

    render(<DesktopBootGate />);
    fireEvent.click(screen.getByRole('button', { name: '关闭窗口' }));
    expect(invoke).toHaveBeenCalledWith('plugin:window|close', { label: 'main' });
  });
});
