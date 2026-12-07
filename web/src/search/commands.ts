export const CONTEXT_PANEL_COMMAND = 'prismlab:toggle-context-panel';

// One directory supplies the keyboard listener, command palette hints, cheatsheet, and the settings help.
export const SHORTCUTS = [
  { id: 'search', label: '全局搜索', key: 'k', shift: false },
  { id: 'quickOpenFile', label: '快速打开文件', key: 'p', shift: false },
  { id: 'workspaceSearch', label: '全仓文本搜索', key: 'f', shift: true },
  { id: 'settings', label: '打开设置', key: ',', shift: false },
  { id: 'sidebar', label: '切换左侧栏', key: 'b', shift: false },
  { id: 'context', label: '切换右侧栏', key: 'b', shift: true },
  { id: 'studioPaneToggle', label: '切换工作室布局', key: '\\', shift: true },
  { id: 'newConversation', label: '新建独立对话', key: 'o', shift: true },
  { id: 'find', label: '对话内查找', key: 'f', shift: false },
  { id: 'promptHistory', label: '历史提示词', key: 'r', shift: false },
  { id: 'modelPicker', label: '切换 Agent / 模型', key: 'm', shift: true },
  { id: 'cycleEffort', label: '切换思考深度', key: 'e', shift: true },
  { id: 'toggleMode', label: '切换执行模式', key: 'a', shift: true },
  { id: 'shortcutsHelp', label: '快捷键一览', key: '/', shift: false },
  { id: 'zoomIn', label: '放大界面', key: '=', shift: false },
  { id: 'zoomOut', label: '缩小界面', key: '-', shift: false },
  { id: 'zoomReset', label: '重置界面缩放', key: '0', shift: false },
] as const;
export type ShortcutId = typeof SHORTCUTS[number]['id'];
export type ShortcutFormatStyle = 'default' | 'compact';

export type ShortcutGroupId = 'navigation' | 'conversation' | 'workspace';

export type ShortcutEntry = {
  id: string;
  label: string;
  description?: string;
  /** One or more key combinations (e.g. `['Ctrl+/', '?']`), formatted per platform via `formatShortcutKeys`. */
  combos: readonly string[];
  /** Joiner rendered between multiple alternative combos (defaults to `'/'`). */
  comboJoiner?: string;
  /** Subtle context badge indicating where the shortcut applies (e.g. `对话页`, `输入框`, `画板`). */
  context?: string;
  /** Extra keywords for instant filtering in the cheatsheet modal. */
  keywords?: string;
  /** Optional link to a registered `ShortcutId`. */
  shortcutId?: ShortcutId;
};

export type ShortcutGroup = {
  id: ShortcutGroupId;
  title: string;
  description: string;
  items: readonly ShortcutEntry[];
};

