import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ApiError,
  type AppUpdateInstallResult,
  type AppUpdateOpenDownloadResult,
  type AppUpdateView,
} from '../api';
import AppPreferences from '../settings/AppPreferences';
import { clearToastHistory, dismissToast, ToastHost } from '../ui';
import AppUpdateControl, {
  APP_UPDATE_CHECK_INTERVAL_MS,
  APP_UPDATE_INITIAL_DELAY_MS,
  resetAppUpdateStore,
  type AppUpdateApi,
} from './AppUpdateControl';
import WorkspaceTreeSidebar from './WorkspaceTreeSidebar';

const appUpdateCssPath = existsSync(resolve(process.cwd(), 'src/shell/app-update.css'))
  ? resolve(process.cwd(), 'src/shell/app-update.css')
  : resolve(process.cwd(), 'web/src/shell/app-update.css');
const appUpdateStyles = readFileSync(appUpdateCssPath, 'utf8');

const sidebarCssPath = existsSync(resolve(process.cwd(), 'src/shell/WorkspaceTreeSidebar.css'))
  ? resolve(process.cwd(), 'src/shell/WorkspaceTreeSidebar.css')
  : resolve(process.cwd(), 'web/src/shell/WorkspaceTreeSidebar.css');
const sidebarStyles = readFileSync(sidebarCssPath, 'utf8');

function makeUpdateView(overrides: Partial<AppUpdateView> = {}): AppUpdateView {
  return {
    current_version: '0.1.25',
    status: 'up_to_date',
    latest_version: '0.1.25',
    release_notes: null,
    release_date: null,
    download_url: null,
    release_page_url: null,
    manifest_url: 'https://updates.prismlab.local/latest.json',
    configured: true,
    checked_at_ms: Date.UTC(2026, 10, 26, 10, 30),
    error: null,
    ...overrides,
  };
}

function makeMockApi(overrides: Partial<AppUpdateApi> = {}) {
  const checkAppUpdate = vi.fn<NonNullable<AppUpdateApi['checkAppUpdate']>>().mockResolvedValue(
    makeUpdateView(),
  );
  const appUpdate = vi.fn<NonNullable<AppUpdateApi['appUpdate']>>().mockResolvedValue(
    makeUpdateView(),
  );
  const openAppUpdateDownload = vi
    .fn<NonNullable<AppUpdateApi['openAppUpdateDownload']>>()
    .mockResolvedValue({
      opened: true,
      url: 'https://releases.example.com/PrismLab-0.2.0-setup.exe',
    } satisfies AppUpdateOpenDownloadResult);
  return {
    appUpdate,
    checkAppUpdate,
    openAppUpdateDownload,
    ...overrides,
  };
}

afterEach(() => {
  vi.useRealTimers();
  resetAppUpdateStore();
  dismissToast();
  clearToastHistory();
});

