import { createElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import {
  ackDesktopClose,
  bootstrapDesktop,
  chooseExistingService,
  getDesktopCapabilities,
  invokeWindowControl,
  isTauriDesktop,
  listenDesktopEvent,
  notifyDesktopAppReady,
  pickDesktopDirectory,
  pickDesktopExecutable,
  resetDesktopBridgeForTests,
  respondDesktopClose,
  sendDesktopNotification,
  setDesktopDropContext,
  setDesktopSnapMaximizeRect,
  subscribeDesktopCapabilities,
  syncDesktopAppearance,
  syncDesktopShellMetrics,
  syncDesktopWindowPrefs,
  type DesktopBootstrapState,
} from './desktopBridge';
import {
  applyDesktopConnectionState,
  getRuntimeConnection,
  setRuntimeConnection,
} from '../runtimeConnection';
import {
  bindDesktopNotificationActivation,
  desktopNotificationsAvailable,
  publishAttentionNotice,
} from '../conversations/desktopNotices';
import {
  DESKTOP_DROP_FILES,
  DESKTOP_DROP_FOLDER,
  DESKTOP_DROP_HOVER,
  rebindDesktopDropEvents,
  registerDesktopDropContext,
} from './desktopDrop';
import { DesktopCloseDialogHost } from './DesktopCloseDialog';
import IntegratedTitlebar, { isDesktopTitlebarAvailable } from './IntegratedTitlebar';
import { useDirectoryPicker } from '../chat/useDirectoryPicker';
import {
  DEFAULT_PREFERENCES,
  getAppPreferences,
  isDesktopShell,
  updateAppPreferences,
} from '../settings/preferences';
import { installDesktopExit } from '../desktopExit';

function installMockTauri(
  customInvoke?: (cmd: string, args?: Record<string, unknown>) => unknown | Promise<unknown>,
) {
  let nextCallbackId = 1;
  let nextEventId = 100;
  const callbacks = new Map<number, (data: unknown) => void>();
  const eventRegistry = new Map<string, Map<number, number>>(); // event -> (eventId -> handlerId)

  const invoke = vi.fn(async (cmd: string, args: Record<string, unknown> = {}) => {
    if (cmd === 'plugin:event|listen') {
      const event = String(args.event);
      const handler = Number(args.handler);
      const eventId = nextEventId++;
      let byId = eventRegistry.get(event);
      if (!byId) {
        byId = new Map();
        eventRegistry.set(event, byId);
      }
      byId.set(eventId, handler);
      return eventId;
    }
    if (cmd === 'plugin:event|unlisten') {
      const event = String(args.event);
      const eventId = Number(args.eventId);
      eventRegistry.get(event)?.delete(eventId);
      return undefined;
    }
    if (customInvoke) {
      return await customInvoke(cmd, args);
    }
    return undefined;
  });

  const transformCallback = vi.fn((cb: (data: unknown) => void) => {
    const id = nextCallbackId++;
    callbacks.set(id, cb);
    return id;
  });

  const unregisterCallback = vi.fn((id: number) => {
    callbacks.delete(id);
  });

  const unregisterListener = vi.fn((event: string, eventId: number) => {
    const handlerId = eventRegistry.get(event)?.get(eventId);
    if (handlerId !== undefined) {
      callbacks.delete(handlerId);
    }
  });

  window.__TAURI_INTERNALS__ = {
    invoke: invoke as NonNullable<Window['__TAURI_INTERNALS__']>['invoke'],
    transformCallback,
    unregisterCallback,
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener,
  };

  function emit(event: string, payload: unknown) {
    const byId = eventRegistry.get(event);
    if (!byId) return;
    for (const [id, handlerId] of [...byId.entries()]) {
      const cb = callbacks.get(handlerId);
      cb?.({ event, id, payload });
    }
  }

  return { invoke, transformCallback, unregisterCallback, unregisterListener, emit, callbacks, eventRegistry };
}

function sampleBootstrap(overrides: Partial<DesktopBootstrapState> = {}): DesktopBootstrapState {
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
    connection: {
      state: 'connected',
      apiOrigin: 'http://127.0.0.1:43210',
      token: 'boot-token',
      serviceId: 'svc-boot',
      mode: 'owned',
    },
    closeBehavior: {
      behavior: 'tray',
      revision: 3,
    },
    appearance: {
      preference: 'dark',
      resolved: 'dark',
      zoom: 1.1,
    },
    maximized: true,
    alwaysOnTop: false,
    keepAwake: 'off',
    ...overrides,
  };
}