export const SHORTCUT_GROUPS: readonly ShortcutGroup[] = [
  {
    id: 'navigation',
    title: '导航与窗口',
    description: '全局搜索、侧栏、对话与缩放控制',
    items: [
      {
        id: 'nav-search',
        label: '全局搜索',
        combos: ['Ctrl+K'],
        keywords: 'command palette search quick open 命令 面板 搜索 快速打开',
        shortcutId: 'search',
      },
      {
        id: 'nav-quick-open-file',
        label: '快速打开文件',
        combos: ['Ctrl+P'],
        context: '项目内',
        keywords: 'quick open file path line 快速 打开 文件 路径 行号',
        shortcutId: 'quickOpenFile',
      },
      {
        id: 'nav-workspace-search',
        label: '全仓文本搜索',
        combos: ['Ctrl+Shift+F'],
        context: '项目内',
        keywords: 'workspace search grep find in files 全仓 全文 文本 搜索 代码',
        shortcutId: 'workspaceSearch',
      },
      {
        id: 'nav-history-step',
        label: '前进 / 后退',
        combos: ['Alt+←', 'Alt+→'],
        keywords: 'back forward history navigate 前进 后退 导航 历史',
      },
      {
        id: 'nav-sidebar',
        label: '切换左侧栏',
        combos: ['Ctrl+B'],
        keywords: 'sidebar directory navigation 左侧栏 侧栏 目录 导航',
        shortcutId: 'sidebar',
      },
      {
        id: 'nav-new-conversation',
        label: '新建独立对话',
        combos: ['Ctrl+Shift+O'],
        context: '项目内',
        keywords: 'new conversation chat thread 新建 对话 会话',
        shortcutId: 'newConversation',
      },
      {
        id: 'nav-settings',
        label: '打开设置',
        combos: ['Ctrl+,'],
        keywords: 'settings preferences config 设置 偏好 配置',
        shortcutId: 'settings',
      },
      {
        id: 'nav-shortcuts-help',
        label: '快捷键一览',
        combos: ['Ctrl+/', '?'],
        comboJoiner: '或',
        keywords: 'shortcuts cheatsheet help keybindings 快捷键 一览 帮助',
        shortcutId: 'shortcutsHelp',
      },
      {
        id: 'nav-zoom-step',
        label: '放大 / 缩小界面',
        description: '80%–150%，每次 10%。',
        combos: ['Ctrl+=', 'Ctrl+−'],
        keywords: 'zoom in out enlarge shrink + - = 放大 缩小 缩放',
        shortcutId: 'zoomIn',
      },
      {
        id: 'nav-zoom-reset',
        label: '重置界面缩放',
        combos: ['Ctrl+0'],
        keywords: 'zoom reset default 100 重置 缩放 默认',
        shortcutId: 'zoomReset',
      },
    ],
  },
  {
    id: 'conversation',
    title: '对话与输入',
    description: '消息编辑、检索、命令触发与时间线滚动',
    items: [
      {
        id: 'chat-send-newline',
        label: '发送消息 / 换行',
        combos: ['Enter', 'Shift+Enter'],
        context: '输入框',
        keywords: 'send submit newline break line 发送 提交 换行 草稿',
      },
      {
        id: 'chat-find',
        label: '对话内查找',
        description: 'F3 / Shift+F3 跳转匹配。',
        combos: ['Ctrl+F', 'F3'],
        context: '对话页',
        keywords: 'find search thread message match next prev 查找 搜索 消息 匹配 Shift+F3',
        shortcutId: 'find',
      },
      {
        id: 'chat-slash',
        label: '斜杠命令与资源',
        combos: ['/'],
        context: '输入框',
        keywords: 'slash command skill mcp resource 斜杠 命令 资源 技能',
      },
      {
        id: 'chat-mention',
        label: '点名成员或引用文件',
        combos: ['@'],
        context: '输入框',
        keywords: 'mention member agent file cite 点名 成员 助手 文件 引用',
      },
      {
        id: 'chat-prompt-history',
        label: '历史提示词',
        combos: ['Ctrl+R'],
        context: '输入框',
        keywords: 'prompt history search recall 历史 提示词 搜索 回填',
        shortcutId: 'promptHistory',
      },
      {
        id: 'chat-model-picker',
        label: '切换 Agent / 模型',
        combos: ['Ctrl+Shift+M'],
        context: '对话页',
        keywords: 'model agent picker switch runtime 模型 助手 选择器 切换',
        shortcutId: 'modelPicker',
      },
      {
        id: 'chat-cycle-effort',
        label: '切换思考深度',
        combos: ['Ctrl+Shift+E'],
        context: '对话页',
        keywords: 'effort thinking reasoning depth cycle 思考 深度 推理 档位 切换',
        shortcutId: 'cycleEffort',
      },
      {
        id: 'chat-toggle-mode',
        label: '切换执行模式',
        description: '自动推进 ↔ 精细控制。',
        combos: ['Ctrl+Shift+A'],
        context: '对话页',
        keywords: 'mode automatic fine execution permission 模式 自动 精细 执行 切换',
        shortcutId: 'toggleMode',
      },
      {
        id: 'chat-history',
        label: '输入历史 / 菜单导航',
        description: '历史输入或菜单候选。',
        combos: ['↑', '↓'],
        context: '输入框',
        keywords: 'prompt history previous next arrow up down 历史 输入 候选 上下',
      },
      {
        id: 'chat-turn-step',
        label: '上下轮次跳转',
        combos: ['Alt+↑', 'Alt+↓'],
        context: '对话页',
        keywords: 'turn step previous next user message 上下 轮次 跳转 时间轴',
      },
      {
        id: 'chat-page-scroll',
        label: '翻页滚动对话',
        description: '输入框聚焦时翻页。',
        combos: ['PageUp', 'PageDown'],
        context: '对话页',
        keywords: 'page scroll timeline pgup pgdn 翻页 滚动 时间线',
      },
      {
        id: 'chat-cancel',
        label: '取消菜单 / 退出当前层',
        combos: ['Esc'],
        keywords: 'stop cancel close escape dismiss 停止 取消 关闭 退出',
      },
    ],
  },
  {
    id: 'workspace',
    title: '协作与右侧工作室',
    description: '右侧工作区布局、权限审批与画板快捷工具',
    items: [
      {
        id: 'ws-context-panel',
        label: '切换右侧栏',
        combos: ['Ctrl+Shift+B'],
        context: '对话页',
        keywords: 'right panel context sidebar drawer 右栏 侧栏 面板 协作',
        shortcutId: 'context',
      },
      {
        id: 'ws-studio-pane',
        label: '切换工作室布局',
        combos: ['Ctrl+Shift+\\'],
        context: '对话页',
        keywords: 'studio split pane layout mode 工作室 分屏 宽屏 布局',
        shortcutId: 'studioPaneToggle',
      },
      {
        id: 'ws-quick-approval',
        label: '快速批准 / 拒绝权限',
        description: '输入框外按 Y 允许、N 拒绝。',
        combos: ['Y', 'N'],
        context: '审批',
        keywords: 'approve allow deny reject permission 审批 批准 允许 拒绝 权限',
      },
      {
        id: 'ws-drawio-tools',
        label: '选择 / 平移 / 连线工具',
        combos: ['V', 'H', 'C'],
        context: '画板',
        keywords: 'drawio diagram canvas select pan connect tool 画板 图表 选择 平移 连线 工具',
      },
      {
        id: 'ws-drawio-undo',
        label: '画板撤销 / 重做',
        combos: ['Ctrl+Z', 'Ctrl+Shift+Z'],
        context: '画板',
        keywords: 'drawio diagram undo redo 撤销 重做 画板',
      },
      {
        id: 'ws-drawio-view',
        label: '适应画布 / 空格平移',
        combos: ['0', 'Space'],
        context: '画板',
        keywords: 'drawio diagram fit view zoom space pan 适应 画布 缩放 空格 平移',
      },
    ],
  },
] as const;

