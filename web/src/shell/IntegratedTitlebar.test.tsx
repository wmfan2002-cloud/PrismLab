import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import IntegratedTitlebar, {
  DESKTOP_TITLEBAR_READY,
  DESKTOP_WINDOW_STATE_EVENT,
  isDesktopTitlebarAvailable,
  type DesktopWindowControls,
} from './IntegratedTitlebar';
import { SessionTabStrip, type SessionTabItem } from './SessionTabStrip';
import { CLOSE_FREEZE_WIDTH_STEPS, snapCloseFreezeWidth } from './useCloseFreeze';

function makeTabs(): SessionTabItem[] {
  return [
    { id: 'conv-1', title: '基线消融', projectName: 'Alpha', status: 'working' },
    { id: 'conv-2', title: '超参搜索', projectName: 'Beta', status: 'needs_you' },
    { id: 'conv-3', title: '草稿笔记', projectName: 'Alpha', status: 'idle', closable: false },
  ];
}

function makeControls(overrides: Partial<DesktopWindowControls> = {}): DesktopWindowControls {
  return {
    minimize: vi.fn(),
    toggleMaximize: vi.fn().mockResolvedValue(true),
    close: vi.fn(),
    startDragging: vi.fn(),
    isMaximized: vi.fn().mockResolvedValue(false),
    ...overrides,
  };
}

