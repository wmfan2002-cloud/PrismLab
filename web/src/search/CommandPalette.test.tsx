import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { GitBranch, Keyboard, Layers, MessageSquare, Moon, Settings, Sparkles } from 'lucide-react';
import { ApiClient } from '../api';
import CommandPalette, {
  loadStoredRecentFiles,
  parseQuickOpenQuery,
  recordStoredRecentFile,
  type PaletteAction,
} from './CommandPalette';
import { HIGH_FREQUENCY_SHORTCUTS } from './commands';

function makeApi(overrides: Partial<Pick<ApiClient, 'projectSearch' | 'workspaceFileSearch'>> = {}) {
  const api = new ApiClient('test-token');
  vi.spyOn(api, 'projectSearch').mockImplementation(
    overrides.projectSearch ?? (async () => ({ items: [], truncated: false })),
  );
  vi.spyOn(api, 'workspaceFileSearch').mockImplementation(
    overrides.workspaceFileSearch ?? (async () => ({ items: [], truncated: false })),
  );
  return api;
}

describe('CommandPalette', () => {
  const originalPlatform = window.navigator.platform;

  beforeEach(() => {
    Object.defineProperty(window.navigator, 'platform', { value: 'Win32', configurable: true });
  });

  afterEach(() => {
    Object.defineProperty(window.navigator, 'platform', { value: originalPlatform, configurable: true });
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  function baseActions(): PaletteAction[] {
    return [
      {
        id: 'new-conversation',
        label: '新建独立对话',
        category: 'conversation',
        detail: '共享当前工作目录开启新会话',
        shortcut: 'Ctrl+Shift+O',
        icon: MessageSquare,
        onSelect: vi.fn(),
      },
      {
        id: 'fork-conversation',
        label: '分叉当前对话',
        category: 'conversation',
        detail: '从当前轮次创建分支对话',
        keywords: 'fork branch',
        icon: GitBranch,
        disabled: true,
        disabledReason: '请先产生至少一轮消息后再分叉',
        onSelect: vi.fn(),
      },
      {
        id: 'model-picker',
        label: '切换 Agent / 模型',
        category: 'model',
        shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.modelPicker,
        icon: Sparkles,
        onSelect: vi.fn(),
      },
      {
        id: 'cycle-effort',
        label: '切换思考深度',
        category: 'model',
        shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.cycleEffort,
        icon: Sparkles,
        onSelect: vi.fn(),
      },
      {
        id: 'toggle-mode',
        label: '切换执行模式',
        category: 'model',
        shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.toggleMode,
        icon: Sparkles,
        onSelect: vi.fn(),
      },
      {
        id: 'workspace-snapshot',
        label: '查看工作区快照与时间旅行',
        category: 'workspace',
        detail: '比较并恢复最近文件状态',
        keywords: 'snapshot time travel',
        icon: Layers,
        onSelect: vi.fn(),
      },
      {
        id: 'appearance',
        label: '切换为深色外观',
        category: 'settings',
        keywords: 'theme appearance',
        icon: Moon,
        onSelect: vi.fn(),
      },
      {
        id: 'settings',
        label: '设置',
        category: 'settings',
        shortcutBadge: 'Mod+,',
        icon: Settings,
        onSelect: vi.fn(),
      },
      {
        id: 'setting-network-proxy',
        label: '代理与连接设置',
        category: 'settings',
        detail: '设置 -> 网络代理',
        searchOnly: true,
        icon: Settings,
        onSelect: vi.fn(),
      },
      {
        id: 'btw-side-question',
        label: '发起旁路问答',
        category: 'task',
        detail: '不打断主线任务提出 /btw 支线问题',
        keywords: '/btw side question',
        shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.btwSideQuestion,
        icon: Keyboard,
        onSelect: vi.fn(),
      },
    ];
  }

  it('renders categorized section headers, flat shortcut keycaps, and footer keyboard hints', () => {
    const actions = baseActions();
    render(
      <CommandPalette
        api={makeApi()}
        projectId="proj-1"
        projectName="研究项目"
        connected
        actions={actions}
        onResult={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const dialog = screen.getByRole('dialog', { name: '搜索与快速打开' });
    for (const label of ['对话与分叉', '模型与模式', '工作区与快照', '设置与导航', '当前任务与旁路']) {
      expect(within(dialog).getByText(label)).toBeVisible();
    }
    expect(within(dialog).queryByRole('option', { name: /代理与连接设置/ })).not.toBeInTheDocument();

    const modelOption = within(dialog).getByRole('option', { name: /切换 Agent \/ 模型/ });
    expect(modelOption).toHaveAttribute('aria-selected', 'false');
    expect(within(modelOption).getByText('M')).toBeVisible();

    const btwOption = within(dialog).getByRole('option', { name: /发起旁路问答/ });
    expect(within(btwOption).getByText('Enter')).toBeVisible();

    const footer = dialog.querySelector('.command-palette-footer')!;
    expect(footer.textContent).toContain('↑');
    expect(footer.textContent).toContain('↓');
    expect(footer.textContent).toContain('选择');
    expect(footer.textContent).toContain('Enter');
    expect(footer.textContent).toContain('执行');
    expect(footer.textContent).toContain('Esc');
    expect(footer.textContent).toContain('关闭');
  });

  it('shows disabled items with Chinese disabledReason quietly and blocks click or Enter execution', () => {
    const actions = baseActions();
    const forkAction = actions.find(item => item.id === 'fork-conversation')!;
    const onClose = vi.fn();

    render(
      <CommandPalette
        api={makeApi()}
        connected
        actions={actions}
        onResult={vi.fn()}
        onClose={onClose}
      />,
    );

    const forkOption = screen.getByRole('option', { name: /分叉当前对话/ });
    expect(forkOption).toHaveAttribute('aria-disabled', 'true');
    expect(forkOption).toHaveAttribute('aria-selected', 'false');
    expect(within(forkOption).getByText('请先产生至少一轮消息后再分叉')).toBeVisible();

    fireEvent.pointerMove(forkOption);
    expect(forkOption).toHaveAttribute('aria-selected', 'false');

    fireEvent.click(forkOption);
    expect(forkAction.onSelect).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();

    // Filtering down to only the disabled item must not make Enter trigger it.
    const input = screen.getByRole('combobox', { name: '搜索内容或操作' });
    fireEvent.change(input, { target: { value: '> fork' } });
    expect(screen.getByRole('option', { name: /分叉当前对话/ })).toBeVisible();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(forkAction.onSelect).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });

  it('supports keyboard navigation skipping disabled rows, Home/End, IME guards, and execution', () => {
    const actions = baseActions();
    const onClose = vi.fn();

    render(
      <CommandPalette
        api={makeApi()}
        connected
        actions={actions}
        onResult={vi.fn()}
        onClose={onClose}
      />,
    );

    const input = screen.getByRole('combobox', { name: '搜索内容或操作' });
    const firstEnabled = screen.getByRole('option', { name: /新建独立对话/ });
    const secondEnabled = screen.getByRole('option', { name: /切换 Agent \/ 模型/ });
    const lastEnabled = screen.getByRole('option', { name: /发起旁路问答/ });

    expect(firstEnabled).toHaveAttribute('aria-selected', 'true');

    // ArrowDown skips the disabled fork row and lands directly on model-picker.
    fireEvent.keyDown(input, { key: 'ArrowDown' });
    expect(secondEnabled).toHaveAttribute('aria-selected', 'true');

    // End jumps to the last enabled item; ArrowUp steps back; Home returns to first enabled.
    fireEvent.keyDown(input, { key: 'End' });
    expect(lastEnabled).toHaveAttribute('aria-selected', 'true');

    fireEvent.keyDown(input, { key: 'Home' });
    expect(firstEnabled).toHaveAttribute('aria-selected', 'true');

    // IME composition protects Enter from executing prematurely.
    fireEvent.compositionStart(input);
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(actions[0].onSelect).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.compositionEnd(input);

    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(actions[2].onSelect).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('filters commands with fuzzy Chinese/English queries and offers empty-state reset', async () => {
    vi.useFakeTimers();
    const api = makeApi();
    const actions = baseActions();

    render(
      <CommandPalette
        api={api}
        projectId="proj-1"
        connected
        actions={actions}
        onResult={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const input = screen.getByRole('combobox', { name: '搜索内容或操作' });

    fireEvent.change(input, { target: { value: '> time travel' } });
    expect(screen.getByText('命令')).toBeVisible();
    expect(screen.getByRole('option', { name: /查看工作区快照与时间旅行/ })).toBeVisible();
    expect(screen.queryByRole('option', { name: /切换为深色外观/ })).not.toBeInTheDocument();

    fireEvent.change(input, { target: { value: '> theme' } });
    expect(screen.getByRole('option', { name: /切换为深色外观/ })).toBeVisible();

    fireEvent.change(input, { target: { value: '> /btw' } });
    expect(screen.getByRole('option', { name: /发起旁路问答/ })).toBeVisible();

    fireEvent.change(input, { target: { value: '代理' } });
    expect(screen.getByRole('option', { name: /代理与连接设置/ })).toBeVisible();

    fireEvent.change(input, { target: { value: 'nonexistent-query-xyz' } });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(220);
    });
    vi.useRealTimers();

    expect(await screen.findByText(/没有匹配“nonexistent-query-xyz”的结果/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '清空搜索条件' }));
    expect(input).toHaveValue('');
    expect(screen.getByRole('option', { name: /新建独立对话/ })).toBeVisible();
  });

  it('keeps recent quick jumps, file:line parsing, and stored recent files backward compatible', async () => {
    expect(parseQuickOpenQuery('src/App.tsx:42:5')).toEqual({ pathQuery: 'src/App.tsx', line: 42 });
    expect(parseQuickOpenQuery('http://localhost:3000')).toEqual({ pathQuery: 'http://localhost:3000', line: null });
    expect(parseQuickOpenQuery(':42')).toEqual({ pathQuery: ':42', line: null });

    recordStoredRecentFile('proj-1', 'src/search/CommandPalette.tsx', 18);
    expect(loadStoredRecentFiles('proj-1')).toEqual([{ path: 'src/search/CommandPalette.tsx', line: 18 }]);

    const onRecent = vi.fn();
    const onResult = vi.fn();
    const onClose = vi.fn();

    const { rerender } = render(
      <CommandPalette
        api={makeApi()}
        projectId="proj-1"
        connected
        actions={baseActions()}
        recentItems={[{ id: 'conv-1', title: '实验基线对比', subtitle: '研究项目', onSelect: onRecent }]}
        onResult={onResult}
        onClose={onClose}
      />,
    );

    expect(screen.getByText('最近访问')).toBeVisible();
    fireEvent.keyDown(window, { key: '1', ctrlKey: true });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onRecent).toHaveBeenCalledTimes(1);

    rerender(
      <CommandPalette
        api={makeApi()}
        projectId="proj-1"
        connected
        actions={baseActions()}
        initialKind="files"
        onResult={onResult}
        onClose={vi.fn()}
      />,
    );

    const fileInput = screen.getByRole('combobox', { name: '快速打开工作区文件' });
    fireEvent.change(fileInput, { target: { value: 'CommandPalette.tsx:25' } });
    expect(screen.getByText(':25')).toBeVisible();
    const recentOption = screen.queryByRole('option', { name: /CommandPalette\.tsx/ });
    expect(recentOption).not.toBeInTheDocument();

    fireEvent.change(fileInput, { target: { value: '' } });
    const restoredRecent = await screen.findByRole('option', { name: /CommandPalette\.tsx/ });
    fireEvent.click(restoredRecent);
    expect(onResult).toHaveBeenCalledWith(expect.objectContaining({
      kind: 'file',
      path: 'src/search/CommandPalette.tsx',
      line: 18,
    }));
  });
});