export function isMac(): boolean {
  if (typeof navigator === 'undefined') return false;
  const platform = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform ?? navigator.platform ?? '';
  return /Mac|iPhone|iPad|iPod/i.test(platform);
}

export function isPrimaryModifier(event: Pick<KeyboardEvent, 'metaKey' | 'ctrlKey'>): boolean {
  return isMac() ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
}

const MAC_MODIFIER_ORDER: Record<string, number> = { '⌃': 0, '⌥': 1, '⇧': 2, '⌘': 3 };
const OTHER_MODIFIER_ORDER: Record<string, number> = { Ctrl: 0, Alt: 1, Shift: 2 };

function splitShortcutTokens(keys: string): string[] {
  const trimmed = keys.trim();
  if (!trimmed) return [];
  if (trimmed === '+') return ['+'];
  if (!trimmed.includes('+') && !/\s/.test(trimmed) && /[⌃⌥⇧⌘]/.test(trimmed)) {
    const tokens: string[] = [];
    let index = 0;
    while (index < trimmed.length && '⌃⌥⇧⌘'.includes(trimmed[index])) {
      tokens.push(trimmed[index]);
      index += 1;
    }
    if (index < trimmed.length) tokens.push(trimmed.slice(index));
    return tokens;
  }
  const tokens: string[] = [];
  let current = '';
  for (let index = 0; index < trimmed.length; index++) {
    const char = trimmed[index];
    if (char === '+') {
      const part = current.trim();
      if (part) {
        tokens.push(part);
        current = '';
      } else {
        // Keep literal '+' keycap when represented as "Ctrl++" or "Ctrl + +".
        current += char;
      }
    } else {
      current += char;
    }
  }
  const tail = current.trim();
  if (tail) tokens.push(tail);
  return tokens;
}

function normalizeShortcutToken(token: string, mac: boolean): string {
  const lower = token.toLocaleLowerCase();
  if (lower === 'mod' || lower === 'ctrl' || lower === 'cmd' || lower === 'command' || lower === 'meta' || token === '⌘') {
    return mac ? '⌘' : 'Ctrl';
  }
  if (lower === 'control' || token === '⌃') return mac ? '⌃' : 'Ctrl';
  if (lower === 'shift' || token === '⇧') return mac ? '⇧' : 'Shift';
  if (lower === 'alt' || lower === 'option' || lower === 'opt' || token === '⌥') return mac ? '⌥' : 'Alt';
  if (lower === 'escape' || lower === 'esc') return 'Esc';
  if (lower === 'enter' || lower === 'return' || token === '↵' || token === '↩') return 'Enter';
  if (lower === 'arrowup' || lower === 'up') return '↑';
  if (lower === 'arrowdown' || lower === 'down') return '↓';
  if (lower === 'arrowleft' || lower === 'left') return '←';
  if (lower === 'arrowright' || lower === 'right') return '→';
  if (lower === 'space' || lower === 'spacebar') return 'Space';
  if (lower === 'pageup' || lower === 'pgup') return 'PageUp';
  if (lower === 'pagedown' || lower === 'pgdn') return 'PageDown';
  if (token.length === 1 && /[a-z]/.test(token)) return token.toUpperCase();
  return token;
}

/**
 * Split a shortcut string (e.g. `"Ctrl+Shift+O"`, `"Mod+Shift+M"`, `"Ctrl+/"`, `"?"`) into platform-aware individual
 * keycap labels (`⌘` / `⇧` / `⌥` on macOS, `Ctrl` / `Shift` / `Alt` on Windows/Linux) for `<kbd>` rendering.
 */
export function formatShortcutKeys(keys: string): string[] {
  const mac = isMac();
  const order = mac ? MAC_MODIFIER_ORDER : OTHER_MODIFIER_ORDER;
  const modifiers: string[] = [];
  const primary: string[] = [];
  for (const raw of splitShortcutTokens(keys)) {
    const label = normalizeShortcutToken(raw, mac);
    if (Object.prototype.hasOwnProperty.call(order, label)) {
      if (!modifiers.includes(label)) modifiers.push(label);
    } else {
      primary.push(label);
    }
  }
  modifiers.sort((left, right) => order[left] - order[right]);
  return [...modifiers, ...primary];
}