describe('IntegratedTitlebar & SessionTabStrip & useCloseFreeze', () => {
  afterEach(() => {
    delete window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__;
    delete window.__PRISMLAB_WINDOW_CONTROLS__;
    delete window.__PRISMLAB_WINDOW_MAXIMIZED__;
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('falls back gracefully in Web standalone mode with zero dead window buttons', () => {
    const onToggleSidebar = vi.fn();
    const { container } = render(
      <IntegratedTitlebar
        projectTitle="论文实验工作区"
        onToggleSidebar={onToggleSidebar}
        tabStripProps={{
          tabs: makeTabs(),
          activeTabId: 'conv-1',
          onSelectTab: vi.fn(),
          onCloseTab: vi.fn(),
          onNewTab: vi.fn(),
        }}
        rightSlot={<button type="button">命令面板</button>}
      />,
    );

    expect(isDesktopTitlebarAvailable()).toBe(false);
    expect(screen.getByRole('banner', { name: '工作台顶栏' })).not.toHaveAttribute('data-desktop-titlebar');
    expect(screen.getByText('PrismLab')).toBeVisible();
    expect(screen.getByText('论文实验工作区')).toBeVisible();

    expect(screen.queryByRole('button', { name: '最小化' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '最大化' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '关闭窗口' })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '收起侧栏' }));
    expect(onToggleSidebar).toHaveBeenCalledOnce();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('activates desktop window controls, state sync, and drag guards via the Tauri bridge', async () => {
    const controls = makeControls();
    window.__PRISMLAB_WINDOW_CONTROLS__ = controls;
    window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__ = true;

    const onSelectTab = vi.fn();
    const { container } = render(
      <IntegratedTitlebar
        tabStripProps={{
          tabs: makeTabs(),
          activeTabId: 'conv-1',
          onSelectTab,
        }}
        rightSlot={<button type="button">快捷设置</button>}
      />,
    );

    expect(isDesktopTitlebarAvailable()).toBe(true);
    const bar = screen.getByRole('banner', { name: '工作台顶栏' });
    expect(bar).toHaveAttribute('data-desktop-titlebar', 'true');

    await waitFor(() => expect(controls.isMaximized).toHaveBeenCalledTimes(1));

    // Minimize & Close controls
    fireEvent.click(screen.getByRole('button', { name: '最小化' }));
    expect(controls.minimize).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: '关闭窗口' }));
    expect(controls.close).toHaveBeenCalledTimes(1);

    // Drag spacer triggers startDragging on primary mousedown, while interactive elements do NOT.
    const dragRegion = screen.getByTestId('titlebar-drag-region');
    fireEvent.mouseDown(dragRegion, { button: 0 });
    expect(controls.startDragging).toHaveBeenCalledTimes(1);

    fireEvent.mouseDown(dragRegion, { button: 2 });
    expect(controls.startDragging).toHaveBeenCalledTimes(1);

    fireEvent.mouseDown(screen.getByRole('tab', { name: /基线消融/ }), { button: 0 });
    fireEvent.mouseDown(screen.getByRole('button', { name: '快捷设置' }), { button: 0 });
    expect(controls.startDragging).toHaveBeenCalledTimes(1);

    // Double-click on blank region toggles maximize; double-click on interactive button does NOT.
    fireEvent.doubleClick(screen.getByRole('button', { name: '快捷设置' }));
    expect(controls.toggleMaximize).not.toHaveBeenCalled();

    fireEvent.doubleClick(dragRegion);
    await waitFor(() => expect(controls.toggleMaximize).toHaveBeenCalledTimes(1));
    await waitFor(() => {
      expect(bar).toHaveAttribute('data-maximized', 'true');
      expect(screen.getByRole('button', { name: '向下还原' })).toBeVisible();
    });

    // External window-state event from titlebar.rs updates maximized indicator.
    act(() => {
      window.dispatchEvent(new CustomEvent(DESKTOP_WINDOW_STATE_EVENT, { detail: { maximized: false } }));
    });
    expect(bar).not.toHaveAttribute('data-maximized');
    expect(screen.getByRole('button', { name: '最大化' })).toBeVisible();

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('upgrades dynamically when prismlab:desktop-titlebar-ready fires after mount', () => {
    const controls = makeControls();
    render(
      <IntegratedTitlebar
        tabStripProps={{
          tabs: makeTabs(),
          activeTabId: 'conv-1',
          onSelectTab: vi.fn(),
        }}
      />,
    );

    expect(screen.queryByRole('button', { name: '最小化' })).not.toBeInTheDocument();

    act(() => {
      window.__PRISMLAB_WINDOW_CONTROLS__ = controls;
      window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__ = true;
      window.dispatchEvent(new Event(DESKTOP_TITLEBAR_READY));
    });

    expect(screen.getByRole('button', { name: '最小化' })).toBeVisible();
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeVisible();
  });

  it('handles SessionTabStrip selection, close button, middle-click, keyboard nav, and new-tab action', () => {
    const onSelectTab = vi.fn();
    const onCloseTab = vi.fn();
    const onNewTab = vi.fn();

    render(
      <SessionTabStrip
        tabs={makeTabs()}
        activeTabId="conv-1"
        onSelectTab={onSelectTab}
        onCloseTab={onCloseTab}
        onNewTab={onNewTab}
      />,
    );

    const tablist = screen.getByRole('tablist', { name: '已打开会话' });
    const tabs = within(tablist).getAllByRole('tab');
    expect(tabs).toHaveLength(3);
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    // Distinct titles omit redundant project suffix tags by default, keeping project context in the tooltip.
    expect(within(tabs[0]).queryByText('Alpha')).not.toBeInTheDocument();
    expect(within(tabs[1]).queryByText('Beta')).not.toBeInTheDocument();
    expect(tabs[0]).toHaveAttribute('title', expect.stringContaining('项目：Alpha'));
    expect(tabs[1]).toHaveAttribute('title', expect.stringContaining('项目：Beta'));

    // Non-closable tab has no close button.
    expect(screen.queryByRole('button', { name: '关闭标签 草稿笔记' })).not.toBeInTheDocument();

    // Click to select
    fireEvent.click(tabs[1]);
    expect(onSelectTab).toHaveBeenCalledWith('conv-2');

    // Close via button
    fireEvent.click(screen.getByRole('button', { name: '关闭标签 基线消融' }));
    expect(onCloseTab).toHaveBeenCalledWith('conv-1');

    // Middle-click mousedown + browser trailing auxclick closes only ONCE.
    fireEvent.mouseDown(tabs[1], { button: 1 });
    fireEvent(tabs[1], new MouseEvent('auxclick', { bubbles: true, button: 1 }));
    expect(onCloseTab).toHaveBeenCalledTimes(2);
    expect(onCloseTab).toHaveBeenLastCalledWith('conv-2');

    // Standalone auxclick (when caller dispatches auxclick directly) also closes once.
    fireEvent(tabs[1], new MouseEvent('auxclick', { bubbles: true, button: 1 }));
    expect(onCloseTab).toHaveBeenCalledTimes(3);
    expect(onCloseTab).toHaveBeenLastCalledWith('conv-2');

    // Keyboard navigation & Delete
    tabs[0].focus();
    fireEvent.keyDown(tabs[0], { key: 'ArrowRight' });
    expect(onSelectTab).toHaveBeenLastCalledWith('conv-2');
    expect(tabs[1]).toHaveFocus();

    fireEvent.keyDown(tabs[1], { key: 'End' });
    expect(onSelectTab).toHaveBeenLastCalledWith('conv-3');
    expect(tabs[2]).toHaveFocus();

    fireEvent.keyDown(tabs[2], { key: 'Home' });
    expect(onSelectTab).toHaveBeenLastCalledWith('conv-1');
    expect(tabs[0]).toHaveFocus();

    fireEvent.keyDown(tabs[0], { key: 'Delete' });
    expect(onCloseTab).toHaveBeenCalledTimes(4);
    expect(onCloseTab).toHaveBeenLastCalledWith('conv-1');

    // Non-closable tab ignores Delete
    fireEvent.keyDown(tabs[2], { key: 'Delete' });
    expect(onCloseTab).toHaveBeenCalledTimes(4);

    fireEvent.click(screen.getByRole('button', { name: '新建对话' }));
    expect(onNewTab).toHaveBeenCalledOnce();
  });

  it('shows SessionTabStrip project tags when multiProject is enabled or titles collide across projects', () => {
    const { rerender } = render(
      <SessionTabStrip
        tabs={makeTabs()}
        activeTabId="conv-1"
        multiProject
        onSelectTab={vi.fn()}
      />,
    );
    let tabs = within(screen.getByRole('tablist', { name: '已打开会话' })).getAllByRole('tab');
    expect(within(tabs[0]).getByText('Alpha')).toBeVisible();
    expect(within(tabs[1]).getByText('Beta')).toBeVisible();

    rerender(
      <SessionTabStrip
        tabs={[
          { id: 'conv-1', title: '基线消融', projectName: 'Alpha', status: 'working' },
          { id: 'conv-2', title: '基线消融', projectName: 'Beta', status: 'needs_you' },
          { id: 'conv-3', title: '草稿笔记', projectName: 'Alpha', status: 'idle' },
        ]}
        activeTabId="conv-1"
        onSelectTab={vi.fn()}
      />,
    );
    tabs = within(screen.getByRole('tablist', { name: '已打开会话' })).getAllByRole('tab');
    expect(within(tabs[0]).getByText('Alpha')).toBeVisible();
    expect(within(tabs[1]).getByText('Beta')).toBeVisible();
    expect(within(tabs[2]).queryByText('Alpha')).not.toBeInTheDocument();
  });

  it('freezes tab widths on close via useCloseFreeze and clears on mouseleave or 600ms timeout', () => {
    vi.useFakeTimers();
    const onCloseTab = vi.fn();

    render(
      <SessionTabStrip
        tabs={makeTabs()}
        activeTabId="conv-1"
        onSelectTab={vi.fn()}
        onCloseTab={onCloseTab}
      />,
    );

    const tablist = screen.getByRole('tablist', { name: '已打开会话' });
    expect(tablist).not.toHaveAttribute('data-close-frozen');

    // Click close button -> freezes widths immediately.
    fireEvent.click(screen.getByRole('button', { name: '关闭标签 基线消融' }));
    expect(tablist).toHaveAttribute('data-close-frozen', 'true');

    // Still frozen before 600ms elapses.
    act(() => {
      vi.advanceTimersByTime(599);
    });
    expect(tablist).toHaveAttribute('data-close-frozen', 'true');

    // Clears after 600ms idle timer expires.
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(tablist).not.toHaveAttribute('data-close-frozen');

    // Re-freeze via another close, then pointer leaves tab strip -> clears immediately.
    fireEvent.click(screen.getByRole('button', { name: '关闭标签 超参搜索' }));
    expect(tablist).toHaveAttribute('data-close-frozen', 'true');
    fireEvent.mouseLeave(tablist);
    expect(tablist).not.toHaveAttribute('data-close-frozen');

    // Discrete freeze width ladder includes 208/216/220 for wide browser-style tabs.
    expect(CLOSE_FREEZE_WIDTH_STEPS).toContain(208);
    expect(CLOSE_FREEZE_WIDTH_STEPS).toContain(216);
    expect(CLOSE_FREEZE_WIDTH_STEPS).toContain(220);
    expect(snapCloseFreezeWidth(219)).toBe(220);
    expect(snapCloseFreezeWidth(209)).toBe(208);
  });

  it('renders coordinator AgentAvatar, live status badge, pinned state, and tooltip metadata on tabs and Tab Manager', () => {
    const richTabs: SessionTabItem[] = [
      {
        id: 'tab-claude',
        conversationId: 'conv-claude-01',
        title: '核心架构评审',
        projectName: 'PrismLab',
        coordinatorRuntime: 'claude',
        coordinatorLabel: 'Claude Opus',
        pinned: true,
        closable: false,
        status: 'working',
      },
      {
        id: 'tab-codex',
        conversationId: 'conv-codex-02',
        title: '性能优化',
        projectName: 'PrismLab',
        coordinatorRuntime: 'codex',
        coordinatorLabel: 'Codex Max',
        status: 'needs_you',
      },
      {
        id: 'tab-idle',
        conversationId: 'conv-idle-03',
        title: '灵感草稿',
        projectName: 'Notes',
        coordinatorRuntime: 'gemini',
        coordinatorLabel: 'Gemini CLI',
        status: 'idle',
      },
      {
        id: 'tab-plain',
        title: '无主控对话',
        status: 'idle',
      },
    ];

    const { container } = render(
      <SessionTabStrip
        tabs={richTabs}
        activeTabId="tab-claude"
        onSelectTab={vi.fn()}
        onCloseTab={vi.fn()}
      />,
    );

    const claudeWrap = container.querySelector('[data-tab-id="tab-claude"]') as HTMLElement;
    expect(claudeWrap).toHaveAttribute('data-pinned', 'true');
    expect(claudeWrap.querySelector('.session-tab-avatar.agent-avatar-claude')).not.toBeNull();
    expect(claudeWrap.querySelector('.session-tab-status-badge[data-status="working"]')).not.toBeNull();
    expect(claudeWrap.querySelector('.session-tab-pin-badge')).not.toBeNull();
    expect(claudeWrap.querySelector('.session-tab-close')).toBeNull();

    const claudeBtn = within(claudeWrap).getByRole('tab');
    expect(claudeBtn).toHaveAttribute('title', expect.stringContaining('主控：Claude Opus'));
    expect(claudeBtn).toHaveAttribute('title', expect.stringContaining('ID：conv-claude-01'));

    const codexWrap = container.querySelector('[data-tab-id="tab-codex"]') as HTMLElement;
    expect(codexWrap.querySelector('.session-tab-avatar.agent-avatar-codex')).not.toBeNull();
    expect(codexWrap.querySelector('.session-tab-status-badge[data-status="needs_you"]')).not.toBeNull();

    // Idle coordinator tab shows avatar without attention/working badge dot.
    const idleWrap = container.querySelector('[data-tab-id="tab-idle"]') as HTMLElement;
    expect(idleWrap.querySelector('.session-tab-avatar.agent-avatar-gemini')).not.toBeNull();
    expect(idleWrap.querySelector('.session-tab-status-badge')).toBeNull();

    // Tab without coordinatorRuntime falls back to status dot.
    const plainWrap = container.querySelector('[data-tab-id="tab-plain"]') as HTMLElement;
    expect(plainWrap.querySelector('.session-tab-avatar')).toBeNull();
    expect(plainWrap.querySelector('.session-tab-dot[data-status="idle"]')).not.toBeNull();

    // Open Tab Manager popover -> shows coordinator avatars inside popover rows too.
    fireEvent.click(screen.getByRole('button', { name: '全部已打开会话（共 4 个）' }));
    const dialog = screen.getByRole('dialog', { name: '已打开会话列表' });
    expect(dialog.querySelector('.session-tab-avatar.agent-avatar-claude')).not.toBeNull();
    expect(dialog.querySelector('.session-tab-avatar.agent-avatar-codex')).not.toBeNull();
    expect(dialog.querySelector('.session-tab-avatar.agent-avatar-gemini')).not.toBeNull();
    expect(document.body.querySelector('[style]')).toBeNull();
  });

  it('supports Tab Manager search filtering, status filter pills, and bulk hygiene actions (关闭空闲 / 关闭其他)', () => {
    const onSelectTab = vi.fn();
    const onCloseTab = vi.fn();
    const onCloseIdleTabs = vi.fn();
    const onCloseOtherTabs = vi.fn();

    const tabs: SessionTabItem[] = [
      {
        id: 't-1',
        conversationId: 'conv-alpha-1',
        title: '训练日志排查',
        projectName: 'Alpha',
        coordinatorRuntime: 'claude',
        coordinatorLabel: 'Claude',
        status: 'working',
      },
      {
        id: 't-2',
        conversationId: 'conv-beta-2',
        title: '审批待确认',
        projectName: 'Beta',
        coordinatorRuntime: 'codex',
        coordinatorLabel: 'Codex',
        status: 'needs_you',
      },
      {
        id: 't-3',
        conversationId: 'conv-gamma-3',
        title: '旧实验记录',
        projectName: 'Gamma',
        coordinatorRuntime: 'pi',
        coordinatorLabel: 'Pi',
        status: 'idle',
      },
      {
        id: 't-4',
        conversationId: 'conv-pin-4',
        title: '常驻文档',
        projectName: 'Alpha',
        pinned: true,
        closable: false,
        status: 'idle',
      },
    ];

    render(
      <SessionTabStrip
        tabs={tabs}
        activeTabId="t-1"
        onSelectTab={onSelectTab}
        onCloseTab={onCloseTab}
        onCloseIdleTabs={onCloseIdleTabs}
        onCloseOtherTabs={onCloseOtherTabs}
      />,
    );

    // Tab Manager button is always shown when >= 2 tabs are open.
    const trigger = screen.getByRole('button', { name: '全部已打开会话（共 4 个）' });
    fireEvent.click(trigger);

    const dialog = screen.getByRole('dialog', { name: '已打开会话列表' });
    const searchInput = within(dialog).getByRole('searchbox', { name: '搜索已打开会话' });
    expect(searchInput).toHaveFocus();

    // Filter by coordinator label / ID.
    fireEvent.change(searchInput, { target: { value: 'conv-beta-2' } });
    expect(within(dialog).getByText('审批待确认')).toBeVisible();
    expect(within(dialog).queryByText('训练日志排查')).not.toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole('button', { name: '清除搜索' }));
    expect(within(dialog).getByText('训练日志排查')).toBeVisible();

    // Status filter pills filter cleanly.
    fireEvent.click(within(dialog).getByRole('button', { name: /进行中/ }));
    expect(within(dialog).getByText('训练日志排查')).toBeVisible();
    expect(within(dialog).queryByText('旧实验记录')).not.toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole('button', { name: /待处理/ }));
    expect(within(dialog).getByText('审批待确认')).toBeVisible();
    expect(within(dialog).queryByText('训练日志排查')).not.toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole('button', { name: /全部/ }));

    // Bulk hygiene actions work cleanly.
    const closeIdleBtn = within(dialog).getByRole('button', { name: '关闭空闲' });
    expect(closeIdleBtn).toBeEnabled();
    fireEvent.click(closeIdleBtn);
    expect(onCloseIdleTabs).toHaveBeenCalledTimes(1);

    // Reopen and test 关闭其他.
    fireEvent.click(trigger);
    const reopenedDialog = screen.getByRole('dialog', { name: '已打开会话列表' });
    const closeOtherBtn = within(reopenedDialog).getByRole('button', { name: '关闭其他' });
    expect(closeOtherBtn).toBeEnabled();
    fireEvent.click(closeOtherBtn);
    expect(onCloseOtherTabs).toHaveBeenCalledWith('t-1');
    expect(document.body.querySelector('[style]')).toBeNull();
  });

  it('opens right-click context menu on top tabs with zero inline styles and invokes all tab actions', () => {
    const onPinTab = vi.fn();
    const onRenameTab = vi.fn();
    const onCopyTabId = vi.fn();
    const onForkTab = vi.fn();
    const onExportTab = vi.fn();
    const onCloseTab = vi.fn();
    const onCloseOtherTabs = vi.fn();
    const onCloseTabsToRight = vi.fn();
    const onCloseIdleTabs = vi.fn();

    const tabs: SessionTabItem[] = [
      { id: 'c-1', title: '对话一', status: 'working', pinned: false },
      { id: 'c-2', title: '对话二', status: 'idle', pinned: false },
      { id: 'c-3', title: '对话三', status: 'idle', pinned: false },
    ];

    const { container } = render(
      <SessionTabStrip
        tabs={tabs}
        activeTabId="c-1"
        onSelectTab={vi.fn()}
        onPinTab={onPinTab}
        onRenameTab={onRenameTab}
        onCopyTabId={onCopyTabId}
        onForkTab={onForkTab}
        onExportTab={onExportTab}
        onCloseTab={onCloseTab}
        onCloseOtherTabs={onCloseOtherTabs}
        onCloseTabsToRight={onCloseTabsToRight}
        onCloseIdleTabs={onCloseIdleTabs}
      />,
    );

    const openContextFor = (tabId: string) => {
      const wrap = container.querySelector(`[data-tab-id="${tabId}"]`) as HTMLElement;
      fireEvent.contextMenu(wrap, { clientX: 320 });
      return screen.getByRole('menu', { name: /标签操作$/ });
    };

    let menu = openContextFor('c-1');
    expect(menu).toHaveAttribute('data-anchor-col');
    expect(document.body.querySelector('[style]')).toBeNull();
    fireEvent.click(within(menu).getByRole('menuitem', { name: '关闭右侧标签' }));
    expect(onCloseTabsToRight).toHaveBeenCalledWith('c-1');

    menu = openContextFor('c-2');
    fireEvent.click(within(menu).getByRole('menuitem', { name: '复制对话 ID' }));
    expect(onCopyTabId).toHaveBeenCalledWith('c-2');

    menu = openContextFor('c-2');
    fireEvent.click(within(menu).getByRole('menuitem', { name: '置顶' }));
    expect(onPinTab).toHaveBeenCalledWith('c-2', true);

    menu = openContextFor('c-2');
    fireEvent.click(within(menu).getByRole('menuitem', { name: '重命名' }));
    expect(onRenameTab).toHaveBeenCalledWith('c-2');

    menu = openContextFor('c-2');
    fireEvent.click(within(menu).getByRole('menuitem', { name: '从此对话新建分支' }));
    expect(onForkTab).toHaveBeenCalledWith('c-2');

    menu = openContextFor('c-2');
    fireEvent.click(within(menu).getByRole('menuitem', { name: '导出 Markdown' }));
    expect(onExportTab).toHaveBeenCalledWith('c-2');

    menu = openContextFor('c-2');
    fireEvent.click(within(menu).getByRole('menuitem', { name: '关闭其他标签' }));
    expect(onCloseOtherTabs).toHaveBeenCalledWith('c-2');

    menu = openContextFor('c-2');
    fireEvent.click(within(menu).getByRole('menuitem', { name: '关闭空闲标签' }));
    expect(onCloseIdleTabs).toHaveBeenCalledTimes(1);

    // Rightmost tab disables 关闭右侧标签; Escape dismisses menu cleanly.
    menu = openContextFor('c-3');
    expect(within(menu).getByRole('menuitem', { name: '关闭右侧标签' })).toBeDisabled();
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByRole('menu', { name: /标签操作$/ })).not.toBeInTheDocument();
  });

  it('shows horizontal scroll chevron buttons only when the tab strip overflows', () => {
    const originalScrollWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollWidth');
    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth');
    const originalScrollLeft = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollLeft');
    let currentScrollLeft = 100;

    Object.defineProperty(HTMLElement.prototype, 'scrollWidth', {
      configurable: true,
      get(this: HTMLElement) {
        return this.classList.contains('session-tab-strip') ? 800 : 0;
      },
    });
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get(this: HTMLElement) {
        return this.classList.contains('session-tab-strip') ? 300 : 0;
      },
    });
    Object.defineProperty(HTMLElement.prototype, 'scrollLeft', {
      configurable: true,
      get(this: HTMLElement) {
        return this.classList.contains('session-tab-strip') ? currentScrollLeft : 0;
      },
      set(this: HTMLElement, value: number) {
        if (this.classList.contains('session-tab-strip')) currentScrollLeft = value;
      },
    });

    try {
      render(
        <SessionTabStrip
          tabs={makeTabs()}
          activeTabId="conv-1"
          onSelectTab={vi.fn()}
        />,
      );

      const leftBtn = screen.getByRole('button', { name: '向左滚动标签' });
      const rightBtn = screen.getByRole('button', { name: '向右滚动标签' });
      expect(leftBtn).toBeVisible();
      expect(rightBtn).toBeVisible();

      fireEvent.click(rightBtn);
      expect(currentScrollLeft).toBeGreaterThan(100);
      const afterRight = currentScrollLeft;
      fireEvent.click(leftBtn);
      expect(currentScrollLeft).toBeLessThan(afterRight);
    } finally {
      if (originalScrollWidth) Object.defineProperty(HTMLElement.prototype, 'scrollWidth', originalScrollWidth);
      else delete (HTMLElement.prototype as { scrollWidth?: number }).scrollWidth;
      if (originalClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth);
      else delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
      if (originalScrollLeft) Object.defineProperty(HTMLElement.prototype, 'scrollLeft', originalScrollLeft);
      else delete (HTMLElement.prototype as { scrollLeft?: number }).scrollLeft;
    }
  });
});