afterEach(() => {
  cleanup();
  resetDesktopBridgeForTests();
  delete window.__TAURI_INTERNALS__;
  delete window.__TAURI_EVENT_PLUGIN_INTERNALS__;
  delete window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__;
  delete window.__PRISMLAB_DESKTOP_TRAY_AVAILABLE__;
  delete window.__PRISMLAB_DESKTOP_NOTICES_AVAILABLE__;
  delete window.__PRISMLAB_WINDOW_CONTROLS__;
  delete window.__PRISMLAB_WINDOW_MAXIMIZED__;
  delete window.__PRISMLAB_SNAP_MAXIMIZE_STATE__;
  delete window.__PRISMLAB_DESKTOP_CLOSE__;
  delete window.__PRISMLAB_DESKTOP_EXIT__;
  window.localStorage.clear();
  updateAppPreferences({ ...DEFAULT_PREFERENCES, notifications: { ...DEFAULT_PREFERENCES.notifications } });
  setRuntimeConnection({
    mode: 'browser',
    apiOrigin: '',
    token: '',
    serviceId: null,
    desktopState: null,
  });
  vi.restoreAllMocks();
});

describe('desktopBridge in browser mode (no __TAURI_INTERNALS__)', () => {
  it('degrades cleanly without errors or IPC calls', async () => {
    expect(isTauriDesktop()).toBe(false);
    expect(isDesktopShell()).toBe(false);
    expect(await bootstrapDesktop()).toBeNull();
    expect(await pickDesktopDirectory('选择目录')).toBeUndefined();
    expect(await pickDesktopExecutable('选择程序')).toBeUndefined();
    expect(await syncDesktopWindowPrefs({ alwaysOnTop: true })).toBeNull();
    expect(
      await sendDesktopNotification({
        id: 'n1',
        body: 'hi',
        projectId: 'p1',
        conversationId: 'c1',
        category: 'attention',
      }),
    ).toBe(false);
    await expect(chooseExistingService('a'.repeat(32), false)).rejects.toThrow('desktop_only');

    // Fire-and-forget helpers remain safe no-ops
    syncDesktopAppearance({ preference: 'system', resolved: 'light', uiZoom: 1 });
    syncDesktopShellMetrics({ activeAgents: 1, attentionCount: 0, attentionUrgent: false, attentionFailures: 0 });
    setDesktopDropContext(null);
    setDesktopSnapMaximizeRect({ enabled: false, rect: null, viewportWidth: 1000, viewportHeight: 800, scale: 1 });
    expect(await invokeWindowControl('isMaximized')).toBeUndefined();
  });
});