export function formatShortcutCombo(keys: string, style: ShortcutFormatStyle = 'default'): string {
  const caps = formatShortcutKeys(keys);
  if (!caps.length) return '';
  if (isMac()) return caps.join('');
  return style === 'compact' ? caps.join('+') : caps.join(' + ');
}

export function formatShortcut(id: ShortcutId, style: ShortcutFormatStyle = 'default'): string {
  const shortcut = SHORTCUTS.find(item => item.id === id)!;
  if (isMac()) {
    const macKey = shortcut.id === 'zoomIn' ? '+' : shortcut.key.toUpperCase();
    return `${shortcut.shift ? '⇧' : ''}⌘${macKey}`;
  }
  const key = shortcut.key.toUpperCase();
  return style === 'compact'
    ? `Ctrl${shortcut.shift ? '+Shift' : ''}+${key}`
    : `Ctrl${shortcut.shift ? ' + Shift' : ''} + ${key}`;
}

export function shortcutLabel(id: ShortcutId): string {
  return formatShortcut(id, 'default');
}

export function shortcutSearchText(id: ShortcutId): string {
  const shortcut = SHORTCUTS.find(item => item.id === id)!;
  const key = shortcut.key.toLocaleLowerCase();
  const upper = shortcut.key.toUpperCase();
  const shift = shortcut.shift;
  const extras = shortcut.id === 'zoomIn'
    ? ['⌘+', '⌘ +', 'cmd +', 'ctrl++', 'ctrl+=', 'zoom in plus equal']
    : shortcut.id === 'zoomOut'
      ? ['⌘-', 'cmd -', 'ctrl+-', 'ctrl+−', 'zoom out minus']
      : shortcut.id === 'zoomReset'
        ? ['⌘0', 'cmd 0', 'ctrl+0', 'zoom reset']
        : shortcut.id === 'shortcutsHelp'
          ? ['⌘/', '⌘ /', 'cmd /', 'ctrl+/', '?', 'help shortcuts cheatsheet 快捷键 一览 帮助']
          : shortcut.id === 'studioPaneToggle'
            ? ['⇧⌘\\', 'shift cmd \\', 'ctrl+shift+\\', 'studio split pane 工作室 分屏 布局']
            : shortcut.id === 'quickOpenFile'
              ? ['⌘p', 'cmd p', 'ctrl+p', 'quick open file 快速 打开 文件']
              : shortcut.id === 'workspaceSearch'
                ? ['⇧⌘f', 'shift cmd f', 'ctrl+shift+f', 'find in files grep 全仓 文本 搜索']
                : shortcut.id === 'promptHistory'
                  ? ['⌘r', 'cmd r', 'ctrl+r', 'prompt history 历史 提示词']
                  : shortcut.id === 'modelPicker'
                    ? ['⇧⌘m', 'shift cmd m', 'ctrl+shift+m', 'mod+shift+m model agent picker 切换 模型 助手']
                    : shortcut.id === 'cycleEffort'
                      ? ['⇧⌘e', 'shift cmd e', 'ctrl+shift+e', 'mod+shift+e effort thinking reasoning 切换 思考 深度']
                      : shortcut.id === 'toggleMode'
                        ? ['⇧⌘a', 'shift cmd a', 'ctrl+shift+a', 'mod+shift+a mode automatic fine 切换 执行 模式 自动 精细']
                        : [];
  return [
    formatShortcut(id, 'default'),
    formatShortcut(id, 'compact'),
    `${shift ? '⇧' : ''}⌘${upper}`,
    `${shift ? '⇧ ' : ''}⌘ ${upper}`,
    `${shift ? 'shift ' : ''}cmd ${key}`,
    `${shift ? 'shift ' : ''}command ${key}`,
    `ctrl ${shift ? 'shift ' : ''}${key}`,
    `ctrl+${shift ? 'shift+' : ''}${key}`,
    `meta ${shift ? 'shift ' : ''}${key}`,
    ...extras,
  ].join(' ');
}

export function matchShortcut(event: KeyboardEvent): ShortcutId | undefined {
  if (event.altKey || event.repeat || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
  if (!isPrimaryModifier(event)) return;
  const lower = event.key.toLocaleLowerCase();
  if (lower === '+' || (lower === '=' && !event.shiftKey)) return 'zoomIn';
  if (lower === '-' && !event.shiftKey) return 'zoomOut';
  if (lower === '0' && !event.shiftKey) return 'zoomReset';
  if (event.shiftKey && (event.code === 'Backslash' || lower === '\\' || lower === '|')) return 'studioPaneToggle';
  if (!event.shiftKey && (lower === '/' || event.code === 'Slash')) return 'shortcutsHelp';
  const matched = SHORTCUTS.find(item => item.key === lower && item.shift === event.shiftKey)?.id;
  return matched === 'promptHistory' ? undefined : matched;
}

export function toggleContextPanel() { window.dispatchEvent(new Event(CONTEXT_PANEL_COMMAND)); }

export type ComposerShortcutAction = 'modelPicker' | 'cycleEffort' | 'toggleMode';
export type ComposerShortcutDetail = { action: ComposerShortcutAction };
export const COMPOSER_SHORTCUT_EVENT = 'prismlab:composer-shortcut';

export function dispatchComposerShortcut(action: ComposerShortcutAction): void {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new CustomEvent<ComposerShortcutDetail>(COMPOSER_SHORTCUT_EVENT, { detail: { action } }));
}