describe('AppUpdateControl', () => {
  it('runs a quiet background check after the idle delay and re-checks every 6 hours without toast spam', async () => {
    vi.useFakeTimers();
    const api = makeMockApi({
      checkAppUpdate: vi
        .fn()
        .mockResolvedValueOnce(makeUpdateView({ status: 'up_to_date', current_version: '0.1.25' }))
        .mockResolvedValueOnce(
          makeUpdateView({
            status: 'available',
            current_version: '0.1.25',
            latest_version: '0.2.0',
            release_notes: '- 新增自动更新检测',
          }),
        ),
    });

    render(
      <>
        <AppUpdateControl api={api} connected />
        <ToastHost />
      </>,
    );

    expect(api.checkAppUpdate).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS - 1);
    });
    expect(api.checkAppUpdate).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(api.checkAppUpdate).toHaveBeenCalledTimes(1);

    // Quiet state when up-to-date, zero toasts emitted, wrapped in Radix Hint (no duplicate native title).
    const quietTrigger = screen.getByRole('button', { name: '检查更新（v0.1.25）' });
    expect(quietTrigger).toHaveAttribute('data-update-state', 'up_to_date');
    expect(quietTrigger).toHaveClass('app-update-trigger', 'wts-bottom-icon-btn', 'is-quiet');
    expect(quietTrigger).not.toHaveAttribute('title');
    expect(screen.queryByRole('status')).not.toBeInTheDocument();

    // Periodic 6-hour re-check discovers the new release.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_CHECK_INTERVAL_MS);
    });
    expect(api.checkAppUpdate).toHaveBeenCalledTimes(2);

    const availableTrigger = screen.getByRole('button', {
      name: '发现新版本 v0.2.0',
    });
    expect(availableTrigger).toHaveAttribute('data-update-state', 'available');
    expect(availableTrigger).toHaveClass('app-update-trigger', 'is-available');
    expect(availableTrigger.querySelector('.app-update-dot')).not.toBeNull();
  });

  it('guards cleanly when api lacks checkAppUpdate (legacy mocks) or when disconnected', async () => {
    vi.useFakeTimers();
    const legacyApi: AppUpdateApi = {};

    const { rerender } = render(<AppUpdateControl api={legacyApi} connected />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS + 100);
    });

    const trigger = screen.getByRole('button', { name: '检查更新' });
    expect(trigger).toHaveAttribute('data-update-state', 'idle');

    const realApi = makeMockApi();
    rerender(<AppUpdateControl api={realApi} connected={false} />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS + 100);
    });
    expect(realApi.checkAppUpdate).not.toHaveBeenCalled();
  });

  it('keeps the quiet icon hidden at rest in CSS and reveals it on footer hover, focus, and touch devices', () => {
    const stylesheet = document.createElement('style');
    stylesheet.textContent = appUpdateStyles;
    document.head.append(stylesheet);
    try {
      const rules = [...stylesheet.sheet!.cssRules];
      const styleRules = rules.filter(rule => rule.type === CSSRule.STYLE_RULE) as CSSStyleRule[];
      const quietRest = styleRules.find(rule => rule.selectorText === '.app-update-trigger.is-quiet');
      expect(quietRest?.style.getPropertyValue('opacity')).toBe('0');

      const quietReveal = styleRules.find(
        rule =>
          rule.selectorText.includes('.wts-settings-footer-row:is(:hover, :focus-within)') &&
          rule.selectorText.includes('.app-update-trigger.is-quiet'),
      );
      expect(quietReveal?.style.getPropertyValue('opacity')).toBe('1');

      const available = styleRules.find(
        rule => rule.selectorText === '.app-update-trigger.is-available',
      );
      expect(available?.style.getPropertyValue('opacity')).toBe('1');

      const touchMedia = rules.find(
        rule =>
          rule.type === CSSRule.MEDIA_RULE &&
          (rule as CSSMediaRule).media.mediaText.includes('hover: none'),
      ) as CSSMediaRule | undefined;
      expect(touchMedia).toBeDefined();
      const touchQuiet = ([...touchMedia!.cssRules] as CSSStyleRule[]).find(
        rule => rule.selectorText === '.app-update-trigger.is-quiet',
      );
      expect(Number(touchQuiet?.style.getPropertyValue('opacity'))).toBeGreaterThan(0);
    } finally {
      stylesheet.remove();
    }
  });

  it('keeps the update icon always visible with uniform control-height contrast matching .wts-bottom-icon-btn inside WorkspaceTreeSidebar.css', () => {
    const stylesheet = document.createElement('style');
    stylesheet.textContent = sidebarStyles;
    document.head.append(stylesheet);
    try {
      const styleRules = [...stylesheet.sheet!.cssRules].filter(
        rule => rule.type === CSSRule.STYLE_RULE,
      ) as CSSStyleRule[];

      const baseRule = styleRules.find(rule => rule.selectorText === '.wts-bottom-icon-btn');
      const uniformRule = styleRules.find(
        rule =>
          rule.selectorText ===
          '.workspace-tree-sidebar .wts-bottom .wts-bottom-bar .app-update-trigger.wts-bottom-icon-btn',
      );
      expect(uniformRule?.style.getPropertyValue('opacity')).toBe('1');
      expect(uniformRule?.style.getPropertyValue('width')).toBe('var(--control-height)');
      expect(uniformRule?.style.getPropertyValue('height')).toBe('var(--control-height)');
      expect(uniformRule?.style.getPropertyValue('width')).toBe(baseRule?.style.getPropertyValue('width'));
      expect(uniformRule?.style.getPropertyValue('color')).toBe('var(--color-nav-icon, var(--color-nav-muted))');

      const quietVisibleRule = styleRules.find(
        rule =>
          rule.selectorText ===
          '.workspace-tree-sidebar .wts-bottom .wts-bottom-bar .app-update-trigger.is-quiet',
      );
      expect(quietVisibleRule?.style.getPropertyValue('opacity')).toBe('1');
      expect(quietVisibleRule?.style.getPropertyValue('color')).toBe('var(--color-nav-icon, var(--color-nav-muted))');
    } finally {
      stylesheet.remove();
    }
  });

  it('opens the release notes modal for an available update, downloads the installer, and supports manual re-check', async () => {
    vi.useFakeTimers();
    const api = makeMockApi({
      checkAppUpdate: vi.fn().mockResolvedValue(
        makeUpdateView({
          current_version: '0.1.25',
          status: 'available',
          latest_version: '0.2.0',
          release_date: '2026-11-26',
          release_notes: [
            '## 重点更新',
            '- **桌面更新提示**：左下角静默检测并展示更新说明',
            '- 支持使用 `PRISMLAB_UPDATE_MANIFEST_URL` 指定发布清单',
            '- 查看 [变更记录](https://releases.example.com/v0.2.0) 与 [无效链接](javascript:alert(1))',
          ].join('\n'),
          download_url: 'https://releases.example.com/PrismLab-0.2.0-setup.exe',
          release_page_url: 'https://releases.example.com/v0.2.0',
        }),
      ),
    });

    render(<AppUpdateControl api={api} connected />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });

    const trigger = screen.getByRole('button', {
      name: '发现新版本 v0.2.0',
    });
    expect(trigger).toHaveAttribute('data-update-state', 'available');

    fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: '应用更新' });
    expect(dialog).toBeVisible();
    expect(within(dialog).getByText('当前 v0.1.25')).toBeVisible();
    expect(within(dialog).getByText('最新 v0.2.0')).toBeVisible();
    expect(within(dialog).getByText('发布于 2026-11-26')).toBeVisible();
    expect(within(dialog).getByText('重点更新')).toBeVisible();
    expect(within(dialog).getByText('桌面更新提示')).toBeVisible();
    expect(within(dialog).getByText('PRISMLAB_UPDATE_MANIFEST_URL')).toBeVisible();
    expect(within(dialog).getByRole('link', { name: '变更记录' })).toHaveAttribute(
      'href',
      'https://releases.example.com/v0.2.0',
    );
    expect(within(dialog).queryByRole('link', { name: '无效链接' })).not.toBeInTheDocument();

    vi.useRealTimers();
    fireEvent.click(within(dialog).getByRole('button', { name: '下载更新' }));
    await waitFor(() => expect(api.openAppUpdateDownload).toHaveBeenCalledTimes(1));
    expect(await within(dialog).findByText('已打开下载页面，下载对应版本后即可安装或替换升级。')).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: '重新检查' }));
    await waitFor(() => expect(api.checkAppUpdate).toHaveBeenCalledTimes(2));

    fireEvent.click(within(dialog).getByRole('button', { name: '稍后' }));
    expect(screen.queryByRole('dialog', { name: '应用更新' })).not.toBeInTheDocument();
  });

  it('shows the calm honest placeholder note when status is unconfigured and stays quiet without toasts', async () => {
    vi.useFakeTimers();
    const placeholderUrl = 'https://releases.prismlab.example/update-manifest.json';
    const api = makeMockApi({
      checkAppUpdate: vi.fn().mockResolvedValue(
        makeUpdateView({
          current_version: '0.1.25',
          status: 'unconfigured',
          latest_version: null,
          configured: false,
          manifest_url: placeholderUrl,
        }),
      ),
    });

    render(
      <>
        <AppUpdateControl api={api} connected />
        <ToastHost />
      </>,
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });

    const trigger = screen.getByRole('button', { name: '检查更新（v0.1.25）' });
    expect(trigger).toHaveAttribute('data-update-state', 'unconfigured');
    expect(trigger).toHaveClass('is-quiet');
    expect(screen.queryByRole('status')).not.toBeInTheDocument();

    fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: '应用更新' });
    expect(within(dialog).getByText('当前版本 v0.1.25')).toBeVisible();
    expect(dialog).toHaveTextContent(
      `未配置更新源（${placeholderUrl}），设置 PRISMLAB_UPDATE_MANIFEST_URL 后自动检查。`,
    );

    vi.useRealTimers();
    fireEvent.click(within(dialog).getByRole('button', { name: '重新检查' }));
    await waitFor(() => expect(api.checkAppUpdate).toHaveBeenCalledTimes(2));
  });

  it('shows up-to-date and error states with working manual retry', async () => {
    vi.useFakeTimers();
    const api = makeMockApi({
      checkAppUpdate: vi
        .fn()
        .mockRejectedValueOnce(new ApiError('network_error', '更新清单请求超时', 504))
        .mockResolvedValueOnce(
          makeUpdateView({
            current_version: '0.1.25',
            status: 'up_to_date',
            latest_version: '0.1.25',
          }),
        ),
    });

    render(<AppUpdateControl api={api} connected />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });

    const trigger = screen.getByRole('button', { name: '检查更新' });
    expect(trigger).toHaveAttribute('data-update-state', 'error');
    expect(trigger).toHaveClass('is-quiet');

    fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: '应用更新' });
    expect(within(dialog).getByText('检查更新失败')).toBeVisible();
    expect(within(dialog).getByText('更新清单请求超时')).toBeVisible();

    vi.useRealTimers();
    fireEvent.click(within(dialog).getByRole('button', { name: '重试' }));
    expect(await within(dialog).findByText('已是最新版本（v0.1.25）')).toBeVisible();
  });

  it('always renders the uniform update icon in the collapsed sidebar rail and highlights when an update is available', async () => {
    vi.useFakeTimers();
    const api = makeMockApi({
      checkAppUpdate: vi
        .fn()
        .mockResolvedValueOnce(makeUpdateView({ status: 'up_to_date', current_version: '0.1.25' }))
        .mockResolvedValueOnce(
          makeUpdateView({
            status: 'available',
            current_version: '0.1.25',
            latest_version: '0.3.0',
            release_notes: '- 折叠侧栏提示',
          }),
        ),
    });

    render(<AppUpdateControl api={api} connected collapsed />);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });
    const collapsedQuiet = screen.getByRole('button', {
      name: '检查更新（v0.1.25）',
    });
    expect(collapsedQuiet).toHaveClass(
      'app-update-trigger',
      'wts-bottom-icon-btn',
      'is-quiet',
      'is-collapsed',
    );
    expect(collapsedQuiet).toHaveAttribute('data-update-state', 'up_to_date');

    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_CHECK_INTERVAL_MS);
    });
    const collapsedTrigger = screen.getByRole('button', {
      name: '发现新版本 v0.3.0',
    });
    expect(collapsedTrigger).toHaveClass(
      'app-update-trigger',
      'wts-bottom-icon-btn',
      'is-available',
      'is-collapsed',
    );
    expect(collapsedTrigger).toHaveAttribute('data-update-state', 'available');
    expect(collapsedTrigger.querySelector('.app-update-dot')).not.toBeNull();
  });

  it('mounts cleanly in the unified WorkspaceTreeSidebar bottom bar and wires 应用更新 into AppPreferences system tab', async () => {
    const api = {
      ...makeMockApi({
        checkAppUpdate: vi.fn().mockResolvedValue(
          makeUpdateView({
            current_version: '0.1.25',
            status: 'available',
            latest_version: '0.2.1',
            release_notes: '- 设置页联动检查更新',
          }),
        ),
      }),
      conversations: vi.fn().mockResolvedValue({ items: [] }),
    };

    const { container } = render(
      <>
        <WorkspaceTreeSidebar
          api={api}
          onHome={vi.fn()}
          onToggleCollapse={vi.fn()}
          collapsed={false}
          projects={[]}
          onSelectConversation={vi.fn()}
          onSelectProject={vi.fn()}
          onQuickNewConversation={vi.fn()}
          onRenameConversation={vi.fn()}
          onSetConversationFlags={vi.fn()}
          route="settings"
          hasActiveProject={false}
          supportsMultiConversation={false}
          onNavigate={vi.fn()}
          theme="light"
          onToggleTheme={vi.fn()}
          onRefresh={vi.fn()}
          connectionStatus="connected"
          active
        />
        <AppPreferences
          section="system"
          system={{
            connectionStatus: 'connected',
            active: true,
          }}
        />
      </>,
    );

    const bottomBar = container.querySelector('.wts-bottom-bar');
    expect(bottomBar).not.toBeNull();
    expect(within(bottomBar as HTMLElement).getByRole('button', { name: '任务中心' })).toBeVisible();
    expect(within(bottomBar as HTMLElement).getByRole('button', { name: '设置' })).toBeVisible();
    expect(
      within(bottomBar as HTMLElement).getByRole('button', { name: /检查更新/ }),
    ).toBeVisible();
    const topNav = container.querySelector('.wts-top-nav');
    expect(topNav).not.toBeNull();
    expect(within(topNav as HTMLElement).getByRole('button', { name: '资源库' })).toBeVisible();

    const updateSettingRow = container.querySelector('[data-setting-id="app-update"]') as HTMLElement;
    expect(updateSettingRow).not.toBeNull();
    expect(within(updateSettingRow).getByText('应用更新')).toBeVisible();

    // Clicking 检查更新 inside Settings updates both Settings and the sidebar indicator.
    fireEvent.click(within(updateSettingRow).getByRole('button', { name: '检查更新' }));
    await waitFor(() => expect(api.checkAppUpdate).toHaveBeenCalledTimes(1));

    expect(await within(updateSettingRow).findByText('新版本 v0.2.1')).toBeVisible();
    expect(
      within(bottomBar as HTMLElement).getByRole('button', {
        name: '发现新版本 v0.2.1',
      }),
    ).toHaveAttribute('data-update-state', 'available');

    fireEvent.click(within(updateSettingRow).getByRole('button', { name: '查看更新' }));
    expect(screen.getByRole('dialog', { name: '应用更新' })).toBeVisible();
  });

  it('renders a clickable safe external fallback link when openAppUpdateDownload fails on headless environments', async () => {
    vi.useFakeTimers();
    const downloadUrl = 'https://releases.example.com/PrismLab-0.2.0-linux-x64.tar.gz';
    const api = makeMockApi({
      checkAppUpdate: vi.fn().mockResolvedValue(
        makeUpdateView({
          current_version: '0.1.25',
          status: 'available',
          latest_version: '0.2.0',
          release_notes: '- Linux 支持',
          download_url: downloadUrl,
          release_page_url: 'https://releases.example.com/v0.2.0',
        }),
      ),
      openAppUpdateDownload: vi.fn().mockResolvedValue({
        opened: false,
        url: downloadUrl,
        message: '未能调用本机浏览器（headless 环境），请手动打开下方链接下载。',
      } satisfies AppUpdateOpenDownloadResult),
    });

    const { unmount } = render(<AppUpdateControl api={api} connected />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });
    vi.useRealTimers();

    fireEvent.click(screen.getByRole('button', { name: '发现新版本 v0.2.0' }));
    const dialog = screen.getByRole('dialog', { name: '应用更新' });
    fireEvent.click(within(dialog).getByRole('button', { name: '下载更新' }));

    const alert = await within(dialog).findByRole('alert');
    expect(alert).toHaveTextContent('未能调用本机浏览器（headless 环境）');
    const fallbackLink = within(alert).getByRole('link', { name: downloadUrl });
    expect(fallbackLink).toHaveAttribute('href', downloadUrl);
    expect(fallbackLink).toHaveAttribute('target', '_blank');
    expect(fallbackLink).toHaveAttribute('rel', 'noopener noreferrer');
    unmount();
    resetAppUpdateStore();

    // Unsafe URLs must never be rendered as clickable links.
    vi.useFakeTimers();
    const unsafeApi = makeMockApi({
      checkAppUpdate: vi.fn().mockResolvedValue(
        makeUpdateView({
          current_version: '0.1.25',
          status: 'available',
          latest_version: '0.2.0',
          download_url: 'javascript:alert(1)',
          release_page_url: 'javascript:alert(2)',
        }),
      ),
      openAppUpdateDownload: vi.fn().mockResolvedValue({
        opened: false,
        message: '打开下载链接失败',
      } satisfies AppUpdateOpenDownloadResult),
    });

    render(<AppUpdateControl api={unsafeApi} connected />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });
    vi.useRealTimers();

    fireEvent.click(screen.getByRole('button', { name: '发现新版本 v0.2.0' }));
    const unsafeDialog = screen.getByRole('dialog', { name: '应用更新' });
    fireEvent.click(within(unsafeDialog).getByRole('button', { name: '下载更新' }));
    const unsafeAlert = await within(unsafeDialog).findByRole('alert');
    expect(unsafeAlert).toHaveTextContent('打开下载链接失败');
    expect(within(unsafeAlert).queryByRole('link')).not.toBeInTheDocument();
  });

  it('uses macOS disk image copy for open_dmg in-app updates, errors, toasts, and browser fallback', async () => {
    vi.useFakeTimers();
    const baseView = makeUpdateView({
      current_version: '0.2.12',
      status: 'available',
      latest_version: '0.2.13',
      release_notes: '- macOS DMG 应用内更新支持',
      download_url: 'https://releases.example.com/PrismLab_0.2.13_aarch64.dmg',
      can_in_app_install: true,
      install_action: 'open_dmg',
    });
    const readyView: AppUpdateView = {
      ...baseView,
      download: {
        phase: 'ready',
        version: '0.2.13',
        downloaded_bytes: 28 * 1024 * 1024,
        total_bytes: 28 * 1024 * 1024,
        progress_percent: 100,
        verified_sha256: 'a'.repeat(64),
        file_name: 'PrismLab_0.2.13_aarch64.dmg',
        error: null,
      },
    };
    const downloadAppUpdate = vi.fn().mockResolvedValue(readyView);
    const installAppUpdate = vi
      .fn<NonNullable<AppUpdateApi['installAppUpdate']>>()
      .mockResolvedValueOnce({ launched: false } satisfies AppUpdateInstallResult)
      .mockResolvedValueOnce({
        launched: true,
        version: '0.2.13',
        file_name: 'PrismLab_0.2.13_aarch64.dmg',
      } satisfies AppUpdateInstallResult);
    const api = makeMockApi({
      checkAppUpdate: vi.fn().mockResolvedValue(baseView),
      downloadAppUpdate,
      installAppUpdate,
      openAppUpdateDownload: vi.fn().mockResolvedValue({
        opened: true,
        url: baseView.download_url,
      } satisfies AppUpdateOpenDownloadResult),
    });

    render(
      <>
        <AppUpdateControl api={api} connected />
        <ToastHost />
      </>,
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });
    vi.useRealTimers();

    fireEvent.click(screen.getByRole('button', { name: '发现新版本 v0.2.13' }));
    const dialog = screen.getByRole('dialog', { name: '应用更新' });

    expect(within(dialog).getByRole('button', { name: '下载更新包' })).toBeVisible();
    expect(within(dialog).queryByRole('button', { name: '下载并安装' })).not.toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole('button', { name: '浏览器下载' }));
    expect(
      await within(dialog).findByText('已打开下载页面，下载磁盘映像后将 PrismLab 拖入“应用程序”文件夹即可升级。'),
    ).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: '下载更新包' }));
    await waitFor(() => expect(downloadAppUpdate).toHaveBeenCalledTimes(1));
    const openDmgButton = await within(dialog).findByRole('button', { name: '打开磁盘映像' });
    expect(openDmgButton).toBeVisible();

    fireEvent.click(openDmgButton);
    expect(
      await within(dialog).findByText('未能打开磁盘映像，请重试或在浏览器中手动下载安装。'),
    ).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: '打开磁盘映像' }));
    await waitFor(() => expect(installAppUpdate).toHaveBeenCalledTimes(2));
    expect(await within(dialog).findByRole('button', { name: '正在打开磁盘映像…' })).toBeDisabled();
    expect(
      within(dialog).getByText('正在打开磁盘映像，请将 PrismLab 拖入“应用程序”文件夹完成升级'),
    ).toBeVisible();
    expect(
      await screen.findByText('已打开磁盘映像，请将 PrismLab 拖入“应用程序”文件夹完成升级'),
    ).toBeVisible();
  });

  it('preserves Windows installer wording for run_installer in-app updates and browser fallback', async () => {
    vi.useFakeTimers();
    const baseView = makeUpdateView({
      current_version: '0.2.12',
      status: 'available',
      latest_version: '0.2.13',
      release_notes: '- Windows 安装包更新',
      download_url: 'https://releases.example.com/PrismLab_0.2.13_x64-setup.exe',
      can_in_app_install: true,
      install_action: 'run_installer',
    });
    const readyView: AppUpdateView = {
      ...baseView,
      download: {
        phase: 'ready',
        version: '0.2.13',
        downloaded_bytes: 29 * 1024 * 1024,
        total_bytes: 29 * 1024 * 1024,
        progress_percent: 100,
        verified_sha256: 'b'.repeat(64),
        file_name: 'PrismLab_0.2.13_x64-setup.exe',
        error: null,
      },
    };
    const downloadAppUpdate = vi.fn().mockResolvedValue(readyView);
    const installAppUpdate = vi.fn<NonNullable<AppUpdateApi['installAppUpdate']>>().mockResolvedValue({
      launched: true,
      version: '0.2.13',
      file_name: 'PrismLab_0.2.13_x64-setup.exe',
    } satisfies AppUpdateInstallResult);
    const api = makeMockApi({
      checkAppUpdate: vi.fn().mockResolvedValue(baseView),
      downloadAppUpdate,
      installAppUpdate,
      openAppUpdateDownload: vi.fn().mockResolvedValue({
        opened: true,
        url: baseView.download_url,
      } satisfies AppUpdateOpenDownloadResult),
    });

    render(
      <>
        <AppUpdateControl api={api} connected />
        <ToastHost />
      </>,
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(APP_UPDATE_INITIAL_DELAY_MS);
    });
    vi.useRealTimers();

    fireEvent.click(screen.getByRole('button', { name: '发现新版本 v0.2.13' }));
    const dialog = screen.getByRole('dialog', { name: '应用更新' });

    expect(within(dialog).getByRole('button', { name: '下载并安装' })).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: '浏览器下载' }));
    expect(
      await within(dialog).findByText('已打开下载页面，下载后运行安装包即可升级。'),
    ).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: '下载并安装' }));
    await waitFor(() => expect(downloadAppUpdate).toHaveBeenCalledTimes(1));
    const installButton = await within(dialog).findByRole('button', { name: '立即安装' });

    fireEvent.click(installButton);
    await waitFor(() => expect(installAppUpdate).toHaveBeenCalledTimes(1));
    expect(await within(dialog).findByRole('button', { name: '已启动安装程序' })).toBeDisabled();
    expect(within(dialog).getByText('已启动安装程序，请按向导完成覆盖升级')).toBeVisible();
    expect(await screen.findByText('已启动安装程序，请按向导完成升级')).toBeVisible();
  });
});