describe('desktopBridge Tauri v2 IPC and event layer', () => {
  it('bootstraps desktop state, populates capabilities & runtimeConnection, and deduplicates commands', async () => {
    const boot = sampleBootstrap();
    const mock = installMockTauri((cmd, args) => {
      switch (cmd) {
        case 'desktop_bootstrap_state':
          return boot;
        case 'desktop_set_window_prefs':
          return {
            alwaysOnTop: args?.alwaysOnTop ?? false,
            keepAwake: args?.keepAwake ?? 'off',
            closeBehavior: args?.closeBehavior ?? 'ask',
            revision: 4,
          };
        case 'desktop_send_notification':
          return { accepted: true };
        case 'desktop_pick_directory':
          return { path: 'D:\\picked\\dir' };
        case 'desktop_pick_executable':
          return { path: null };
        case 'plugin:window|is_maximized':
          return true;
        default:
          return undefined;
      }
    });

    const capListener = vi.fn();
    const unsubCap = subscribeDesktopCapabilities(capListener);

    expect(isTauriDesktop()).toBe(true);
    expect(isDesktopShell()).toBe(true);

    const [first, second] = await Promise.all([bootstrapDesktop(), bootstrapDesktop()]);
    expect(first?.version).toBe('0.2.9');
    expect(second?.version).toBe('0.2.9');
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === 'desktop_bootstrap_state')).toHaveLength(1);
    expect(capListener).toHaveBeenCalledTimes(1);
    expect(getDesktopCapabilities().pickers).toBe(true);
    expect(getRuntimeConnection()).toMatchObject({
      mode: 'desktop',
      apiOrigin: 'http://127.0.0.1:43210',
      token: 'boot-token',
      serviceId: 'svc-boot',
    });

    await notifyDesktopAppReady({ theme: 'dark', themePreference: 'system', uiZoom: 1.1, smokeDomReady: true });
    expect(mock.invoke).toHaveBeenCalledWith('desktop_app_ready', {
      theme: 'dark',
      themePreference: 'system',
      uiZoom: 1.1,
      smokeDomReady: true,
    });

    await chooseExistingService('a'.repeat(32), true);
    expect(mock.invoke).toHaveBeenCalledWith('desktop_choose_existing_service', {
      promptId: 'a'.repeat(32),
      useExisting: true,
    });

    // Deduplication for appearance, shell metrics, drop context, snap rect
    syncDesktopAppearance({ preference: 'dark', resolved: 'dark', uiZoom: 1.1 });
    syncDesktopAppearance({ preference: 'dark', resolved: 'dark', uiZoom: 1.1 });
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === 'desktop_set_appearance')).toHaveLength(1);

    syncDesktopShellMetrics({ activeAgents: 2, attentionCount: 1, attentionUrgent: true, attentionFailures: 0 });
    syncDesktopShellMetrics({ activeAgents: 2, attentionCount: 1, attentionUrgent: true, attentionFailures: 0 });
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === 'desktop_set_shell_metrics')).toHaveLength(1);

    setDesktopDropContext({ projectId: 'p1', workspace: 'D:\\ws', canAttachFiles: true });
    setDesktopDropContext({ projectId: 'p1', workspace: 'D:\\ws', canAttachFiles: true });
    setDesktopDropContext(null);
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === 'desktop_set_drop_context')).toEqual([
      ['desktop_set_drop_context', { context: { projectId: 'p1', workspace: 'D:\\ws', canAttachFiles: true } }],
      ['desktop_set_drop_context', { context: null }],
    ]);

    setDesktopSnapMaximizeRect({
      enabled: true,
      rect: { x: 1000, y: 0, width: 46, height: 44 },
      viewportWidth: 1280,
      viewportHeight: 800,
      scale: 1,
    });
    setDesktopSnapMaximizeRect({
      enabled: true,
      rect: { x: 1000, y: 0, width: 46, height: 44 },
      viewportWidth: 1280,
      viewportHeight: 800,
      scale: 1,
    });
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === 'desktop_set_snap_maximize_rect')).toHaveLength(1);

    const prefs = await syncDesktopWindowPrefs({ alwaysOnTop: true, keepAwake: 'auto' });
    expect(prefs).toEqual({ alwaysOnTop: true, keepAwake: 'auto', closeBehavior: 'ask', revision: 4 });

    expect(
      await sendDesktopNotification({
        id: 'n-1',
        body: 'Task done',
        projectId: 'p1',
        conversationId: 'c1',
        category: 'completion',
        taskId: 't1',
      }),
    ).toBe(true);

    await ackDesktopClose('req-1');
    expect(mock.invoke).toHaveBeenCalledWith('desktop_ack_close', { requestId: 'req-1' });
    await respondDesktopClose({ requestId: 'req-1', action: 'tray', remember: true });
    expect(mock.invoke).toHaveBeenCalledWith('desktop_respond_close', {
      requestId: 'req-1',
      action: 'tray',
      remember: true,
    });

    expect(await pickDesktopDirectory('选择目录')).toBe('D:\\picked\\dir');
    expect(await pickDesktopExecutable('选择程序')).toBeNull();

    // Window controls
    await invokeWindowControl('minimize');
    expect(await invokeWindowControl('toggleMaximize')).toBe(true);
    await invokeWindowControl('close');
    await invokeWindowControl('startDragging');
    await invokeWindowControl('startResizeDragging', 'East');
    expect(mock.invoke).toHaveBeenCalledWith('plugin:window|minimize', { label: 'main' });
    expect(mock.invoke).toHaveBeenCalledWith('plugin:window|toggle_maximize', { label: 'main' });
    expect(mock.invoke).toHaveBeenCalledWith('plugin:window|is_maximized', { label: 'main' });
    expect(mock.invoke).toHaveBeenCalledWith('plugin:window|close', { label: 'main' });
    expect(mock.invoke).toHaveBeenCalledWith('plugin:window|start_dragging', { label: 'main' });
    expect(mock.invoke).toHaveBeenCalledWith('plugin:window|start_resize_dragging', { label: 'main', value: 'East' });

    // Live desktop:connection event updates runtimeConnection
    mock.emit('desktop:connection', {
      state: 'recovering',
      previousServiceId: 'svc-boot',
      title: '正在恢复本地服务',
      message: '请稍候',
    });
    expect(getRuntimeConnection().desktopState?.state).toBe('recovering');

    unsubCap();
  });

  it('does not overwrite a live desktop:connection event with an older bootstrap snapshot', async () => {
    let resolveBootstrap!: (value: DesktopBootstrapState) => void;
    const mock = installMockTauri((cmd) => {
      if (cmd === 'desktop_bootstrap_state') {
        return new Promise<DesktopBootstrapState>(resolve => {
          resolveBootstrap = resolve;
        });
      }
      return undefined;
    });

    const pending = bootstrapDesktop();
    await Promise.resolve();
    mock.emit('desktop:connection', {
      state: 'connected',
      apiOrigin: 'http://127.0.0.1:48888',
      token: 'newer-token',
      serviceId: 'svc-newer',
      mode: 'owned',
    });

    resolveBootstrap(
      sampleBootstrap({
        connection: { state: 'connecting', title: '正在启动', message: '旧快照' },
      }),
    );
    await pending;

    expect(getRuntimeConnection()).toMatchObject({
      apiOrigin: 'http://127.0.0.1:48888',
      token: 'newer-token',
      serviceId: 'svc-newer',
    });
  });

  it('cleans up native listeners cleanly even when unsubscribed before listen resolves', async () => {
    let resolveListen!: (id: number) => void;
    const mock = installMockTauri();
    mock.invoke.mockImplementation((cmd: string) => {
      if (cmd === 'plugin:event|listen') {
        return new Promise<number>(resolve => {
          resolveListen = resolve;
        });
      }
      return Promise.resolve(undefined);
    });

    const unsub = listenDesktopEvent('desktop:window-state', vi.fn());
    unsub();
    resolveListen(777);
    await Promise.resolve();
    await Promise.resolve();

    expect(mock.unregisterCallback).toHaveBeenCalled();
    expect(mock.invoke).toHaveBeenCalledWith('plugin:event|unlisten', {
      event: 'desktop:window-state',
      eventId: 777,
    });
  });
});