export type CommandCategoryId =
  | 'conversation'
  | 'model'
  | 'workspace'
  | 'settings'
  | 'task';

export type CommandCategoryMeta = {
  readonly id: CommandCategoryId;
  readonly label: string;
  readonly order: number;
  readonly keywords: string;
};

export const COMMAND_CATEGORIES: readonly CommandCategoryMeta[] = [
  {
    id: 'conversation',
    label: '对话与分叉',
    order: 0,
    keywords: 'conversation chat thread fork branch new 对话 会话 分叉 分支 新建',
  },
  {
    id: 'model',
    label: '模型与模式',
    order: 1,
    keywords: 'model agent runtime effort thinking reasoning mode automatic fine 模型 助手 思考 深度 模式 自动 精细',
  },
  {
    id: 'workspace',
    label: '工作区与快照',
    order: 2,
    keywords: 'workspace file snapshot time travel checkpoint restore git diagram browser layout 工作区 文件 快照 时间旅行 检查点 恢复 布局',
  },
  {
    id: 'settings',
    label: '设置与导航',
    order: 3,
    keywords: 'settings preferences theme appearance dark light navigation history zoom shortcuts 设置 偏好 主题 外观 导航 缩放',
  },
  {
    id: 'task',
    label: '当前任务与旁路',
    order: 4,
    keywords: 'task todo plan monitor usage session btw side question /btw 任务 计划 监控 用量 旁路 旁问 支线',
  },
] as const;

const CATEGORY_META_BY_ID = new Map<CommandCategoryId, CommandCategoryMeta>(
  COMMAND_CATEGORIES.map(category => [category.id, category]),
);

export function getCommandCategoryMeta(id: CommandCategoryId): CommandCategoryMeta {
  return CATEGORY_META_BY_ID.get(id) ?? COMMAND_CATEGORIES[3];
}

export const HIGH_FREQUENCY_SHORTCUTS = {
  modelPicker: 'Mod+Shift+M',
  cycleEffort: 'Mod+Shift+E',
  toggleMode: 'Mod+Shift+A',
  btwSideQuestion: 'Mod+Alt+Enter',
  commandPalette: 'Mod+K',
} as const;

export type CommandAvailability =
  | boolean
  | {
      readonly disabled: boolean;
      readonly disabledReason?: string;
    };

export type CommandActionLike<TIcon = unknown> = {
  id: string;
  label: string;
  category?: CommandCategoryId;
  detail?: string;
  keywords?: string | readonly string[];
  shortcut?: string;
  shortcutBadge?: string;
  shortcutId?: ShortcutId;
  searchOnly?: boolean;
  icon?: TIcon;
  disabled?: boolean;
  disabledReason?: string;
  onSelect: () => void | Promise<void>;
};

export type CommandDefinition<TContext = void, TIcon = unknown> = {
  id: string;
  label: string;
  category: CommandCategoryId;
  detail?: string;
  keywords?: string | readonly string[];
  shortcut?: string;
  shortcutBadge?: string;
  shortcutId?: ShortcutId;
  searchOnly?: boolean;
  icon?: TIcon;
  disabled?: boolean;
  disabledReason?: string;
  visible?: (context: TContext) => boolean;
  when?: (context: TContext) => CommandAvailability;
  onSelect: (context: TContext) => void | Promise<void>;
};

export type CommandProvider<TContext = void, TIcon = unknown> = {
  id: string;
  provide: (context: TContext) => readonly CommandDefinition<TContext, TIcon>[];
};

export type ResolvedCommand<TIcon = unknown> = CommandActionLike<TIcon> & {
  category: CommandCategoryId;
  categoryLabel: string;
  shortcutSpec?: string;
  shortcutCaps: readonly string[];
  searchKeywords: string;
};

export type CommandRegistry<TContext = void, TIcon = unknown> = {
  register: (command: CommandDefinition<TContext, TIcon>) => () => void;
  registerMany: (commands: readonly CommandDefinition<TContext, TIcon>[]) => () => void;
  registerProvider: (provider: CommandProvider<TContext, TIcon>) => () => void;
  resolve: (context: TContext) => ResolvedCommand<TIcon>[];
};

