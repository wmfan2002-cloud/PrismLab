import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  COMMAND_CATEGORIES,
  CONTEXT_PANEL_COMMAND,
  HIGH_FREQUENCY_SHORTCUTS,
  SHORTCUTS,
  SHORTCUT_GROUPS,
  createCommandRegistry,
  dispatchComposerShortcut,
  filterAndGroupCommands,
  formatShortcutCombo,
  formatShortcutKeys,
  inferCommandCategory,
  matchShortcut,
  resolveCommandAction,
  shortcutLabel,
  type CommandActionLike,
} from './commands';

function setNavigatorPlatform(value: string) {
  Object.defineProperty(window.navigator, 'platform', {
    value,
    configurable: true,
  });
}

describe('commands registry, shortcuts & fuzzy search', () => {
  const originalPlatform = window.navigator.platform;

  afterEach(() => {
    setNavigatorPlatform(originalPlatform);
    vi.restoreAllMocks();
  });

  it('defines the five canonical command categories in order', () => {
    expect(COMMAND_CATEGORIES.map(category => [category.id, category.label])).toEqual([
      ['conversation', '对话与分叉'],
      ['model', '模型与模式'],
      ['workspace', '工作区与快照'],
      ['settings', '设置与导航'],
      ['task', '当前任务与旁路'],
    ]);
  });

  it('formats Mod-* shortcut badges cleanly for Windows/Linux and macOS', () => {
    expect(HIGH_FREQUENCY_SHORTCUTS).toEqual({
      modelPicker: 'Mod+Shift+M',
      cycleEffort: 'Mod+Shift+E',
      toggleMode: 'Mod+Shift+A',
      btwSideQuestion: 'Mod+Alt+Enter',
      commandPalette: 'Mod+K',
    });

    setNavigatorPlatform('Win32');
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.modelPicker)).toEqual(['Ctrl', 'Shift', 'M']);
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.cycleEffort)).toEqual(['Ctrl', 'Shift', 'E']);
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.toggleMode)).toEqual(['Ctrl', 'Shift', 'A']);
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.btwSideQuestion)).toEqual(['Ctrl', 'Alt', 'Enter']);
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.commandPalette)).toEqual(['Ctrl', 'K']);
    expect(formatShortcutCombo(HIGH_FREQUENCY_SHORTCUTS.btwSideQuestion, 'compact')).toBe('Ctrl+Alt+Enter');

    setNavigatorPlatform('MacIntel');
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.modelPicker)).toEqual(['⇧', '⌘', 'M']);
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.btwSideQuestion)).toEqual(['⌥', '⌘', 'Enter']);
    expect(formatShortcutKeys(HIGH_FREQUENCY_SHORTCUTS.commandPalette)).toEqual(['⌘', 'K']);
    expect(formatShortcutKeys('⇧⌘\\')).toEqual(['⇧', '⌘', '\\']);
    expect(formatShortcutCombo(HIGH_FREQUENCY_SHORTCUTS.modelPicker)).toBe('⇧⌘M');
  });

  it('infers categories for legacy App palette actions cleanly', () => {
    expect(inferCommandCategory({ id: 'new-conversation', label: '新建独立对话' })).toBe('conversation');
    expect(inferCommandCategory({ id: 'fork-conversation', label: '从当前消息分叉对话' })).toBe('conversation');
    expect(inferCommandCategory({ id: 'model-picker', label: '切换 Agent / 模型' })).toBe('model');
    expect(inferCommandCategory({ id: 'cycle-effort', label: '切换思考深度' })).toBe('model');
    expect(inferCommandCategory({ id: 'toggle-mode', label: '切换执行模式' })).toBe('model');
    expect(inferCommandCategory({ id: 'snapshot-time-travel', label: '时间旅行与快照' })).toBe('workspace');
    expect(inferCommandCategory({ id: 'layout-tasks', label: '聊天与任务', detail: '工作台布局' } as CommandActionLike)).toBe('workspace');
    expect(inferCommandCategory({ id: 'setting-model-defaults', label: '模型默认设置' })).toBe('settings');
    expect(inferCommandCategory({ id: 'appearance', label: '切换为深色外观' })).toBe('settings');
    expect(inferCommandCategory({ id: 'btw-side-question', label: '发起旁路问答' })).toBe('task');
    expect(inferCommandCategory({ id: 'tasks', label: '任务管理' })).toBe('task');
  });

  it('resolves static commands and providers with disabledReason protection', () => {
    const onFork = vi.fn();
    const onTheme = vi.fn();
    const onHidden = vi.fn();
    const registry = createCommandRegistry<{ connected: boolean; hasActiveConversation: boolean }>();

    const unregisterStatic = registry.register({
      id: 'fork-active',
      label: '分叉当前对话',
      category: 'conversation',
      keywords: 'fork branch',
      shortcutBadge: 'Mod+Shift+F',
      when: ctx => (ctx.hasActiveConversation ? true : { disabled: true, disabledReason: '请先进入一条对话后再分叉' }),
      onSelect: onFork,
    });

    registry.registerMany([
      {
        id: 'toggle-theme',
        label: '切换深浅色主题',
        category: 'settings',
        keywords: ['theme', 'appearance'],
        onSelect: onTheme,
      },
      {
        id: 'hidden-only',
        label: '仅调试可见',
        category: 'task',
        visible: () => false,
        onSelect: onHidden,
      },
    ]);

    const unregisterProvider = registry.registerProvider({
      id: 'workspace-snapshot',
      provide: ctx => [
        {
          id: 'open-snapshot',
          label: '打开工作区快照',
          category: 'workspace',
          keywords: 'snapshot time travel',
          when: () => (ctx.connected ? true : { disabled: true, disabledReason: '离线时无法加载快照' }),
          onSelect: vi.fn(),
        },
      ],
    });

    const disconnected = registry.resolve({ connected: false, hasActiveConversation: false });
    expect(disconnected.map(item => item.id)).toEqual(['fork-active', 'toggle-theme', 'open-snapshot']);

    const fork = disconnected.find(item => item.id === 'fork-active')!;
    expect(fork.disabled).toBe(true);
    expect(fork.disabledReason).toBe('请先进入一条对话后再分叉');
    fork.onSelect();
    expect(onFork).not.toHaveBeenCalled();

    const snapshot = disconnected.find(item => item.id === 'open-snapshot')!;
    expect(snapshot.disabled).toBe(true);
    expect(snapshot.disabledReason).toBe('离线时无法加载快照');

    const active = registry.resolve({ connected: true, hasActiveConversation: true });
    const enabledFork = active.find(item => item.id === 'fork-active')!;
    expect(enabledFork.disabled).toBe(false);
    expect(enabledFork.disabledReason).toBeUndefined();
    enabledFork.onSelect();
    expect(onFork).toHaveBeenCalledTimes(1);

    unregisterStatic();
    unregisterProvider();
    expect(registry.resolve({ connected: true, hasActiveConversation: true }).map(item => item.id)).toEqual(['toggle-theme']);
  });

  it('supports Chinese, English, typo-tolerant and fuzzy subsequence command matching', () => {
    const sampleActions: CommandActionLike[] = [
      { id: 'fork-conv', label: '分叉当前对话', category: 'conversation', detail: '从当前节点开启分支会话', onSelect: vi.fn() },
      { id: 'model-switch', label: '切换模型与思考深度', category: 'model', shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.modelPicker, onSelect: vi.fn() },
      { id: 'workspace-snapshot', label: '工作区快照与时间旅行', category: 'workspace', detail: '回溯历史变更点', onSelect: vi.fn() },
      { id: 'appearance', label: '切换为深色外观', category: 'settings', onSelect: vi.fn() },
      { id: 'settings', label: '打开应用设置', category: 'settings', shortcutId: 'settings', onSelect: vi.fn() },
      { id: 'setting-hidden', label: '代理设置', category: 'settings', searchOnly: true, onSelect: vi.fn() },
      { id: 'btw-question', label: '发起旁路问答 (/btw)', category: 'task', shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.btwSideQuestion, onSelect: vi.fn() },
    ];

    // Search-only commands stay hidden on empty query and group order follows COMMAND_CATEGORIES.
    const emptyGroups = filterAndGroupCommands(sampleActions, '');
    expect(emptyGroups.map(group => group.label)).toEqual([
      '对话与分叉',
      '模型与模式',
      '工作区与快照',
      '设置与导航',
      '当前任务与旁路',
    ]);
    expect(emptyGroups.flatMap(group => group.commands).some(cmd => cmd.id === 'setting-hidden')).toBe(false);

    // Required keyword & fuzzy hits: /btw, fork, snapshot, time travel, theme, settings
    expect(filterAndGroupCommands(sampleActions, '/btw')[0]?.commands[0]?.id).toBe('btw-question');
    expect(filterAndGroupCommands(sampleActions, '> btw')[0]?.commands[0]?.id).toBe('btw-question');
    expect(filterAndGroupCommands(sampleActions, 'fork')[0]?.commands[0]?.id).toBe('fork-conv');
    expect(filterAndGroupCommands(sampleActions, 'frk')[0]?.commands[0]?.id).toBe('fork-conv');
    expect(filterAndGroupCommands(sampleActions, 'snapshot')[0]?.commands[0]?.id).toBe('workspace-snapshot');
    expect(filterAndGroupCommands(sampleActions, 'time travel')[0]?.commands[0]?.id).toBe('workspace-snapshot');
    expect(filterAndGroupCommands(sampleActions, 'snpsht')[0]?.commands[0]?.id).toBe('workspace-snapshot');
    expect(filterAndGroupCommands(sampleActions, 'theme')[0]?.commands[0]?.id).toBe('appearance');
    expect(filterAndGroupCommands(sampleActions, 'settings')[0]?.commands[0]?.id).toBe('settings');
    expect(filterAndGroupCommands(sampleActions, 'settngs')[0]?.commands[0]?.id).toBe('settings');
    expect(filterAndGroupCommands(sampleActions, '快照')[0]?.commands[0]?.id).toBe('workspace-snapshot');
    expect(filterAndGroupCommands(sampleActions, '旁路')[0]?.commands[0]?.id).toBe('btw-question');
    expect(filterAndGroupCommands(sampleActions, '代理设置')[0]?.commands[0]?.id).toBe('setting-hidden');
  });

  it('preserves shortcut lookups, matcher, and resolved command shortcutCaps', () => {
    expect(SHORTCUTS.length).toBeGreaterThan(10);
    expect(SHORTCUT_GROUPS.length).toBe(3);
    expect(CONTEXT_PANEL_COMMAND).toBe('prismlab:toggle-context-panel');

    setNavigatorPlatform('Win32');
    expect(shortcutLabel('search')).toBe('Ctrl + K');
    expect(matchShortcut(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true }))).toBe('search');
    expect(matchShortcut(new KeyboardEvent('keydown', { key: 'm', ctrlKey: true, shiftKey: true }))).toBe('modelPicker');
    expect(matchShortcut(new KeyboardEvent('keydown', { key: 'e', ctrlKey: true, shiftKey: true }))).toBe('cycleEffort');
    expect(matchShortcut(new KeyboardEvent('keydown', { key: 'a', ctrlKey: true, shiftKey: true }))).toBe('toggleMode');

    const listener = vi.fn();
    window.addEventListener('prismlab:composer-shortcut', listener);
    dispatchComposerShortcut('cycleEffort');
    expect(listener).toHaveBeenCalledTimes(1);
    window.removeEventListener('prismlab:composer-shortcut', listener);

    const resolved = resolveCommandAction({
      id: 'switch-model',
      label: '切换模型',
      shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.modelPicker,
      onSelect: vi.fn(),
    });
    expect(resolved.shortcutCaps).toEqual(['Ctrl', 'Shift', 'M']);
  });
});