describe('Desktop bridge consumers (notices, drop, close dialog, titlebar, directory picker, exit)', () => {
  it('routes desktopNotices directly through IPC and dispatches activation events', async () => {
    const mock = installMockTauri((cmd) => {
      if (cmd === 'desktop_bootstrap_state') return sampleBootstrap();
      if (cmd === 'desktop_send_notification') return { accepted: true };
      return undefined;
    });
    await bootstrapDesktop();
    bindDesktopNotificationActivation();

    expect(desktopNotificationsAvailable()).toBe(true);
    const accepted = await publishAttentionNotice({
      body: '实验已完成',
      projectId: 'proj-1',
      conversationId: 'conv-1',
      category: 'completion',
      taskId: 'task-9',
    });
    expect(accepted).toBe(true);
    expect(mock.invoke).toHaveBeenCalledWith(
      'desktop_send_notification',
      expect.objectContaining({
        body: '实验已完成',
        projectId: 'proj-1',
        conversationId: 'conv-1',
        category: 'completion',
        taskId: 'task-9',
      }),
    );

    const opened: unknown[] = [];
    const onOpen = (event: Event) => opened.push((event as CustomEvent).detail);
    window.addEventListener('prismlab:open-notification', onOpen);
    try {
      mock.emit('desktop:notification-activated', {
        projectId: 'proj-1',
        conversationId: 'conv-1',
        category: 'completion',
        taskId: 'task-9',
      });
      expect(opened).toEqual([
        { projectId: 'proj-1', conversationId: 'conv-1', category: 'completion', taskId: 'task-9' },
      ]);
    } finally {
      window.removeEventListener('prismlab:open-notification', onOpen);
    }
  });

  it('syncs desktopDrop context via IPC and forwards desktop:drop-* events into DOM CustomEvents', async () => {
    const mock = installMockTauri((cmd) => (cmd === 'desktop_bootstrap_state' ? sampleBootstrap() : undefined));
    await bootstrapDesktop();
    rebindDesktopDropEvents();

    const cleanup = registerDesktopDropContext({
      projectId: 'p-drop',
      workspace: 'D:\\ws',
      canAttachFiles: true,
    });
    expect(mock.invoke).toHaveBeenCalledWith('desktop_set_drop_context', {
      context: { projectId: 'p-drop', workspace: 'D:\\ws', canAttachFiles: true },
    });

    const received: string[] = [];
    const onHover = (e: Event) => received.push(`hover:${JSON.stringify((e as CustomEvent).detail)}`);
    const onFolder = (e: Event) => received.push(`folder:${JSON.stringify((e as CustomEvent).detail)}`);
    const onFiles = (e: Event) => received.push(`files:${JSON.stringify((e as CustomEvent).detail)}`);
    window.addEventListener(DESKTOP_DROP_HOVER, onHover);
    window.addEventListener(DESKTOP_DROP_FOLDER, onFolder);
    window.addEventListener(DESKTOP_DROP_FILES, onFiles);
    try {
      mock.emit('desktop:drop-hover', { active: true, kind: 'files', count: 2 });
      mock.emit('desktop:drop-folder', { path: 'D:\\repo' });
      mock.emit('desktop:drop-files', { workspaceFiles: ['a.md'], uploaded: [], errors: [] });
      expect(received).toEqual([
        'hover:{"active":true,"kind":"files","count":2}',
        'folder:{"path":"D:\\\\repo"}',
        'files:{"workspaceFiles":["a.md"],"uploaded":[],"errors":[]}',
      ]);
    } finally {
      window.removeEventListener(DESKTOP_DROP_HOVER, onHover);
      window.removeEventListener(DESKTOP_DROP_FOLDER, onFolder);
      window.removeEventListener(DESKTOP_DROP_FILES, onFiles);
      cleanup();
    }
    expect(mock.invoke).toHaveBeenLastCalledWith('desktop_set_drop_context', { context: null });
  });

  it('handles DesktopCloseDialogHost via desktop:close-requested, acks immediately, responds on choice, and cancels on desktop:close-cancelled', async () => {
    const mock = installMockTauri((cmd) => (cmd === 'desktop_bootstrap_state' ? sampleBootstrap() : undefined));
    await bootstrapDesktop();

    render(createElement(DesktopCloseDialogHost));
    act(() => {
      mock.emit('desktop:close-requested', {
        requestId: 'close-ipc-1',
        ownership: 'owned',
        activeAgents: 2,
        trayAvailable: true,
      });
    });

    expect(screen.getByRole('dialog', { name: '关闭 PrismLab' })).toBeVisible();
    await waitFor(() => expect(mock.invoke).toHaveBeenCalledWith('desktop_ack_close', { requestId: 'close-ipc-1' }));

    fireEvent.click(screen.getByRole('checkbox', { name: '记住我的选择' }));
    fireEvent.click(screen.getByRole('button', { name: '最小化到托盘' }));
    expect(mock.invoke).toHaveBeenCalledWith('desktop_respond_close', {
      requestId: 'close-ipc-1',
      action: 'tray',
      remember: true,
    });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    act(() => {
      mock.emit('desktop:close-requested', {
        requestId: 'close-ipc-2',
        ownership: 'attached',
        trayAvailable: true,
      });
    });
    expect(screen.getByRole('dialog', { name: '关闭 PrismLab' })).toBeVisible();
    act(() => {
      mock.emit('desktop:close-cancelled', { requestId: 'close-ipc-2' });
    });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('activates IntegratedTitlebar via Tauri capabilities without legacy window controls and reacts to desktop:window-state & snap state', async () => {
    const mock = installMockTauri((cmd) => {
      if (cmd === 'desktop_bootstrap_state') return sampleBootstrap({ maximized: false });
      if (cmd === 'plugin:window|is_maximized') return false;
      return undefined;
    });
    await bootstrapDesktop();

    expect(isDesktopTitlebarAvailable()).toBe(true);
    render(createElement(IntegratedTitlebar, { projectTitle: '测试项目' }));

    const minimize = screen.getByRole('button', { name: '最小化' });
    fireEvent.click(minimize);
    expect(mock.invoke).toHaveBeenCalledWith('plugin:window|minimize', { label: 'main' });

    act(() => {
      mock.emit('desktop:window-state', { maximized: true, focused: true });
    });
    expect(screen.getByRole('button', { name: '向下还原' })).toBeVisible();

    act(() => {
      mock.emit('desktop:snap-maximize-state', { hovered: true, pressed: false });
    });
    expect(screen.getByRole('button', { name: '向下还原' })).toHaveAttribute('data-snap-hovered', 'true');
  });

  it('uses direct native desktop_pick_directory in useDirectoryPicker with zero HTTP polling', async () => {
    const mock = installMockTauri((cmd) => {
      if (cmd === 'desktop_bootstrap_state') return sampleBootstrap();
      if (cmd === 'desktop_pick_directory') return { path: 'D:\\native-picked' };
      return undefined;
    });
    await bootstrapDesktop();

    const httpApi = {
      directoryPickerSupport: vi.fn().mockResolvedValue({ supported: true }),
      startDirectoryPicker: vi.fn(),
      directoryPicker: vi.fn(),
    };
    const onSelected = vi.fn();
    const { result } = renderHook(() => useDirectoryPicker(httpApi, true, onSelected));

    expect(result.current.supported).toBe(true);
    expect(httpApi.directoryPickerSupport).not.toHaveBeenCalled();

    act(() => {
      result.current.choose('open');
    });
    await waitFor(() => expect(onSelected).toHaveBeenCalledWith('D:\\native-picked', 'open'));
    expect(mock.invoke).toHaveBeenCalledWith('desktop_pick_directory', { title: '打开文件夹' });
    expect(httpApi.startDirectoryPicker).not.toHaveBeenCalled();
    expect(httpApi.directoryPicker).not.toHaveBeenCalled();
  });

  it('syncs closeBehavior via desktop_set_window_prefs and delivers ended connection to installDesktopExit without window.eval', async () => {
    const mock = installMockTauri((cmd) => {
      if (cmd === 'desktop_bootstrap_state') return sampleBootstrap({ closeBehavior: { behavior: 'ask', revision: 1 } });
      if (cmd === 'desktop_set_window_prefs') {
        return { alwaysOnTop: false, keepAwake: 'off', closeBehavior: 'quit', revision: 2 };
      }
      return undefined;
    });
    await bootstrapDesktop();

    // User updates closeBehavior -> syncs to Rust
    updateAppPreferences({ closeBehavior: 'quit' });
    expect(getAppPreferences().closeBehavior).toBe('quit');
    expect(mock.invoke).toHaveBeenCalledWith('desktop_set_window_prefs', { closeBehavior: 'quit' });

    // Ended desktop connection feeds installDesktopExit.serviceEnded cleanly
    const serviceEnded = vi.fn();
    const dispose = installDesktopExit({
      request: vi.fn(),
      status: () => ({ disposition: 'presented' }),
      serviceEnded,
    });
    try {
      applyDesktopConnectionState({
        state: 'ended',
        serviceId: 'svc-boot',
        code: '0',
        title: '后台已结束',
        message: '页面保留',
      });
      expect(serviceEnded).toHaveBeenCalledExactlyOnceWith({ version: 1, serviceId: 'svc-boot' });
    } finally {
      dispose();
    }
  });
});