const COMMAND_ALIAS_RULES: readonly { pattern: RegExp; aliases: string }[] = [
  { pattern: /btw|side[-_]?question|旁路|旁问/i, aliases: '/btw btw side question ask 旁路 旁问 支线 提问 mod+alt+enter' },
  { pattern: /fork|branch|分叉/i, aliases: 'fork branch split conversation 对话 分叉 分支 复制会话' },
  { pattern: /snapshot|time[-_]?travel|checkpoint|快照|时间旅行/i, aliases: 'snapshot time travel timetravel checkpoint rollback restore 快照 时间旅行 回溯 检查点 恢复' },
  { pattern: /appearance|theme|外观|主题/i, aliases: 'theme appearance dark light color preset 主题 外观 深色 浅色 配色' },
  { pattern: /setting|preference|设置|偏好/i, aliases: 'settings preferences config options 设置 偏好 配置' },
  { pattern: /model|agent|模型|助手/i, aliases: 'model agent runtime picker switch 模型 助手 选择器 切换 mod+shift+m' },
  { pattern: /effort|thinking|reasoning|思考|深度/i, aliases: 'effort thinking reasoning depth 思考 深度 推理 档位 mod+shift+e' },
  { pattern: /mode|automatic|fine|模式|自动|精细/i, aliases: 'mode automatic fine permission 模式 自动 精细 切换 mod+shift+a' },
  { pattern: /git|diff|commit|变更/i, aliases: 'git status diff log commit branch 变更 差异 提交 分支' },
  { pattern: /resource|skill|mcp|资源/i, aliases: 'resources skills mcp prompts snippets 资源 技能 工具 提示词' },
  { pattern: /task|plan|monitor|usage|session|任务|监控|用量/i, aliases: 'tasks plan monitor usage token sessions 任务 计划 监控 用量 会话' },
];

export function joinCommandKeywords(keywords?: string | readonly string[]): string {
  if (!keywords) return '';
  return Array.isArray(keywords) ? keywords.join(' ') : String(keywords);
}

export function inferCommandCategory(action: Pick<CommandActionLike, 'id' | 'label' | 'keywords' | 'category'>): CommandCategoryId {
  if (action.category && CATEGORY_META_BY_ID.has(action.category)) {
    return action.category;
  }
  const id = action.id;
  if (
    id === 'settings'
    || id.startsWith('setting-')
    || id === 'appearance'
    || id === 'shortcuts-help'
    || id === 'diagnostics'
    || id === 'sidebar'
    || id === 'toggle-pin'
    || id === 'toggle-status-bar'
    || id.startsWith('nav-')
    || id.startsWith('zoom-')
  ) {
    return 'settings';
  }
  if (id === 'chat' || id.startsWith('recent-') || id.startsWith('fork-') || id === 'new-conversation' || id === 'new-scratch-conversation') {
    return 'conversation';
  }
  if (id.startsWith('layout-') || id === 'quick-open-file' || id === 'workspace-search' || id === 'open-git' || id === 'open-diagrams' || id === 'open-browser' || id === 'reveal-workspace' || id === 'open-terminal' || id === 'context' || id === 'resources') {
    return 'workspace';
  }
  if (id === 'tasks' || id === 'plans' || id === 'monitor' || id === 'usage' || id === 'sessions' || id.startsWith('btw')) {
    return 'task';
  }
  const source = `${id} ${action.label} ${joinCommandKeywords(action.keywords)}`;
  if (/(conversation|fork|branch|thread|new-scratch|new-chat|分叉|新建独立对话|返回当前对话)/i.test(source)) {
    return 'conversation';
  }
  if (/(^|[^a-z])(model-picker|switch-model|cycle-effort|toggle-mode|switch-mode|model|effort|reasoning|模型|思考深度|执行模式)/i.test(source)) {
    return 'model';
  }
  if (/(snapshot|time[-_]?travel|timetravel|checkpoint|worktree|quick-open|workspace-search|open-git|open-diagrams|open-browser|reveal-workspace|open-terminal|resources|快照|时间旅行|工作区)/i.test(source)) {
    return 'workspace';
  }
  if (/(^|[^a-z])(tasks|plans|monitor|usage|sessions|btw|side-question|task-|旁路|旁问|任务管理|模板与计划|监控工作台|用量统计|Lab 会话)/i.test(source)) {
    return 'task';
  }
  return 'settings';
}

function enrichedAliases(action: Pick<CommandActionLike, 'id' | 'label' | 'detail' | 'keywords' | 'shortcut' | 'shortcutBadge' | 'shortcutId'>): string {
  const base = `${action.id} ${action.label} ${action.detail ?? ''} ${joinCommandKeywords(action.keywords)}`;
  const extra: string[] = [];
  for (const rule of COMMAND_ALIAS_RULES) {
    if (rule.pattern.test(base)) extra.push(rule.aliases);
  }
  if (action.shortcutId) {
    extra.push(shortcutSearchText(action.shortcutId));
  }
  const rawBadge = action.shortcutBadge ?? action.shortcut;
  if (rawBadge) {
    const matched = SHORTCUTS.find(item =>
      shortcutLabel(item.id) === rawBadge
      || formatShortcut(item.id, 'compact') === rawBadge
      || formatShortcutCombo(rawBadge, 'compact') === formatShortcut(item.id, 'compact'));
    if (matched) extra.push(shortcutSearchText(matched.id));
    extra.push(rawBadge, formatShortcutKeys(rawBadge).join('+'), formatShortcutKeys(rawBadge).join(' '));
  }
  return extra.join(' ');
}

export function resolveCommandAction<TIcon = unknown>(action: CommandActionLike<TIcon>): ResolvedCommand<TIcon> {
  const category = inferCommandCategory(action);
  const categoryMeta = getCommandCategoryMeta(category);
  const shortcutSpec = action.shortcutBadge
    ?? action.shortcut
    ?? (action.shortcutId ? formatShortcut(action.shortcutId, 'compact') : undefined);
  const shortcutCaps = shortcutSpec ? formatShortcutKeys(shortcutSpec) : [];
  const rawKeywords = joinCommandKeywords(action.keywords);
  const aliases = enrichedAliases(action);
  return {
    ...action,
    category,
    categoryLabel: categoryMeta.label,
    shortcutSpec,
    shortcutCaps,
    searchKeywords: [rawKeywords, aliases].filter(Boolean).join(' '),
  };
}

export function createCommandRegistry<TContext = void, TIcon = unknown>(): CommandRegistry<TContext, TIcon> {
  const staticCommands: CommandDefinition<TContext, TIcon>[] = [];
  const providers: CommandProvider<TContext, TIcon>[] = [];

  return {
    register(command) {
      staticCommands.push(command);
      return () => {
        const index = staticCommands.indexOf(command);
        if (index >= 0) staticCommands.splice(index, 1);
      };
    },
    registerMany(commands) {
      for (const command of commands) staticCommands.push(command);
      return () => {
        for (const command of commands) {
          const index = staticCommands.indexOf(command);
          if (index >= 0) staticCommands.splice(index, 1);
        }
      };
    },
    registerProvider(provider) {
      providers.push(provider);
      return () => {
        const index = providers.indexOf(provider);
        if (index >= 0) providers.splice(index, 1);
      };
    },
    resolve(context) {
      const merged = new Map<string, ResolvedCommand<TIcon>>();
      const allDefs = [
        ...staticCommands,
        ...providers.flatMap(provider => provider.provide(context)),
      ];
      for (const def of allDefs) {
        if (def.visible && !def.visible(context)) continue;
        const availability = def.when ? def.when(context) : true;
        const disabledFromWhen = typeof availability === 'boolean' ? !availability : availability.disabled;
        const disabledReasonFromWhen = typeof availability === 'object' ? availability.disabledReason : undefined;
        const disabled = Boolean(def.disabled || disabledFromWhen);
        const disabledReason = disabled ? (disabledReasonFromWhen ?? def.disabledReason) : undefined;
        merged.set(def.id, resolveCommandAction({
          id: def.id,
          label: def.label,
          category: def.category,
          detail: def.detail,
          keywords: def.keywords,
          shortcut: def.shortcut,
          shortcutBadge: def.shortcutBadge,
          shortcutId: def.shortcutId,
          searchOnly: def.searchOnly,
          icon: def.icon,
          disabled,
          disabledReason,
          onSelect: () => {
            if (disabled) return;
            return def.onSelect(context);
          },
        }));
      }
      return [...merged.values()];
    },
  };
}

function withinOneEdit(left: string, right: string): boolean {
  if (Math.abs(left.length - right.length) > 1) return false;
  let index = 0;
  while (index < left.length && index < right.length && left[index] === right[index]) index += 1;
  const restLeft = left.slice(index);
  const restRight = right.slice(index);
  return (
    (restLeft.length > 1 && restLeft[0] === restRight[1] && restLeft[1] === restRight[0] && restLeft.slice(2) === restRight.slice(2))
    || restLeft.slice(1) === restRight.slice(1)
    || restLeft.slice(1) === restRight
    || restLeft === restRight.slice(1)
  );
}

function boundedSubsequenceScore(field: string, token: string): number {
  if (token.length < 2) return 0;
  const firstChar = token[0];
  let bestSpan = Number.POSITIVE_INFINITY;
  for (let start = field.indexOf(firstChar); start !== -1; start = field.indexOf(firstChar, start + 1)) {
    const prev = start > 0 ? field[start - 1] : '';
    const atBoundary = start === 0 || /[\s/_.:+-]/.test(prev) || /[\u4e00-\u9fff]/.test(firstChar);
    if (!atBoundary) continue;
    let cursor = start + 1;
    let matched = true;
    for (let pos = 1; pos < token.length; pos += 1) {
      const nextIndex = field.indexOf(token[pos], cursor);
      if (nextIndex === -1) {
        matched = false;
        break;
      }
      cursor = nextIndex + 1;
    }
    if (matched) {
      const span = cursor - start;
      if (span <= token.length * 4 && span < bestSpan) bestSpan = span;
    }
  }
  if (!Number.isFinite(bestSpan)) return 0;
  const density = token.length / bestSpan;
  return 160 + Math.round(density * 80);
}

function scoreFieldToken(field: string, token: string, weight: number): number {
  if (!field || !token) return 0;
  if (field === token) return Math.round(1000 * weight);
  const words = field.split(/[\s/_.:+-]+/).filter(Boolean);
  if (words.some(word => word === token)) return Math.round(860 * weight);
  if (words.some(word => word.startsWith(token))) return Math.round(740 * weight);
  const substringIndex = field.indexOf(token);
  if (substringIndex !== -1) {
    return Math.round((substringIndex === 0 ? 780 : 600) * weight);
  }
  if (token.length >= 4 && /^[a-z0-9]+$/i.test(token)) {
    for (const word of words) {
      if (word.length >= 3 && word[0] === token[0] && withinOneEdit(token, word.slice(0, Math.min(word.length, token.length + 1)))) {
        return Math.round(360 * weight);
      }
    }
  }
  const subseq = boundedSubsequenceScore(field, token);
  return subseq > 0 ? Math.round(subseq * weight) : 0;
}

export function normalizeCommandQuery(rawQuery: string): string {
  return rawQuery.replace(/^>\s*/, '').trim().toLocaleLowerCase();
}

export function scoreCommandMatch(command: ResolvedCommand<unknown>, normalizedQuery: string): number {
  if (!normalizedQuery) return command.disabled ? 0.5 : 1;
  const tokens = normalizedQuery.split(/\s+/).filter(Boolean);
  if (!tokens.length) return 1;

  const id = command.id.toLocaleLowerCase();
  const label = command.label.toLocaleLowerCase();
  const detail = (command.detail ?? '').toLocaleLowerCase();
  const keywords = command.searchKeywords.toLocaleLowerCase();
  const categoryLabel = command.categoryLabel.toLocaleLowerCase();

  let total = 0;
  for (const rawToken of tokens) {
    const token = rawToken.length > 1 && rawToken.startsWith('/') ? rawToken.slice(1) : rawToken;
    const labelScore = scoreFieldToken(label, rawToken, 1.4) || (token !== rawToken ? scoreFieldToken(label, token, 1.35) : 0);
    const idScore = scoreFieldToken(id, rawToken, 1.15) || (token !== rawToken ? scoreFieldToken(id, token, 1.1) : 0);
    const detailScore = scoreFieldToken(detail, rawToken, 0.9) || (token !== rawToken ? scoreFieldToken(detail, token, 0.85) : 0);
    const keywordScore = scoreFieldToken(keywords, rawToken, 0.85) || (token !== rawToken ? scoreFieldToken(keywords, token, 0.8) : 0);
    const categoryScore = scoreFieldToken(categoryLabel, rawToken, 0.35);
    const best = Math.max(labelScore, idScore, detailScore, keywordScore, categoryScore);
    if (best === 0) return 0;
    total += best;
  }

  // Boost exact phrase matches across label or keywords so "time travel" beats scattered token hits.
  if (tokens.length > 1) {
    if (label.includes(normalizedQuery)) total += 350;
    else if (keywords.includes(normalizedQuery)) total += 200;
  }
  return total;
}

export type CategorizedCommandGroup<TIcon = unknown> = {
  category: CommandCategoryId;
  label: string;
  order: number;
  bestScore: number;
  commands: ResolvedCommand<TIcon>[];
};

export function filterAndGroupCommands<TIcon = unknown>(
  actions: readonly CommandActionLike<TIcon>[],
  rawQuery: string,
): CategorizedCommandGroup<TIcon>[] {
  const needle = normalizeCommandQuery(rawQuery);
  const buckets = new Map<CommandCategoryId, { bestScore: number; items: { command: ResolvedCommand<TIcon>; score: number; index: number }[] }>();

  actions.forEach((action, index) => {
    if (action.searchOnly && !needle.length) return;
    const resolved = resolveCommandAction(action);
    const score = scoreCommandMatch(resolved, needle);
    if (needle.length > 0 && score <= 0) return;

    const existing = buckets.get(resolved.category);
    if (existing) {
      existing.bestScore = Math.max(existing.bestScore, score);
      existing.items.push({ command: resolved, score, index });
    } else {
      buckets.set(resolved.category, {
        bestScore: score,
        items: [{ command: resolved, score, index }],
      });
    }
  });

  const groups: CategorizedCommandGroup<TIcon>[] = [];
  for (const [category, bucket] of buckets) {
    const meta = getCommandCategoryMeta(category);
    const sorted = needle.length > 0
      ? [...bucket.items].sort((left, right) => right.score - left.score || left.index - right.index)
      : bucket.items;
    groups.push({
      category,
      label: meta.label,
      order: meta.order,
      bestScore: bucket.bestScore,
      commands: sorted.map(entry => entry.command),
    });
  }

  return needle.length > 0
    ? groups.sort((left, right) => right.bestScore - left.bestScore || left.order - right.order)
    : groups.sort((left, right) => left.order - right.order);
}
