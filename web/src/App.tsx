import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Activity, ArrowLeft, ArrowRight, BarChart3, BookOpen, CircleHelp, ClipboardList, Clock3, Columns2, Download, FileSearch, FileUp, FolderOpen, GitBranch, Globe, History, Keyboard, Layers3, Library, Maximize2, Menu, MessageSquare, Moon, Palette, PanelLeft, PanelLeftClose, PanelLeftOpen, PanelRight, Pin, Plus, RefreshCw, RotateCcw, Search, Settings, Shapes, SlidersHorizontal, Sparkles, Sun, Terminal, Users, X, ZoomIn, ZoomOut, type LucideIcon } from 'lucide-react';
import { ApiClient, ApiError, asApiError, newId, readToken, saveToken } from './api';
import type { WorkbenchView } from './TaskWorkbench';
import { Button, Field, IconButton, Modal, ModalFooter, Prism, TextButton, ToastHost, publishToast, type ToastHistoryItem } from './ui';
import type { ProjectEntryRequest } from './chat/ProjectEntry';
import ProjectChat from './chat/ProjectChat';
import { PageActionsTarget } from './shell/PageActions';
import IntegratedTitlebar from './shell/IntegratedTitlebar';
import type { SessionTabItem, SessionTabStatus, SessionTabStripProps } from './shell/SessionTabStrip';
import { displayPath } from './chat/labels';
import { useCommand, useLatest } from './chat/useCommand';
import { useDirectoryPicker } from './chat/useDirectoryPicker';
import { useDrawer } from './useDrawer';
import { useBoundaryResize } from './ui/useBoundaryResize';
import { LabLifecycleScope, LabRetainedNotice } from './LabLifecycle';
import { useLabActivity, useLabNavigationBlocked, useLabWork } from './labActivity';
import { ConnectForm, ConnectionScreen, useLaunchConnection, type Connection } from './shell/Connection';
import { CHANNEL_SETTINGS, useNavigationRequests } from './shell/Navigation';
import { AgentConfigApi } from './settings/api';
import { useConfigurationReturn } from './shell/useConfigurationReturn';
import type { ConversationSummary, Message, Project, ProjectCreateResult, ProjectDirectoryInput, ProjectSnapshot, ResolvedConversationRef } from './chat/types';
import { exportConversationMarkdown, type SimpleTranscriptTurn } from './chat/exportTranscript';
import {
  PRISMLAB_CONVERSATION_REF_MIME,
  conversationRefFromSummary,
  formatShortConversationId,
  normalizeConversationId,
  serializeConversationClipboardRef,
  stripReferencedConversationsBlock,
  type ConversationRefCandidate,
} from './chat/conversationRefs';
import type { NewConversationHandoffPayload } from './chat/sendAndNewConversation';
import { buildForkDraftQuote, formatForkSourceLabel, sanitizeForkSourceMessageId, type ConversationForkRequest } from './chat/lineage';
import { conversationKey } from './conversations/presentation';
import type { MonitorAttention, MonitorFilter } from './monitor/MonitorWorkspace';
import type { ResourceSelection } from './resources/types';
import { insertResourceDraft } from './chat/resourceDraft';
import { ComposerQueueWork } from './chat/useComposerQueue';
import { QuestionDraftWork } from './chat/useQuestionDrafts';
import { ApprovalDraftWork } from './chat/useApprovalDraft';
import { RunDraftWork } from './chat/useRunDrafts';
import { MaterialCommentsDraftWork } from './materials/MaterialCommentsDrafts';
import CommandNotice from './chat/CommandNotice';
import type { MaterialRef } from './materials/types';
import { materialReadingKey, type MaterialReadingState } from './materials/reading';
import { useAppearance, type Appearance } from './shell/useAppearance';
import WorkspaceTreeSidebar, {
  readLastActiveTarget,
  saveLastActiveTarget,
  type ConversationFlagsPatch,
  type SidebarRoute,
  type SidebarUtilityRoute,
} from './shell/WorkspaceTreeSidebar';
import { ZoomOverlay } from './shell/ZoomOverlay';
import DesktopStatusBar from './shell/DesktopStatusBar';
import { publishStatusBarMetrics, type GitStatusSnapshot } from './shell/statusBarContext';
import { DESKTOP_DROP_FILES, DESKTOP_DROP_FOLDER, DESKTOP_DROP_HOVER, installDesktopDrop, type DesktopDropFilesResult, type DesktopDropFolder, type DesktopDropHover } from './shell/desktopDrop';
import { DraftReferencesWork, useDraftReferences } from './evidence/useDraftReferences';
import { projectAttentionCount } from './progress/presentation';
import { ComposerDraftWork, updateComposerDraft } from './drafts/ComposerDrafts';
import { useDraftConnection } from './drafts/store';
import CommandPalette, { loadStoredRecentFiles, type PaletteAction, type PaletteRecentItem, type SearchKind } from './search/CommandPalette';
import { ShortcutCheatsheet, useShortcutCheatsheetKey } from './search/ShortcutCheatsheet';
import { downloadProjectDiagnostics } from './search/diagnostics';
import type { ProjectSearchItem, ProjectSearchNavigation } from './search/types';
import ProjectRelocation from './projects/ProjectRelocation';
import type { ProjectRelocationState, ProjectRelocationView } from './projects/types';
import { SETTINGS_CATALOG, SETTING_TAB_LABELS, type SettingsLocation } from './settings/catalog';
import { RUNTIME, fileManagerLabel } from './settings/labels';
import type { ConfigRuntime } from './settings/types';
import { UI_ZOOM_STEP, resetUiZoom, stepUiZoom, updateAppPreferences, useAppPreferences, useDesktopShellCapabilities, useIsDesktopShell, type AppPreferences, type DesktopShellCapabilities, type ThemePreference, type ThemePreset } from './settings/preferences';
import { AutomationsApi } from './automations/api';
import { TeamPresetsApi } from './teams/api';
import { setRuntimeConnection, useRuntimeConnection } from './runtimeConnection';
import { bootstrapDesktop, isTauriDesktop, notifyDesktopAppReady } from './shell/desktopBridge';
import { DesktopBootGate } from './shell/DesktopBootGate';
import { getServiceStreamStatus, subscribeServiceEvent, subscribeServiceStreamStatus, type ServiceStreamStatus } from './events/serviceEventStream';
import type { TeamPreset } from './teams/types';
import type {
  TaskCenterMaterialsSubView,
  TaskCenterMonitorSubView,
  TaskCenterTab,
} from './task-center/TaskCenterWorkspace';
import {
  HIGH_FREQUENCY_SHORTCUTS,
  createCommandRegistry,
  dispatchComposerShortcut,
  isMac,
  matchShortcut,
  shortcutLabel,
  toggleContextPanel,
  type CommandDefinition,
  type CommandProvider,
  type ShortcutId,
} from './search/commands';
import { requestWorkspaceLayout, type WorkspaceLayoutAction } from './chat/workspaceLayout';
import { ATTENTION_NOTIFICATION_OPEN, useAttentionNotices, type AttentionNotificationTarget } from './conversations/useAttentionNotices';

const ChannelSettings = lazy(() => import('./settings/ChannelSettings'));
const ResourceLibrary = lazy(() => import('./resources/ResourceLibrary'));
const ProjectEntry = lazy(() => import('./chat/ProjectEntry'));
const AutomationWorkspace = lazy(() => import('./automations/AutomationWorkspace'));
const TeamPresetsWorkspace = lazy(() => import('./teams/TeamPresetsWorkspace'));
const TaskCenterWorkspace = lazy(() => import('./task-center/TaskCenterWorkspace'));
const ROUTE_FALLBACK = <div className="route-suspense-fallback" aria-busy="true" />;

const isConfigRuntime = (value?: string): value is ConfigRuntime => !!value && Object.prototype.hasOwnProperty.call(RUNTIME, value);

const PROJECT_STATUS: Record<Project['status'], string> = { closed: '未打开', idle: '已打开', running: '有执行中的工作', paused: '已暂停', needs_attention: '待核对' };
const SIDEBAR_COLLAPSED_KEY = 'prismlab:sidebar-collapsed';
const SIDEBAR_WIDTH_KEY = 'prismlab:sidebar-width';
const PINNED_PROJECTS_KEY = 'prismlab:pinned-projects';
const RECENT_PROJECTS_KEY = 'prismlab:recent-projects';
const HIDDEN_SESSION_TABS_KEY = 'prismlab:hidden-session-tabs';
const MAX_STORED_HIDDEN_TABS = 200;

type NotificationOpenTarget = AttentionNotificationTarget & { taskId?: string };
type NavHistoryEntry = {
  route: SidebarRoute;
  projectId: string | null;
  conversationId: string | null;
  taskCenterTab?: TaskCenterTab;
  monitorView?: TaskCenterMonitorSubView;
  materialsSubView?: TaskCenterMaterialsSubView;
};

type PreSettingsSnapshot = {
  route: SidebarRoute;
  taskCenterTab: TaskCenterTab;
  monitorView: TaskCenterMonitorSubView;
  materialsSubView: TaskCenterMaterialsSubView;
};

const MAX_NAV_HISTORY = 30;

function navHistoryKey(entry: NavHistoryEntry): string {
  const detail = entry.route === 'task-center'
    ? `|${entry.taskCenterTab ?? 'tasks'}|${entry.monitorView ?? ''}|${entry.materialsSubView ?? ''}`
    : '';
  return `${entry.route}|${entry.projectId ?? ''}|${entry.conversationId ?? ''}${detail}`;
}

function displayWorkspaceName(name: string | undefined, isScratch?: boolean): string {
  if (!name) return isScratch ? '独立对话' : '';
  return isScratch && (name === '快速对话' || name === '快捷对话') ? '独立对话' : name;
}

function isEditableTarget(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return !!node.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]');
}

function isCanvasFocused(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  return !!node.closest('[data-shortcut-scope="canvas"], .ds-canvas-wrap, canvas');
}

function readSidebarCollapsed(): boolean | null {
  try {
    const raw = window.localStorage.getItem(SIDEBAR_COLLAPSED_KEY);
    if (raw === '1' || raw === 'true') return true;
    if (raw === '0' || raw === 'false') return false;
  } catch { /* ignore storage errors */ }
  return null;
}

function readStoredIdList(key: string): string[] {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(key) ?? '[]');
    if (Array.isArray(parsed)) return [...new Set(parsed.filter((item): item is string => typeof item === 'string' && item.length > 0))];
  } catch { /* ignore storage errors */ }
  return [];
}

function writeStoredIdList(key: string, ids: string[]) {
  try { window.localStorage.setItem(key, JSON.stringify(ids)); } catch { /* ignore storage errors */ }
}

function normalizeDirectoryKey(value: string): string {
  const normalized = value.trim().replace(/\\/g, '/').replace(/\/+$/, '');
  return /^[a-zA-Z]:\//.test(normalized) || normalized.startsWith('//') ? normalized.toLowerCase() : normalized;
}

const THEME_PRESET_ORDER: readonly ThemePreset[] = ['slate', 'paper', 'iris', 'graphite'];
const THEME_PRESET_LABELS: Readonly<Record<ThemePreset, string>> = {
  slate: '岩灰',
  paper: '暖纸',
  iris: '鸢尾',
  graphite: '深墨',
};
const MAX_SESSION_TABS = 16;
const EMPTY_PALETTE_ACTIONS: PaletteAction[] = [];
const EMPTY_PALETTE_RECENT_ITEMS: PaletteRecentItem[] = [];
const EMPTY_SESSION_TAB_ENTRIES: SessionTabEntry[] = [];
const EMPTY_SESSION_TAB_ITEMS: SessionTabItem[] = [];
const GIT_STATUS_VERSION_REFRESH_COOLDOWN_MS = 5000;

function scheduleDeferredCheck(callback: () => void, timeoutMs = 300): () => void {
  if (typeof window === 'undefined') {
    callback();
    return () => {};
  }
  const idleWindow = window as Window & {
    requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
    cancelIdleCallback?: (id: number) => void;
  };
  if (typeof idleWindow.requestIdleCallback === 'function') {
    const idleId = idleWindow.requestIdleCallback(() => callback(), { timeout: timeoutMs });
    return () => { idleWindow.cancelIdleCallback?.(idleId); };
  }
  const timer = window.setTimeout(callback, Math.min(timeoutMs, 250));
  return () => { window.clearTimeout(timer); };
}

type SessionTabEntry = {
  key: string;
  projectId: string;
  conversationId: string;
  hasConversationId: boolean;
  title: string;
  projectName: string;
  coordinatorRuntime?: string | null;
  coordinatorLabel?: string | null;
  pinned?: boolean;
  status: SessionTabStatus;
};

function sessionTabKey(projectId: string, conversationId?: string | null): string {
  return `${projectId}::${conversationId ?? 'default'}`;
}

function toSessionTabStatus(
  status?: Project['status'] | string | null,
  attentionCount = 0,
  coordinatorState?: string | null,
): SessionTabStatus {
  if (attentionCount > 0 || status === 'needs_attention') return 'needs_you';
  if (status === 'running' || coordinatorState === 'running' || coordinatorState === 'starting') return 'working';
  return 'idle';
}

type AppCommandContext = {
  active: boolean;
  connected: boolean;
  navDisabled: boolean;
  switchLocked: boolean;
  conversationTransitionLocked: boolean;
  chatHidden: boolean;
  refreshing: boolean;
  current: ProjectSnapshot | null;
  supportsMultiConversation: boolean;
  orderedProjects: readonly Project[];
  recentConversations: readonly Pick<ProjectSnapshot, 'project_id' | 'conversation_id' | 'conversation_name' | 'name'>[];
  appearance: Appearance;
  themeChoice: ThemePreference;
  themePreset: ThemePreset;
  directoryCollapsed: boolean;
  preferences: AppPreferences;
  desktopCapabilities: DesktopShellCapabilities;
  navHistoryFlags: { canBack: boolean; canForward: boolean };
  diagnosticBusy: boolean;
  hasConfigurationContinuation: boolean;
  visibleSettingsCatalog: readonly (typeof SETTINGS_CATALOG)[number][];
  returnToCurrent: () => void;
  quickNewConversation: (projectId: string) => void;
  quickNewScratchConversation: () => void;
  forkCurrentConversation: () => void;
  openRecentConversation: (projectId: string, conversationId: string) => void;
  selectProject: (projectId: string) => void;
  chooseProject: () => void;
  stepHistory: (direction: -1 | 1) => void;
  showPalette: (initialKind?: SearchKind) => void;
  openWorkspaceFullTextSearch: () => void;
  openChatWorkspaceLayout: (action: WorkspaceLayoutAction) => void;
  revealCurrentWorkspace: () => void;
  openCurrentWorkspaceTerminal: () => void;
  openTaskManagement: () => void;
  openTaskCenter: () => void;
  openAutomations: () => void;
  openTeams: () => void;
  openWorkbench: (view: WorkbenchView) => void;
  openMonitor: (attention?: boolean, view?: 'monitor' | 'usage') => void;
  exportDiagnostics: () => void;
  openResources: () => void;
  openSettings: () => void;
  openSetting: (id?: string) => void;
  onToggleAppearance: () => void;
  openShortcuts: () => void;
  toggleSidebar: () => void;
  refreshProjectState: () => void;
};

const NO_PROJECT_REASON = '请先打开一个项目工作区';
const DISCONNECTED_REASON = '本地服务未连接，请恢复连接后重试';
const ACTION_LOCKED_REASON = '当前有进行中的操作，完成后可用';
const CHAT_HIDDEN_REASON = '请先返回对话视图';

const CONVERSATION_COMMAND_PROVIDER: CommandProvider<AppCommandContext, LucideIcon> = {
  id: 'app-conversation',
  provide: ctx => {
    const canCreateInProject = Boolean(ctx.current?.default_conversation_id && !ctx.current.is_scratch);
    const commands: CommandDefinition<AppCommandContext, LucideIcon>[] = [
      {
        id: 'chat',
        label: ctx.current ? '返回当前对话' : '项目入口',
        category: 'conversation',
        icon: ctx.current ? MessageSquare : FolderOpen,
        when: state => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
        onSelect: state => state.returnToCurrent(),
      },
      {
        id: canCreateInProject ? 'new-conversation' : 'new-scratch-conversation',
        label: canCreateInProject ? '新建对话（当前项目）' : '新建独立对话',
        category: 'conversation',
        detail: canCreateInProject ? '共享当前工作目录，立即开始新对话' : '无需先选项目目录，直接开始新对话',
        keywords: 'new chat conversation scratch 新建 独立 对话',
        shortcut: shortcutLabel('newConversation'),
        shortcutId: 'newConversation',
        icon: Plus,
        when: state => {
          if (!state.connected) return { disabled: true, disabledReason: DISCONNECTED_REASON };
          if (state.navDisabled || state.switchLocked || state.conversationTransitionLocked) {
            return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
          }
          return true;
        },
        onSelect: state => {
          if (state.current?.default_conversation_id && !state.current.is_scratch) {
            state.quickNewConversation(state.current.project_id);
          } else {
            state.quickNewScratchConversation();
          }
        },
      },
      ...(canCreateInProject ? ([{
        id: 'new-scratch-conversation',
        label: '新建独立对话',
        category: 'conversation',
        detail: '无需先选项目目录，直接开始新对话',
        keywords: 'new chat conversation scratch standalone 新建 独立 对话',
        icon: Plus,
        when: state => {
          if (!state.connected) return { disabled: true, disabledReason: DISCONNECTED_REASON };
          if (state.navDisabled || state.switchLocked || state.conversationTransitionLocked) {
            return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
          }
          return true;
        },
        onSelect: state => state.quickNewScratchConversation(),
      }] satisfies CommandDefinition<AppCommandContext, LucideIcon>[]) : []),
      {
        id: 'fork-conversation',
        label: '分叉当前对话',
        category: 'conversation',
        detail: '从当前对话创建独立分支会话，修改与删除不影响原对话',
        keywords: 'fork branch split conversation 分叉 分支 对话 复制会话',
        icon: GitBranch,
        when: state => {
          if (!state.current) return { disabled: true, disabledReason: '请先打开一条对话后再分叉' };
          if (!state.supportsMultiConversation && !state.current.is_scratch) {
            return { disabled: true, disabledReason: '当前项目暂不支持分叉对话' };
          }
          if (!state.connected) return { disabled: true, disabledReason: DISCONNECTED_REASON };
          if (state.navDisabled || state.switchLocked || state.conversationTransitionLocked) {
            return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
          }
          return true;
        },
        onSelect: state => state.forkCurrentConversation(),
      },
    ];

    const activeKey = ctx.current
      ? sessionTabKey(ctx.current.project_id, ctx.current.conversation_id ?? ctx.current.default_conversation_id ?? 'default')
      : null;
    for (const item of ctx.recentConversations) {
      if (!item.conversation_id) continue;
      const itemKey = sessionTabKey(item.project_id, item.conversation_id);
      if (itemKey === activeKey) continue;
      const proj = ctx.orderedProjects.find(project => project.project_id === item.project_id);
      const workspaceLabel = displayWorkspaceName(proj?.name ?? item.name, proj?.is_scratch);
      commands.push({
        id: `recent-${item.project_id}-${item.conversation_id}`,
        label: item.conversation_name ?? workspaceLabel,
        category: 'conversation',
        detail: `切换最近对话 · ${workspaceLabel}`,
        keywords: `recent switch conversation 最近 切换 对话 ${workspaceLabel}`,
        icon: MessageSquare,
        when: state => {
          if (!state.connected) return { disabled: true, disabledReason: DISCONNECTED_REASON };
          if (state.navDisabled || state.switchLocked || state.conversationTransitionLocked || state.hasConfigurationContinuation) {
            return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
          }
          return true;
        },
        onSelect: state => state.openRecentConversation(item.project_id, item.conversation_id!),
      });
    }

    return commands;
  },
};

const MODEL_COMMAND_PROVIDER: CommandProvider<AppCommandContext, LucideIcon> = {
  id: 'app-model',
  provide: ctx => {
    const nextPreset = THEME_PRESET_ORDER[(THEME_PRESET_ORDER.indexOf(ctx.themePreset) + 1) % THEME_PRESET_ORDER.length];
    const appearanceDetail = ctx.themeChoice === 'system'
      ? `当前跟随系统（${ctx.appearance === 'dark' ? '深色' : '浅色'}）`
      : ctx.appearance === 'dark'
        ? '当前为深色外观'
        : '当前为浅色外观';
    const composerGuard = (missingReason: string) => (state: AppCommandContext) => {
      if (!state.current) return { disabled: true, disabledReason: missingReason };
      if (state.chatHidden) return { disabled: true, disabledReason: CHAT_HIDDEN_REASON };
      if (state.navDisabled) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
      return true;
    };

    return [
      {
        id: 'model-picker',
        label: '切换 Agent / 模型',
        category: 'model',
        detail: '打开当前对话的助手与模型选择器',
        keywords: 'model agent runtime picker switch 模型 助手 选择器 切换',
        shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.modelPicker,
        shortcutId: 'modelPicker',
        icon: Sparkles,
        when: composerGuard('请先打开一条对话以切换 Agent / 模型'),
        onSelect: () => dispatchComposerShortcut('modelPicker'),
      },
      {
        id: 'cycle-effort',
        label: '切换思考深度',
        category: 'model',
        detail: '步进切换当前模型的思考深度档位',
        keywords: 'effort thinking reasoning depth cycle 思考 深度 推理 档位',
        shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.cycleEffort,
        shortcutId: 'cycleEffort',
        icon: SlidersHorizontal,
        when: composerGuard('请先打开一条对话以切换思考深度'),
        onSelect: () => dispatchComposerShortcut('cycleEffort'),
      },
      {
        id: 'toggle-mode',
        label: '切换执行模式',
        category: 'model',
        detail: '在自动推进与精细控制模式间切换',
        keywords: 'mode automatic fine permission 模式 自动 精细 执行 切换',
        shortcutBadge: HIGH_FREQUENCY_SHORTCUTS.toggleMode,
        shortcutId: 'toggleMode',
        icon: SlidersHorizontal,
        when: composerGuard('请先打开一条对话以切换执行模式'),
        onSelect: () => dispatchComposerShortcut('toggleMode'),
      },
      {
        id: 'open-model-channel-settings',
        label: '打开模型与代理设置',
        category: 'model',
        detail: '配置 API 渠道、模型列表、HTTP 代理与 Agent 登录',
        keywords: 'model channel api proxy agent config 模型 渠道 代理 设置 配置',
        icon: Settings,
        when: state => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
        onSelect: state => state.openSetting('channels'),
      },
      {
        id: 'cycle-theme-preset',
        label: `切换主题预设：${THEME_PRESET_LABELS[nextPreset]}`,
        category: 'model',
        detail: `当前：${THEME_PRESET_LABELS[ctx.themePreset]}（岩灰 / 暖纸 / 鸢尾 / 深墨）`,
        keywords: 'theme preset palette slate paper iris graphite 主题 配色 预设 岩灰 暖纸 鸢尾 深墨',
        icon: Palette,
        onSelect: () => updateAppPreferences({ themePreset: nextPreset }),
      },
      {
        id: 'appearance',
        label: ctx.appearance === 'dark' ? '切换为浅色外观' : '切换为深色外观',
        category: 'model',
        detail: appearanceDetail,
        keywords: 'theme appearance light dark system 主题 外观 浅色 深色 跟随系统',
        icon: ctx.appearance === 'dark' ? Sun : Moon,
        onSelect: state => state.onToggleAppearance(),
      },
      {
        id: 'appearance-light',
        label: '外观模式：浅色 (Light)',
        category: 'model',
        detail: '立即切换为浅色外观',
        keywords: 'theme appearance light 浅色 日间 外观 主题',
        searchOnly: true,
        icon: Sun,
        onSelect: () => updateAppPreferences({ theme: 'light' }),
      },
      {
        id: 'appearance-dark',
        label: '外观模式：深色 (Dark)',
        category: 'model',
        detail: '立即切换为深色外观',
        keywords: 'theme appearance dark 深色 夜间 外观 主题',
        searchOnly: true,
        icon: Moon,
        onSelect: () => updateAppPreferences({ theme: 'dark' }),
      },
      {
        id: 'appearance-system',
        label: '外观模式：跟随系统 (System)',
        category: 'model',
        detail: '自动跟随操作系统浅深色设置',
        keywords: 'theme appearance system auto 跟随系统 自动 外观 主题',
        searchOnly: true,
        icon: Palette,
        onSelect: () => updateAppPreferences({ theme: 'system' }),
      },
      ...THEME_PRESET_ORDER.map(preset => ({
        id: `theme-preset-${preset}`,
        label: `应用主题预设：${THEME_PRESET_LABELS[preset]}`,
        category: 'model' as const,
        detail: `切换为「${THEME_PRESET_LABELS[preset]}」配色主题`,
        keywords: `theme preset ${preset} ${THEME_PRESET_LABELS[preset]} 主题 配色 预设`,
        searchOnly: true,
        icon: Palette,
        onSelect: () => updateAppPreferences({ themePreset: preset }),
      })),
    ];
  },
};

const WORKSPACE_COMMAND_PROVIDER: CommandProvider<AppCommandContext, LucideIcon> = {
  id: 'app-workspace',
  provide: ctx => {
    const requireProject = (state: AppCommandContext) => {
      if (!state.current) return { disabled: true, disabledReason: NO_PROJECT_REASON };
      if (state.navDisabled) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
      return true;
    };

    return [
      {
        id: 'switch-project',
        label: '切换项目工作区',
        category: 'workspace',
        detail: ctx.current ? `当前：${ctx.current.name}（前往项目列表或登记目录）` : '选择或登记本地研究项目目录',
        keywords: 'switch project workspace directory entry 切换 项目 工作区 目录',
        icon: FolderOpen,
        when: state => (state.switchLocked ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
        onSelect: state => state.chooseProject(),
      },
      {
        id: 'teams',
        label: '多 Agent 团队预设',
        category: 'workspace',
        detail: '管理团队预设并一键带预设开启新对话',
        keywords: 'teams presets multi agent collaboration 团队 预设 多智能体 协作',
        icon: Users,
        when: state => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
        onSelect: state => state.openTeams(),
      },
      {
        id: 'quick-open-file',
        label: '快速打开文件',
        category: 'workspace',
        detail: '按文件名或 路径:行号 快速定位工作区文件',
        keywords: 'quick open file path line 快速 打开 文件',
        shortcut: shortcutLabel('quickOpenFile'),
        shortcutId: 'quickOpenFile',
        icon: FileSearch,
        when: requireProject,
        onSelect: state => { window.requestAnimationFrame(() => state.showPalette('file')); },
      },
      {
        id: 'open-workspace-files',
        label: '打开工作区文件',
        category: 'workspace',
        detail: '在右侧工作区浏览与查阅当前项目文件树',
        keywords: 'workspace files explorer tree 打开 工作区 文件 浏览',
        icon: FolderOpen,
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('files'),
      },
      {
        id: 'workspace-search',
        label: '全仓文本搜索',
        category: 'workspace',
        detail: '在当前工作区所有可读文件中全文搜索代码与内容',
        keywords: 'workspace search grep find in files 全仓 全文 文本 搜索 代码',
        shortcut: shortcutLabel('workspaceSearch'),
        shortcutId: 'workspaceSearch',
        icon: Search,
        when: requireProject,
        onSelect: state => state.openWorkspaceFullTextSearch(),
      },
      {
        id: 'open-git',
        label: '打开 Git 变更与提交历史',
        category: 'workspace',
        detail: '查看当前工作区分支、已暂存/未暂存差异与提交记录',
        keywords: 'git status diff log commit branch 变更 差异 提交 分支',
        icon: GitBranch,
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('git'),
      },
      {
        id: 'open-snapshots',
        label: '打开快照时间线',
        category: 'workspace',
        detail: '查看工作区快照与时间旅行回溯记录',
        keywords: 'snapshot time travel timetravel checkpoint restore timeline 快照 时间线 时间旅行 检查点 恢复',
        icon: History,
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('git'),
      },
      {
        id: 'open-diagrams',
        label: '打开内置画板 (Draw.io)',
        category: 'workspace',
        detail: '编辑或创建工作区 .drawio 图表',
        keywords: 'drawio diagram studio canvas 图表 画板 架构图 流程图',
        icon: Shapes,
        visible: state => Boolean(state.current),
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('diagrams'),
      },
      {
        id: 'open-browser',
        label: '打开内置浏览器',
        category: 'workspace',
        detail: '实时预览本地开发页并向对话摘录或截图',
        keywords: 'browser preview web localhost 浏览器 预览 截图',
        icon: Globe,
        visible: state => Boolean(state.current),
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('browser'),
      },
      {
        id: 'layout-studio',
        label: '宽屏工作室布局',
        category: 'workspace',
        detail: '对话 40% + 右栏 60% 宽屏分栏',
        keywords: 'layout studio wide pane 布局 宽屏 工作室 分屏',
        shortcut: shortcutLabel('studioPaneToggle'),
        shortcutId: 'studioPaneToggle',
        icon: PanelLeft,
        visible: state => Boolean(state.current),
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('studio'),
      },
      {
        id: 'layout-split',
        label: '并排分屏布局',
        category: 'workspace',
        detail: '对话 50% + 右栏 50% 对称并排',
        keywords: 'layout split half 布局 并排 分屏',
        icon: Columns2,
        visible: state => Boolean(state.current),
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('split'),
      },
      {
        id: 'layout-full',
        label: '全宽专注右栏',
        category: 'workspace',
        detail: '将当前右栏工作区扩展至全宽',
        keywords: 'layout full expand focus 布局 全宽 专注',
        icon: Maximize2,
        visible: state => Boolean(state.current),
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('full'),
      },
      {
        id: 'reveal-workspace',
        label: `在${fileManagerLabel()}中打开工作区`,
        category: 'workspace',
        detail: ctx.current ? displayPath(ctx.current.workspace) : undefined,
        keywords: 'explorer finder folder reveal open 资源管理器 访达 文件管理器 文件夹 工作区',
        icon: FolderOpen,
        visible: state => Boolean(state.current),
        when: state => (!state.connected ? { disabled: true, disabledReason: DISCONNECTED_REASON } : true),
        onSelect: state => state.revealCurrentWorkspace(),
      },
      {
        id: 'open-terminal',
        label: '在终端中打开工作区',
        category: 'workspace',
        detail: ctx.current ? displayPath(ctx.current.workspace) : undefined,
        keywords: 'terminal shell console powershell bash 终端 命令行',
        icon: Terminal,
        visible: state => Boolean(state.current),
        when: state => (!state.connected ? { disabled: true, disabledReason: DISCONNECTED_REASON } : true),
        onSelect: state => state.openCurrentWorkspaceTerminal(),
      },
      {
        id: 'context',
        label: '关闭或恢复右侧栏',
        category: 'workspace',
        keywords: 'sidebar panel 右栏 侧栏',
        shortcut: shortcutLabel('context'),
        shortcutId: 'context',
        icon: PanelRight,
        visible: state => Boolean(state.current),
        when: state => {
          if (state.chatHidden) return { disabled: true, disabledReason: CHAT_HIDDEN_REASON };
          if (state.navDisabled) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
          return true;
        },
        onSelect: () => toggleContextPanel(),
      },
      ...([
        { id: 'focus', label: '专注聊天' },
        { id: 'tasks', label: '聊天与任务' },
        { id: 'materials', label: '聊天与资料' },
        { id: 'save', label: '保存当前工作台布局' },
        { id: 'restore', label: '恢复已保存的布局' },
      ] as const).map(item => ({
        id: `layout-${item.id}`,
        label: item.label,
        category: 'workspace' as const,
        detail: '工作台布局',
        keywords: 'layout workspace 布局',
        searchOnly: true,
        icon: PanelRight,
        visible: (state: AppCommandContext) => Boolean(state.current),
        when: (state: AppCommandContext) => {
          if (state.chatHidden) return { disabled: true, disabledReason: CHAT_HIDDEN_REASON };
          if (state.navDisabled) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
          return true;
        },
        onSelect: () => { requestWorkspaceLayout(item.id); },
      })),
      ...ctx.orderedProjects
        .filter(project => !project.is_scratch && project.project_id !== ctx.current?.project_id)
        .map(project => ({
          id: `switch-project-${project.project_id}`,
          label: `切换项目：${project.name}`,
          category: 'workspace' as const,
          detail: displayPath(project.workspace),
          keywords: `switch project workspace ${project.name} 切换 项目`,
          searchOnly: true,
          icon: FolderOpen,
          when: (state: AppCommandContext) => {
            if (!state.connected) return { disabled: true, disabledReason: DISCONNECTED_REASON };
            if (state.switchLocked) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
            return true;
          },
          onSelect: (state: AppCommandContext) => state.selectProject(project.project_id),
        })),
    ];
  },
};

const SETTINGS_COMMAND_PROVIDER: CommandProvider<AppCommandContext, LucideIcon> = {
  id: 'app-settings',
  provide: ctx => [
    {
      id: 'settings',
      label: '设置',
      category: 'settings',
      detail: '应用偏好、Agent、API 渠道与本机数据',
      keywords: 'settings preferences workspace 设置 工作区 偏好',
      shortcut: shortcutLabel('settings'),
      shortcutId: 'settings',
      icon: Settings,
      when: state => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
      onSelect: state => state.openSettings(),
    },
    {
      id: 'resources',
      label: '资源库',
      category: 'settings',
      detail: 'Skills、MCP 与提示词',
      keywords: 'resources library skills mcp prompts 资源库 技能 工具 提示词',
      icon: Library,
      when: state => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
      onSelect: state => state.openResources(),
    },
    {
      id: 'shortcuts-help',
      label: '查看快捷键指南',
      category: 'settings',
      detail: '按分类查阅并筛选全部键盘快捷键',
      keywords: 'shortcuts keybindings cheatsheet help 快捷键 提示 指南 帮助',
      shortcut: shortcutLabel('shortcutsHelp'),
      shortcutId: 'shortcutsHelp',
      icon: Keyboard,
      onSelect: state => state.openShortcuts(),
    },
    {
      id: 'nav-back',
      label: '后退到上一视图',
      category: 'settings',
      detail: '返回上一次访问的对话、项目或页面',
      keywords: 'back history previous navigate 后退 返回 上一页 历史',
      shortcut: isMac() ? '⌥←' : 'Alt+←',
      icon: ArrowLeft,
      when: state => {
        if (state.navDisabled) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
        if (!state.navHistoryFlags.canBack) return { disabled: true, disabledReason: '没有更早的浏览历史' };
        return true;
      },
      onSelect: state => state.stepHistory(-1),
    },
    {
      id: 'nav-forward',
      label: '前进到下一视图',
      category: 'settings',
      detail: '前往历史记录中的下一视图',
      keywords: 'forward history next navigate 前进 下一页 历史',
      shortcut: isMac() ? '⌥→' : 'Alt+→',
      icon: ArrowRight,
      when: state => {
        if (state.navDisabled) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
        if (!state.navHistoryFlags.canForward) return { disabled: true, disabledReason: '已在最新的浏览位置' };
        return true;
      },
      onSelect: state => state.stepHistory(1),
    },
    ...(ctx.desktopCapabilities.pin ? ([{
      id: 'toggle-pin',
      label: ctx.preferences.alwaysOnTop ? '取消窗口置顶' : '窗口置顶',
      category: 'settings',
      detail: ctx.preferences.alwaysOnTop ? '恢复普通窗口层级' : '保持 PrismLab 窗口显示在其他应用上方',
      keywords: 'pin always on top float window 置顶 窗口',
      icon: Pin,
      onSelect: state => { updateAppPreferences({ alwaysOnTop: !state.preferences.alwaysOnTop }); },
    }] satisfies CommandDefinition<AppCommandContext, LucideIcon>[]) : []),
    {
      id: 'sidebar',
      label: ctx.directoryCollapsed ? '展开左侧栏' : '收起左侧栏',
      category: 'settings',
      keywords: 'sidebar directory 左栏 侧栏 目录',
      shortcut: shortcutLabel('sidebar'),
      shortcutId: 'sidebar',
      icon: ctx.directoryCollapsed ? PanelLeftOpen : PanelLeftClose,
      onSelect: state => state.toggleSidebar(),
    },
    {
      id: 'toggle-status-bar',
      label: ctx.preferences.showStatusBar ? '隐藏底部状态栏' : '显示底部状态栏',
      category: 'settings',
      detail: '底部连接、Git、活动与通知状态栏',
      keywords: 'status bar footer bottom hide show 状态栏 底部 隐藏 显示',
      icon: Settings,
      onSelect: state => { updateAppPreferences({ showStatusBar: !state.preferences.showStatusBar }); },
    },
    {
      id: 'zoom-in',
      label: '放大界面',
      category: 'settings',
      detail: '增大界面缩放比例',
      keywords: 'zoom in enlarge 放大 缩放',
      shortcut: shortcutLabel('zoomIn'),
      shortcutId: 'zoomIn',
      icon: ZoomIn,
      onSelect: () => { stepUiZoom(UI_ZOOM_STEP); },
    },
    {
      id: 'zoom-out',
      label: '缩小界面',
      category: 'settings',
      detail: '减小界面缩放比例',
      keywords: 'zoom out shrink 缩小 缩放',
      shortcut: shortcutLabel('zoomOut'),
      shortcutId: 'zoomOut',
      icon: ZoomOut,
      onSelect: () => { stepUiZoom(-UI_ZOOM_STEP); },
    },
    {
      id: 'zoom-reset',
      label: '重置界面缩放',
      category: 'settings',
      detail: '恢复 100% 默认缩放',
      keywords: 'zoom reset default 100 重置 缩放',
      shortcut: shortcutLabel('zoomReset'),
      shortcutId: 'zoomReset',
      icon: RotateCcw,
      onSelect: () => { resetUiZoom(); },
    },
    {
      id: 'diagnostics',
      label: '导出脱敏诊断',
      category: 'settings',
      detail: '下载当前项目的服务与运行诊断',
      icon: Download,
      visible: state => Boolean(state.current),
      when: state => {
        if (!state.connected) return { disabled: true, disabledReason: DISCONNECTED_REASON };
        if (state.diagnosticBusy) return { disabled: true, disabledReason: '正在准备脱敏诊断…' };
        return true;
      },
      onSelect: state => state.exportDiagnostics(),
    },
    ...ctx.visibleSettingsCatalog.map(item => ({
      id: `setting-${item.id}`,
      label: item.label,
      category: 'settings' as const,
      detail: `${SETTING_TAB_LABELS[item.tab]} · ${item.description}`,
      keywords: item.keywords,
      searchOnly: true,
      icon: Settings,
      when: (state: AppCommandContext) => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
      onSelect: (state: AppCommandContext) => state.openSetting(item.id),
    })),
  ],
};

const TASK_COMMAND_PROVIDER: CommandProvider<AppCommandContext, LucideIcon> = {
  id: 'app-task',
  provide: ctx => {
    const requireProject = (state: AppCommandContext) => {
      if (!state.current) return { disabled: true, disabledReason: NO_PROJECT_REASON };
      if (state.navDisabled) return { disabled: true, disabledReason: ACTION_LOCKED_REASON };
      return true;
    };

    return [
      {
        id: 'delegation-progress',
        label: '查看委派进展',
        category: 'task',
        detail: '在右侧栏打开当前对话的计划、委派任务与运行卡片',
        keywords: 'delegation progress tasks plan workers 委派 进展 计划 运行 进度',
        icon: Activity,
        when: requireProject,
        onSelect: state => state.openChatWorkspaceLayout('tasks'),
      },
      {
        id: 'refresh-project',
        label: '刷新当前项目状态',
        category: 'task',
        detail: ctx.current ? `重新同步「${ctx.current.name}」的对话、任务与 Git 状态` : '重新同步本地服务中的项目状态',
        keywords: 'refresh reload sync project status 刷新 同步 项目 状态',
        icon: RefreshCw,
        when: state => {
          if (!state.connected) return { disabled: true, disabledReason: DISCONNECTED_REASON };
          if (state.refreshing) return { disabled: true, disabledReason: '正在刷新项目状态…' };
          return true;
        },
        onSelect: state => state.refreshProjectState(),
      },
      {
        id: 'task-center',
        label: '任务中心',
        category: 'task',
        detail: '统一查看任务与运行、监控与用量、计划模板及共享资料',
        keywords: 'task center tasks monitor usage plans materials 任务中心 任务 监控 用量 计划 模板 资料',
        icon: ClipboardList,
        when: state => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
        onSelect: state => state.openTaskCenter(),
      },
      {
        id: 'automations',
        label: '自动化',
        category: 'task',
        detail: '定时与条件触发的自动化研究任务与运行记录',
        keywords: 'automations schedule cron timer runs 自动化 定时 调度 任务',
        icon: Clock3,
        when: state => (state.navDisabled ? { disabled: true, disabledReason: ACTION_LOCKED_REASON } : true),
        onSelect: state => state.openAutomations(),
      },
      {
        id: 'tasks',
        label: '任务管理',
        category: 'task',
        detail: '打开当前对话的完整任务与运行列表',
        keywords: 'tasks workbench runs 任务 管理 列表',
        icon: ClipboardList,
        when: requireProject,
        onSelect: state => state.openTaskManagement(),
      },
      {
        id: 'plans',
        label: '模板与计划',
        category: 'task',
        icon: BookOpen,
        visible: state => Boolean(state.current),
        when: requireProject,
        onSelect: state => state.openWorkbench('customization'),
      },
      {
        id: 'monitor',
        label: '监控工作台',
        category: 'task',
        icon: Activity,
        visible: state => Boolean(state.current && state.supportsMultiConversation),
        when: requireProject,
        onSelect: state => state.openMonitor(false, 'monitor'),
      },
      {
        id: 'usage',
        label: '用量统计',
        category: 'task',
        detail: 'Token 消耗、原生与估算费用及 52 周活动热力图',
        keywords: 'usage token cost stats 用量 统计 费用 消耗 热力图',
        icon: BarChart3,
        visible: state => Boolean(state.current && state.supportsMultiConversation),
        when: requireProject,
        onSelect: state => state.openMonitor(false, 'usage'),
      },
      {
        id: 'sessions',
        label: 'Lab 会话',
        category: 'task',
        icon: Layers3,
        visible: state => Boolean(state.current),
        when: requireProject,
        onSelect: state => state.openWorkbench('sessions'),
      },
    ];
  },
};

const APP_COMMAND_REGISTRY = createCommandRegistry<AppCommandContext, LucideIcon>();
APP_COMMAND_REGISTRY.registerProvider(CONVERSATION_COMMAND_PROVIDER);
APP_COMMAND_REGISTRY.registerProvider(MODEL_COMMAND_PROVIDER);
APP_COMMAND_REGISTRY.registerProvider(WORKSPACE_COMMAND_PROVIDER);
APP_COMMAND_REGISTRY.registerProvider(SETTINGS_COMMAND_PROVIDER);
APP_COMMAND_REGISTRY.registerProvider(TASK_COMMAND_PROVIDER);

export default function App() {
  const runtime = useRuntimeConnection();
  const [localToken, setLocalToken] = useState(readToken);
  const [desktopVersion, setDesktopVersion] = useState<string | undefined>(undefined);
  const { appearance, toggle } = useAppearance();
  const { preferences } = useAppPreferences();
  const bootGateRevealedRef = useRef(false);

  const isDesktopRuntime = runtime.mode === 'desktop';
  const token = isDesktopRuntime ? runtime.token : localToken;
  const apiOrigin = runtime.apiOrigin;
  const api = useMemo(
    () => new ApiClient(token, undefined, undefined, undefined, apiOrigin || undefined),
    [token, apiOrigin],
  );

  useEffect(() => {
    if (!isTauriDesktop()) return;
    let cancelled = false;
    void bootstrapDesktop()
      .then(boot => {
        if (!cancelled && boot?.version) {
          setDesktopVersion(boot.version);
        }
      })
      .catch(() => {
        // Bootstrap failures are surfaced through desktop:connection / DesktopBootGate.
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (isDesktopRuntime) return;
    if (localToken && runtime.token !== localToken) {
      setRuntimeConnection({ token: localToken });
    }
  }, [isDesktopRuntime, localToken, runtime.token]);

  useEffect(() => {
    if (!isTauriDesktop() || bootGateRevealedRef.current) return;
    const state = runtime.desktopState?.state;
    if (state !== 'installation_check' && state !== 'error') return;
    const frame = window.requestAnimationFrame(() => {
      if (bootGateRevealedRef.current) return;
      bootGateRevealedRef.current = true;
      void notifyDesktopAppReady({
        theme: appearance,
        themePreference: preferences.theme,
        uiZoom: preferences.uiZoom ?? 1,
        smokeDomReady: false,
      }).catch(() => undefined);
    });
    return () => window.cancelAnimationFrame(frame);
  }, [runtime.desktopState?.state, appearance, preferences.theme, preferences.uiZoom]);

  const handleTokenChange = useCallback((value: string) => {
    saveToken(value);
    setLocalToken(value);
  }, []);

  const checkOnStart = Boolean(token) && (!isDesktopRuntime || runtime.desktopState?.state === 'connected');

  return (
    <DesktopBootGate version={desktopVersion}>
      <LabLifecycleScope api={api} checkOnStart={checkOnStart} onReconnect={handleTokenChange}>
        <ComposerDraftWork/>
        <ComposerQueueWork/>
        <DraftReferencesWork/>
        <QuestionDraftWork/>
        <ApprovalDraftWork/>
        <RunDraftWork/>
        <MaterialCommentsDraftWork/>
        <ProjectApp
          token={token}
          apiOrigin={apiOrigin}
          setToken={handleTokenChange}
          api={api}
          appearance={appearance}
          onToggleAppearance={toggle}
        />
        <ZoomOverlay zoom={preferences.uiZoom ?? 1}/>
        <ToastHost/>
      </LabLifecycleScope>
    </DesktopBootGate>
  );
}
function ProjectApp({ token, apiOrigin, setToken, api, appearance, onToggleAppearance }: { token: string; apiOrigin: string; setToken: (token: string) => void; api: ApiClient; appearance: Appearance; onToggleAppearance: () => void }) {
  const { preferences } = useAppPreferences();
  const desktopCapabilities = useDesktopShellCapabilities();
  const runtime = useRuntimeConnection();
  const runtimeRef = useLatest(runtime);
  const configApi = useMemo(() => new AgentConfigApi(token, undefined, apiOrigin || undefined), [token, apiOrigin]);
  const automationsApi = useMemo(() => new AutomationsApi(token, undefined, apiOrigin || undefined), [token, apiOrigin]);
  const teamPresetsApi = useMemo(() => new TeamPresetsApi(token, undefined, apiOrigin || undefined), [token, apiOrigin]);
  const active = useLabActivity(); const activeRef = useLatest(active);
  const apiRef = useLatest(api);
  const [connection, setConnection] = useState<Connection>(token ? 'connecting' : 'authentication');
  const [connectionError, setConnectionError] = useState(''); const [projects, setProjects] = useState<Project[]>([]); const [loaded, setLoaded] = useState(false);
  const [current, setCurrent] = useState<ProjectSnapshot | null>(null);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [dropHover, setDropHover] = useState<DesktopDropHover>({ active: false });
  const [gitStatus, setGitStatus] = useState<GitStatusSnapshot | null>(null);
  const gitStatusController = useRef<AbortController | null>(null);
  const lastGitFetchRef = useRef<{ projectId: string | null; at: number }>({ projectId: null, at: 0 });
  const configurationReturn = useConfigurationReturn(current ? conversationKey(current) : undefined);
  const draftReferences = useDraftReferences(current ? conversationKey(current) : 'no-project');
  const [pinnedMaterials, setPinnedMaterials] = useState<Record<string, MaterialRef>>({});
  const [materialTabs, setMaterialTabs] = useState<Record<string, MaterialRef[]>>({});
  const materialReading = useRef<Record<string, Record<string, MaterialReadingState>>>({});
  const chatFrame = useRef<HTMLDivElement>(null); const focusConversation = useRef<string | null>(null);
  const focusDraft = useRef<string | null>(null);
  const [draftFocusRequest, setDraftFocusRequest] = useState(0);
  const attentionSequence = useRef(0);
  const [attentionRequest, setAttentionRequest] = useState<{ scope: string; id: number; kind: MonitorAttention | 'all' } | null>(null);
  const conversationApi = useMemo(() => current?.conversation_id ? api.forConversation(current.project_id, current.conversation_id) : api, [api, current?.project_id, current?.conversation_id]);
  useDraftConnection(current ? conversationKey(current) : undefined, conversationApi, active && connection === 'connected', current?.conversation_name ?? current?.name ?? '当前对话');
  const [creation, setCreation] = useState<ProjectCreateResult | null>(null); const creationOpen = useRef<{ projectId: string; command_id: string } | null>(null);
  useLabWork('新目录的创建结果待核对', 'draft', creation?.status === 'needs_confirmation');
  const isDesktop = useIsDesktopShell();
  const [authOpen, setAuthOpen] = useState(false); const [sidebarOpen, setSidebarOpen] = useState(false); const [navigationLocked, setNavigationLocked] = useState(false);
  const [resources, setResources] = useState(false);
  const [settings, setSettings] = useState(false);
  const [automations, setAutomations] = useState(false);
  const [teams, setTeams] = useState(false);
  const [taskCenter, setTaskCenter] = useState(false);
  const [taskCenterTab, setTaskCenterTab] = useState<TaskCenterTab>('tasks');
  const [materialsSubView, setMaterialsSubView] = useState<TaskCenterMaterialsSubView>('shared');
  const [taskCenterPending, setTaskCenterPending] = useState(false);
  const [unreadAutomationsCount, setUnreadAutomationsCount] = useState(0);
  const [agentUpdates, setAgentUpdates] = useState<{ count: number; names: string[] }>({ count: 0, names: [] });
  const autoCheckedAgentUpdatesRef = useRef(false);
  const lastClickedProjectIdRef = useRef<string | null>(null);
  const preSettingsRouteRef = useRef<PreSettingsSnapshot | null>(null);
  const appReadyRef = useRef(false);
  const [settingsLocation, setSettingsLocation] = useState<SettingsLocation>(); const settingsSequence = useRef(0);
  const [settingsInitialRuntime, setSettingsInitialRuntime] = useState<string | null>(null);
  const [notificationTarget, setNotificationTarget] = useState<NotificationOpenTarget>();
  const [pinnedProjects, setPinnedProjects] = useState<string[]>(() => readStoredIdList(PINNED_PROJECTS_KEY));
  const [recentProjects, setRecentProjects] = useState<string[]>(() => readStoredIdList(RECENT_PROJECTS_KEY));
  const pinnedProjectSet = useMemo(() => new Set(pinnedProjects), [pinnedProjects]);
  const togglePinProject = useCallback((projectId: string) => {
    setPinnedProjects(previous => {
      const next = previous.includes(projectId) ? previous.filter(id => id !== projectId) : [projectId, ...previous];
      writeStoredIdList(PINNED_PROJECTS_KEY, next);
      return next;
    });
  }, []);
  const rememberRecentProject = useCallback((projectId: string) => {
    setRecentProjects(previous => {
      const next = [projectId, ...previous.filter(id => id !== projectId)].slice(0, 24);
      writeStoredIdList(RECENT_PROJECTS_KEY, next);
      return next;
    });
  }, []);
  const orderedProjects = useMemo(() => {
    const pinRank = new Map(pinnedProjects.map((id, index) => [id, index]));
    const recentRank = new Map(recentProjects.map((id, index) => [id, index]));
    return [...projects].sort((left, right) => {
      const leftPinned = pinRank.has(left.project_id);
      const rightPinned = pinRank.has(right.project_id);
      if (leftPinned !== rightPinned) return leftPinned ? -1 : 1;
      if (leftPinned && rightPinned) return pinRank.get(left.project_id)! - pinRank.get(right.project_id)!;
      const leftRecent = recentRank.get(left.project_id) ?? Number.MAX_SAFE_INTEGER;
      const rightRecent = recentRank.get(right.project_id) ?? Number.MAX_SAFE_INTEGER;
      if (leftRecent !== rightRecent) return leftRecent - rightRecent;
      return 0;
    });
  }, [projects, pinnedProjects, recentProjects]);
  const [recentConversations, setRecentConversations] = useState<Pick<ProjectSnapshot, 'project_id' | 'conversation_id' | 'conversation_name' | 'name' | 'coordinator_runtime' | 'coordinator_label'>[]>([]);
  const [hiddenTabKeys, setHiddenTabKeys] = useState<string[]>(() => readStoredIdList(HIDDEN_SESSION_TABS_KEY));
  const hiddenTabKeysRef = useLatest(hiddenTabKeys);
  const updateHiddenTabKeys = useCallback((updater: (previous: string[]) => string[]) => {
    setHiddenTabKeys(previous => {
      const next = updater(previous).slice(-MAX_STORED_HIDDEN_TABS);
      if (next.length === previous.length && next.every((key, index) => key === previous[index])) return previous;
      writeStoredIdList(HIDDEN_SESSION_TABS_KEY, next);
      return next;
    });
  }, []);
  const [renamingTab, setRenamingTab] = useState<{ projectId: string; conversationId: string; title: string } | null>(null);
  const [renamingTabDraft, setRenamingTabDraft] = useState('');
  const [renamingTabSaving, setRenamingTabSaving] = useState(false);
  useEffect(() => {
    if (!current?.conversation_id) return;
    const item = {
      project_id: current.project_id,
      conversation_id: current.conversation_id,
      conversation_name: current.conversation_name,
      name: current.name,
      coordinator_runtime: current.coordinator_runtime ?? null,
      coordinator_label: current.coordinator_label ?? null,
    };
    setRecentConversations(previous => [item, ...previous.filter(previousItem => conversationKey(previousItem) !== conversationKey(item))].slice(0, 8));
  }, [current?.project_id, current?.conversation_id, current?.conversation_name, current?.coordinator_runtime, current?.coordinator_label]);
  const [pageActions, setPageActions] = useState<HTMLElement | null>(null);
  const [preloadedConversations, setPreloadedConversations] = useState<Record<string, ConversationSummary[]>>({});
  const [refreshing, setRefreshing] = useState(false);
  const [treeVersion, setTreeVersion] = useState(0);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const transitionSeqRef = useRef(0);
  const isStaleTransition = (seq: number) => !mountedRef.current || transitionSeqRef.current !== seq;
  const bootRestoredRef = useRef(false);
  const bootRestoreEpoch = useRef(0);
  const [bootRestoring, setBootRestoring] = useState(false);
  const currentRef = useLatest(current);
  const projectsRef = useLatest(projects);
  useEffect(() => {
    bootRestoreEpoch.current += 1;
    setBootRestoring(false);
    if (!currentRef.current) bootRestoredRef.current = false;
  }, [api]);
  // A system folder dialog from the entry page or the sidebar locks every other way to change project.
  const [entryPicking, setEntryPicking] = useState(false);
  const [entryRequest, setEntryRequest] = useState<ProjectEntryRequest | null>(null);
  const [relocation, setRelocation] = useState<{ project: Project; state: ProjectRelocationState } | null>(null);
  const registeredWorkBlocked = useLabNavigationBlocked(); const workbenchLocked = (taskCenter || resources || settings || automations || teams) && registeredWorkBlocked;
  const [compactWindow, setCompactWindow] = useState(() => window.matchMedia('(min-width: 761px) and (max-width: 1100px)').matches);
  const [narrowViewport, setNarrowViewport] = useState(() =>
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(max-width: 760px)').matches
      : false,
  );
  const [directoryPreference, setDirectoryPreference] = useState<boolean | null>(readSidebarCollapsed);
  const directoryCollapsed = directoryPreference ?? compactWindow;
  const setDirectoryCollapsed = (value: boolean | ((current: boolean) => boolean)) => {
    const next = typeof value === 'function' ? value(directoryCollapsed) : value;
    setDirectoryPreference(next);
    try { window.localStorage.setItem(SIDEBAR_COLLAPSED_KEY, next ? '1' : '0'); } catch { /* ignore storage errors */ }
  };
  useEffect(() => {
    const media = window.matchMedia('(min-width: 761px) and (max-width: 1100px)');
    const resize = () => setCompactWindow(media.matches);
    media.addEventListener('change', resize); return () => media.removeEventListener('change', resize);
  }, []);
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const media = window.matchMedia('(max-width: 760px)');
    const resize = () => setNarrowViewport(media.matches);
    resize();
    media.addEventListener?.('change', resize);
    return () => media.removeEventListener?.('change', resize);
  }, []);
  const sidebarResize = useBoundaryResize({
    storageKey: SIDEBAR_WIDTH_KEY,
    defaultWidth: 248,
    min: 192,
    max: 432,
    step: 16,
    edge: 'right',
    disabled: directoryCollapsed || narrowViewport,
  });
  const [conversationLocked, setConversationLocked] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [paletteInitialKind, setPaletteInitialKind] = useState<SearchKind>('all');
  const [fileSearchRequest, setFileSearchRequest] = useState<{ scope: string; id: number } | null>(null);
  const fileSearchSequence = useRef(0);
  const [searchNavigation, setSearchNavigation] = useState<{ scope: string; request: ProjectSearchNavigation } | null>(null);
  const searchSequence = useRef(0);
  const [diagnostic, setDiagnostic] = useState<{ busy: boolean; error: boolean; text: string } | null>(null);
  const diagnosticEpoch = useRef(0);
  const navHistoryRef = useRef<{ entries: NavHistoryEntry[]; index: number }>({ entries: [], index: -1 });
  const navRestoringKeyRef = useRef<string | null>(null);
  const [navHistoryFlags, setNavHistoryFlags] = useState({ canBack: false, canForward: false });
  const [monitorScope, setMonitorScope] = useState<{ conversationId?: string; filter: MonitorFilter; view: TaskCenterMonitorSubView }>({ filter: 'all', view: 'monitor' });
  const [taskTarget, setTaskTarget] = useState<string | undefined>(); const [runTarget, setRunTarget] = useState<string | undefined>();
  const chatFocus = useRef<HTMLElement | null>(null);
  const navigation = useDrawer(sidebarOpen, () => setSidebarOpen(false));
  const failure = useCallback((error: ApiError) => {
    if (!activeRef.current) return;
    setConnectionError(error.message);
    if (error.status === 401) {
      setConnection('authentication');
      const desktopRecovering = runtimeRef.current.mode === 'desktop' && runtimeRef.current.desktopState?.state === 'recovering';
      if (!desktopRecovering) setAuthOpen(true);
    }
    else if (error.uncertain) setConnection('disconnected');
  }, [activeRef, runtimeRef]);
  const connected = useCallback(() => { setConnection('connected'); setConnectionError(''); setAuthOpen(false); }, []);
  const command = useCommand(failure);
  const handleSidebarDirectorySelected = useLatest((directory: string) => {
    if (navigationLocked || workbenchLocked || conversationLocked || configurationReturn.continuation) return;
    const targetKey = normalizeDirectoryKey(directory);
    const existing = projects.find(item => normalizeDirectoryKey(item.workspace) === targetKey);
    if (existing) {
      if (current?.project_id === existing.project_id) returnToCurrent();
      else openProject(existing.project_id);
      return;
    }
    register(directory);
  });
  const sidebarPicker = useDirectoryPicker(
    api,
    active && connection === 'connected',
    path => handleSidebarDirectorySelected.current(path),
    failure,
  );
  useEffect(() => {
    if (sidebarPicker.error) {
      publishToast({ id: 'sidebar-directory-picker-error', message: sidebarPicker.error, tone: 'error' });
    }
  }, [sidebarPicker.error]);
  const picking = entryPicking || sidebarPicker.pending;
  const conversationTransitionLocked = conversationLocked || command.locked || bootRestoring;
  const teamInteractionLocked = conversationTransitionLocked || taskCenterPending || picking || !!relocation;
  const appearanceRef = useLatest(appearance);
  const themePreferenceRef = useLatest(preferences.theme);
  const uiZoomRef = useLatest(preferences.uiZoom ?? 1);
  useEffect(() => {
    if (appReadyRef.current) return;
    if (!((loaded && !bootRestoring) || Boolean(connectionError))) return;
    let frame = 0;
    let cancelled = false;
    let attempts = 0;
    const markReady = () => {
      if (cancelled || appReadyRef.current) return;
      const desktopMode = isTauriDesktop();
      const hasRoot = Boolean(document.getElementById('root'));
      const smokeDomReady = hasRoot
        ? Boolean(document.querySelector('#root main') && document.querySelector('#root button'))
        : Boolean(document.querySelector('main') && document.querySelector('button'));
      if (desktopMode && !smokeDomReady && attempts < 120) {
        attempts += 1;
        frame = window.requestAnimationFrame(markReady);
        return;
      }
      appReadyRef.current = true;
      document.documentElement.dataset.appReady = 'true';
      if (desktopMode) {
        void notifyDesktopAppReady({
          theme: appearanceRef.current,
          themePreference: themePreferenceRef.current,
          uiZoom: uiZoomRef.current,
          smokeDomReady,
        }).catch(() => undefined);
      }
    };
    frame = window.requestAnimationFrame(markReady);
    return () => {
      cancelled = true;
      window.cancelAnimationFrame(frame);
    };
  }, [loaded, bootRestoring, connectionError, appearanceRef, themePreferenceRef, uiZoomRef]);
  useEffect(() => {
    if (!active || !token || connection !== 'connected') {
      if (!token) setUnreadAutomationsCount(0);
      return;
    }
    let cancelled = false;
    let controller: AbortController | null = null;
    let fallbackInterval: number | null = null;
    const poll = async () => {
      if (cancelled || document.visibilityState === 'hidden') return;
      controller?.abort();
      const nextController = new AbortController();
      controller = nextController;
      try {
        const response = await automationsApi.list(nextController.signal);
        if (cancelled || nextController.signal.aborted) return;
        const count = Array.isArray(response.items)
          ? response.items.filter(item => Boolean(item.unread)).length
          : 0;
        setUnreadAutomationsCount(count);
      } catch {
        // Ignore 404 or transient network errors gracefully.
      }
    };
    const syncFallbackTimer = (status: ServiceStreamStatus) => {
      if (status === 'live') {
        if (fallbackInterval !== null) {
          window.clearInterval(fallbackInterval);
          fallbackInterval = null;
        }
        return;
      }
      if (fallbackInterval === null) {
        fallbackInterval = window.setInterval(() => { void poll(); }, 30000);
      }
    };
    const unsubscribeAutomations = subscribeServiceEvent('automations', payload => {
      if (cancelled) return;
      if (typeof payload.unread_count === 'number' && Number.isFinite(payload.unread_count)) {
        setUnreadAutomationsCount(Math.max(0, Math.floor(payload.unread_count)));
      }
    });
    const unsubscribeResync = subscribeServiceEvent('resync', () => {
      if (!cancelled) void poll();
    });
    const unsubscribeStatus = subscribeServiceStreamStatus(syncFallbackTimer);
    syncFallbackTimer(getServiceStreamStatus());
    const cancelDeferred = loaded && !bootRestoring
      ? scheduleDeferredCheck(() => { if (!cancelled) void poll(); }, 300)
      : () => {};
    const onFocus = () => {
      if (document.visibilityState !== 'hidden' && getServiceStreamStatus() !== 'live') {
        void poll();
      }
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onFocus);
    return () => {
      cancelled = true;
      cancelDeferred();
      controller?.abort();
      if (fallbackInterval !== null) window.clearInterval(fallbackInterval);
      unsubscribeAutomations();
      unsubscribeResync();
      unsubscribeStatus();
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onFocus);
    };
  }, [active, token, automationsApi, connection, automations, loaded, bootRestoring]);
  useEffect(() => {
    const onAgentUpdatesChanged = (event: Event) => {
      const detail = (event as CustomEvent<{ count?: unknown; names?: unknown }>).detail;
      if (!detail || typeof detail !== 'object') return;
      const count = typeof detail.count === 'number' && Number.isFinite(detail.count)
        ? Math.max(0, Math.floor(detail.count))
        : 0;
      const names = Array.isArray(detail.names)
        ? detail.names.filter((name): name is string => typeof name === 'string' && name.length > 0)
        : [];
      setAgentUpdates({ count, names });
    };
    window.addEventListener('prismlab:agent-updates-changed', onAgentUpdatesChanged);
    return () => {
      window.removeEventListener('prismlab:agent-updates-changed', onAgentUpdatesChanged);
    };
  }, []);
  useEffect(() => {
    if (!active || !token || connection !== 'connected') {
      if (!token) setAgentUpdates({ count: 0, names: [] });
      return;
    }
    if (!loaded || bootRestoring) return;
    let cancelled = false;
    const agentUpdatesApi = new AgentConfigApi(token, undefined, apiOrigin || undefined);
    const applyUpdatesView = (view: { items?: readonly { agent_id: string; update_available?: boolean; latest_version?: string | null }[] }) => {
      const available = (view.items ?? []).filter(
        item => Boolean(item.update_available && item.latest_version),
      );
      const names = available.map(item =>
        isConfigRuntime(item.agent_id) ? RUNTIME[item.agent_id] : item.agent_id,
      );
      setAgentUpdates({ count: available.length, names });
    };
    const cancelDeferred = scheduleDeferredCheck(() => {
      if (cancelled) return;
      void agentUpdatesApi.agentUpdates()
        .then(view => {
          if (cancelled) return;
          applyUpdatesView(view);
          if (view.checked_at === null && !autoCheckedAgentUpdatesRef.current) {
            autoCheckedAgentUpdatesRef.current = true;
            void agentUpdatesApi.checkAgentUpdates(false)
              .then(checked => {
                if (!cancelled) applyUpdatesView(checked);
              })
              .catch(() => {
                // Quiet background check — ignore transient network errors.
              });
          }
        })
        .catch(() => {
          // Ignore unavailable or offline agent updates cache silently.
        });
    }, 600);
    return () => {
      cancelled = true;
      cancelDeferred();
    };
  }, [active, token, apiOrigin, connection, loaded, bootRestoring]);
  // Keep project-wide attention notices, StatusBar activity counts, and Tauri dataset.* metrics active whenever a multi-conversation project is open.
  useAttentionNotices(
    api,
    current?.default_conversation_id ? current.project_id : null,
    active && connection === 'connected' && Boolean(current?.default_conversation_id),
  );
  const enterRef = useRef<(project: ProjectSnapshot) => void>(() => {});
  const refresh = useCallback(async () => {
    if (!token || !activeRef.current) return;
    setRefreshing(true);
    try {
      const page = await api.projects({ includeConversations: true });
      if (apiRef.current !== api || !activeRef.current) return;
      const nextPreloaded: Record<string, ConversationSummary[]> = {};
      for (const item of page.items) {
        if (Array.isArray(item.conversations)) {
          nextPreloaded[item.project_id] = item.conversations;
        }
      }
      setPreloadedConversations(nextPreloaded);
      setProjects(page.items);
      setLoaded(true);
      connected();
      if (!bootRestoredRef.current && !currentRef.current) {
        bootRestoredRef.current = true;
        if (page.items.length > 0) {
          const lastActive = readLastActiveTarget();
          const lastProject = lastActive
            ? page.items.find(item => item.project_id === lastActive.projectId)
            : undefined;
          const fallbackProject = page.items.find(item => item.open) ?? page.items[0];
          const targetProject = lastProject ?? fallbackProject;
          const hiddenSet = new Set(hiddenTabKeysRef.current);
          const candidateConversationId =
            lastProject &&
            lastActive?.conversationId &&
            targetProject.default_conversation_id &&
            (!Array.isArray(targetProject.conversations) ||
              targetProject.conversations.some(conv => conv.conversation_id === lastActive.conversationId))
              ? lastActive.conversationId
              : null;
          const preferredConvId = candidateConversationId ?? targetProject.default_conversation_id ?? 'default';
          const preferredKey = sessionTabKey(targetProject.project_id, preferredConvId);
          let shouldRestore = true;
          let targetConversationId = candidateConversationId;
          if (hiddenSet.has(preferredKey)) {
            const visibleFallback = (targetProject.conversations ?? []).find(
              conv => !conv.archived && !hiddenSet.has(sessionTabKey(targetProject.project_id, conv.conversation_id)),
            );
            if (visibleFallback) {
              targetConversationId = visibleFallback.conversation_id;
            } else {
              shouldRestore = false;
            }
          }
          if (shouldRestore) {
            const restoreEpoch = ++bootRestoreEpoch.current;
            setBootRestoring(true);
            void (async () => {
              try {
                let restored: ProjectSnapshot;
                if (targetConversationId) {
                  try {
                    restored = await api.openConversation(targetProject.project_id, targetConversationId, {
                      command_id: newId('command'),
                    });
                  } catch (convError) {
                    const err = asApiError(convError);
                    if (err.status === 404 || err.status === 400) {
                      restored = await api.openProject(targetProject.project_id, { command_id: newId('command') });
                    } else {
                      throw convError;
                    }
                  }
                } else {
                  restored = await api.openProject(targetProject.project_id, { command_id: newId('command') });
                }
                if (bootRestoreEpoch.current !== restoreEpoch || apiRef.current !== api || !activeRef.current) return;
                enterRef.current(restored);
                setTreeVersion(value => value + 1);
              } catch (restoreError) {
                if (bootRestoreEpoch.current !== restoreEpoch || apiRef.current !== api || !activeRef.current) return;
                failure(asApiError(restoreError));
              } finally {
                if (bootRestoreEpoch.current === restoreEpoch && apiRef.current === api && activeRef.current) setBootRestoring(false);
              }
            })();
          }
        }
      }
    } catch (error) {
      if (apiRef.current !== api || !activeRef.current) return;
      const next = asApiError(error);
      failure(next);
      if (next.status !== 401) setConnection('disconnected');
    } finally {
      if (apiRef.current === api && activeRef.current) setRefreshing(false);
    }
  }, [api, token, connected, failure]);
  useEffect(() => {
    if (!active) return;
    void refresh(); const focus = () => { if (!current && document.visibilityState !== 'hidden') void refresh(); };
    window.addEventListener('focus', focus); return () => window.removeEventListener('focus', focus);
  }, [refresh, current?.project_id, active]);
  useEffect(() => {
    if (!active || !token || connection !== 'connected') return;
    let timer: number | null = null;
    const scheduleRefresh = () => {
      if (timer !== null) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        timer = null;
        if (!mountedRef.current || !activeRef.current) return;
        void refresh();
      }, 250);
    };
    const unsubscribeProjects = subscribeServiceEvent('projects', scheduleRefresh);
    const unsubscribeResync = subscribeServiceEvent('resync', scheduleRefresh);
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      unsubscribeProjects();
      unsubscribeResync();
    };
  }, [active, token, connection, refresh, activeRef]);
  const snapshot = useCallback((project: ProjectSnapshot) => {
    const previousCurrent = currentRef.current;
    const sameActive = Boolean(
      project.conversation_id &&
      previousCurrent &&
      conversationKey(previousCurrent) === conversationKey(project) &&
      BigInt(previousCurrent.version) <= BigInt(project.version),
    );
    const renamed = Boolean(
      sameActive &&
      project.conversation_name &&
      previousCurrent?.conversation_name !== project.conversation_name,
    );
    const coordinatorChanged = Boolean(
      sameActive &&
      (previousCurrent?.coordinator_runtime !== project.coordinator_runtime ||
        previousCurrent?.coordinator_label !== project.coordinator_label),
    );
    setCurrent(previous => previous && conversationKey(previous) === conversationKey(project) && BigInt(previous.version) <= BigInt(project.version) ? project : previous);
    if ((renamed || coordinatorChanged) && project.conversation_id) {
      setPreloadedConversations(previous => {
        const list = previous[project.project_id];
        if (!list) return previous;
        return {
          ...previous,
          [project.project_id]: list.map(item =>
            item.conversation_id === project.conversation_id
              ? {
                ...item,
                ...(project.conversation_name ? { name: project.conversation_name } : {}),
                ...(project.coordinator_runtime !== undefined ? { coordinator_runtime: project.coordinator_runtime } : {}),
                ...(project.coordinator_label !== undefined ? { coordinator_label: project.coordinator_label } : {}),
              }
              : item,
          ),
        };
      });
      if (renamed) setTreeVersion(value => value + 1);
    }
    // Conversation status is local; the Project directory aggregates all teams and must not be replaced by it.
    if (!project.conversation_id) setProjects(previous => previous.map(item => item.project_id === project.project_id ? { ...item, ...project } : item));
  }, [currentRef]);
  function reconnect(value: string) {
    saveToken(value); setConnection(value ? 'connecting' : 'authentication'); setConnectionError('');
    if (value === token && value) void refresh(); else setToken(value);
  }
  useLaunchConnection(reconnect, runtime.mode !== 'desktop');
  const lastDesktopConnectedRef = useRef<string | null>(null);
  useEffect(() => {
    if (runtime.mode !== 'desktop') return;
    if (runtime.desktopState?.state !== 'connected' || !runtime.token) return;
    const key = `${runtime.apiOrigin}\n${runtime.serviceId ?? ''}\n${runtime.token}`;
    const prev = lastDesktopConnectedRef.current;
    lastDesktopConnectedRef.current = key;
    if (prev === null || prev === key) return;
    setConnectionError('');
    setAuthOpen(false);
    setConnection(currentStatus => (currentStatus === 'connected' ? currentStatus : 'connecting'));
    if (prev.split('\n')[0] === runtime.apiOrigin && prev.split('\n')[2] === runtime.token) {
      void refresh();
    }
  }, [runtime.mode, runtime.desktopState?.state, runtime.apiOrigin, runtime.serviceId, runtime.token, refresh]);
  function clearSecondaryViews() {
    setSettings(false);
    setResources(false);
    setAutomations(false);
    setTeams(false);
    setTaskCenter(false);
  }
  function recordExplicitProjectClick(projectId: string) {
    const clicked = projectsRef.current.find(item => item.project_id === projectId);
    if (clicked) {
      lastClickedProjectIdRef.current = clicked.is_scratch ? null : projectId;
      return;
    }
    if (currentRef.current?.project_id === projectId && !currentRef.current.is_scratch) {
      lastClickedProjectIdRef.current = projectId;
      return;
    }
    lastClickedProjectIdRef.current = null;
  }
  function enter(project: ProjectSnapshot) {
    focusConversation.current = conversationKey(project);
    rememberRecentProject(project.project_id);
    saveLastActiveTarget({ projectId: project.project_id, conversationId: project.conversation_id ?? null });
    const openedTabKey = sessionTabKey(project.project_id, project.conversation_id ?? project.default_conversation_id ?? 'default');
    updateHiddenTabKeys(previous => previous.includes(openedTabKey) ? previous.filter(key => key !== openedTabKey) : previous);
    setCurrent(project);
    setSearchNavigation(null);
    clearSecondaryViews();
    setSidebarOpen(false);
    setNavigationLocked(false);
    setEntryRequest(null);
    setCreation(previous => previous?.project?.project_id === project.project_id ? null : previous);
  }
  enterRef.current = enter;
  function pinMaterial(ref: MaterialRef | null) {
    if (!current) return;
    const scope = conversationKey(current);
    if (ref) {
      const key = materialReadingKey(current.project_id, current.conversation_id, ref);
      materialReading.current[scope] ??= {};
      materialReading.current[scope][key] ??= { key, positions: {} };
      setMaterialTabs(previous => ({ ...previous, [scope]: (previous[scope] ?? []).some(item => item.material_id === ref.material_id && item.version === ref.version) ? previous[scope] : [...previous[scope] ?? [], ref] }));
    }
    setPinnedMaterials(previous => { const next = { ...previous }; if (ref) next[scope] = ref; else delete next[scope]; return next; });
  }
  function closePinnedMaterial(ref: MaterialRef) {
    if (!current) return;
    const scope = conversationKey(current); const tabs = materialTabs[scope] ?? [];
    const index = tabs.findIndex(item => item.material_id === ref.material_id && item.version === ref.version);
    if (index < 0) return;
    const remaining = tabs.filter((_, at) => at !== index);
    setMaterialTabs(previous => ({ ...previous, [scope]: remaining }));
    delete materialReading.current[scope]?.[materialReadingKey(current.project_id, current.conversation_id, ref)];
    const active = pinnedMaterials[scope];
    if (active?.material_id === ref.material_id && active.version === ref.version) setPinnedMaterials(previous => {
      const next = { ...previous }; const neighbor = remaining[Math.max(0, index - 1)];
      if (neighbor) next[scope] = neighbor; else delete next[scope]; return next;
    });
  }
  useEffect(() => {
    if (!current || conversationTransitionLocked || focusConversation.current !== conversationKey(current) || focusDraft.current === conversationKey(current)) return;
    const frame = window.requestAnimationFrame(() => {
      const heading = chatFrame.current?.querySelector<HTMLElement>('[data-chat-heading]');
      focusConversation.current = null;
      if (!heading || heading.closest('[hidden], [inert]') || document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      if (chatFrame.current?.contains(document.activeElement) && document.activeElement !== heading) return;
      heading.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [current?.project_id, current?.conversation_id, conversationTransitionLocked, taskCenter, settings, resources, automations, teams]);
  useEffect(() => {
    if (!current || conversationTransitionLocked || taskCenter || settings || resources || automations || teams || focusDraft.current !== conversationKey(current)) return;
    const frame = window.requestAnimationFrame(() => {
      const input = chatFrame.current?.querySelector<HTMLTextAreaElement>('.chat-composer textarea');
      if (input && !input.disabled && !input.closest('[hidden], [inert]')) { input.focus(); if (document.activeElement === input) { input.setSelectionRange(input.value.length, input.value.length); focusDraft.current = null; focusConversation.current = null; } }
    });
    return () => window.cancelAnimationFrame(frame);
  }, [current?.project_id, current?.conversation_id, conversationTransitionLocked, taskCenter, settings, resources, automations, teams, draftFocusRequest]);
  function openProject(id: string) {
    if (!active || command.locked || connection !== 'connected') return;
    transitionSeqRef.current += 1;
    const body = { command_id: newId('command') };
    command.execute(() => apiRef.current.openProject(id, body), next => { enter(next); void refresh(); });
  }
  function register(directory: string) {
    if (!active || command.locked || connection !== 'connected') return;
    const name = directory.split(/[\\/]/).filter(Boolean).at(-1) ?? directory;
    const body = { command_id: newId('command'), workspace: directory, name };
    command.execute(() => apiRef.current.registerProject(body), project => {
      setProjects(previous => previous.some(item => item.project_id === project.project_id) ? previous : [...previous, project]);
      const open = { command_id: newId('command') };
      command.execute(() => apiRef.current.openProject(project.project_id, open), next => { enter(next); void refresh(); });
    });
  }
  function openCreated() {
    const target = creationOpen.current; if (!target || !active || command.locked || connection !== 'connected') return;
    const body = { command_id: target.command_id };
    command.execute(() => apiRef.current.openProject(target.projectId, body), next => { enter(next); void refresh(); });
  }
  function acceptCreation(result: ProjectCreateResult, openCommand: string) {
    setCreation(result);
    if (result.status === 'registered') {
      const project = result.project; setProjects(previous => previous.some(item => item.project_id === project.project_id) ? previous : [...previous, project]);
      creationOpen.current = { projectId: project.project_id, command_id: openCommand };
      const body = { command_id: openCommand };
      command.execute(() => apiRef.current.openProject(project.project_id, body), next => { enter(next); void refresh(); });
    }
  }
  function createDirectory(input: ProjectDirectoryInput) {
    if (!active || command.locked || creation || connection !== 'connected') return;
    const body = { ...input, command_id: newId('command') }; const openCommand = newId('command');
    command.execute(() => apiRef.current.createProject(body), result => acceptCreation(result, openCommand));
  }
  function reconcileCreation() {
    if (!active || command.locked || creation?.status !== 'needs_confirmation' || connection !== 'connected') return;
    const original = creation.command_id; const body = { command_id: newId('command'), expected_workspace: creation.workspace, confirm_existing: true as const }; const openCommand = newId('command');
    command.execute(() => apiRef.current.reconcileProjectCreation(original, body), result => acceptCreation(result, openCommand));
  }
  const switchLocked = !active || picking || navigationLocked || workbenchLocked || conversationLocked || bootRestoring || command.locked || !!configurationReturn.continuation || !!relocation;
  function relocateProject(projectId: string, state: ProjectRelocationState) {
    if (switchLocked || connection !== 'connected') return;
    const project = projects.find(item => item.project_id === projectId);
    if (!project || project.open || !state.pending && !state.available) return;
    setRelocation({ project, state }); setSidebarOpen(false);
  }
  function relocated(view: ProjectRelocationView) {
    setProjects(previous => previous.map(item => item.project_id === view.project.project_id ? { ...item, name: view.project.name, workspace: view.project.workspace } : item));
    void refresh();
  }
  /** Back to the project entry page; mode opens its manual path or new-project form directly. */
  function chooseProject(mode?: ProjectEntryRequest['mode']) { if (!switchLocked) { transitionSeqRef.current += 1; setCurrent(null); clearSecondaryViews(); setSidebarOpen(false); setEntryRequest(mode ? { mode } : null); void refresh(); } }
  function selectProject(projectId: string) {
    recordExplicitProjectClick(projectId);
    if (current?.project_id === projectId) { returnToCurrent(); return; }
    if (!switchLocked) openProject(projectId);
  }
  async function selectConversation(projectId: string, conversationId: string) {
    recordExplicitProjectClick(projectId);
    if (
      current &&
      current.project_id === projectId &&
      (current.conversation_id ?? current.default_conversation_id ?? 'default') === conversationId
    ) {
      returnToCurrent();
      return;
    }
    if (!active || connection !== 'connected' || switchLocked || conversationTransitionLocked) return;
    const seq = ++transitionSeqRef.current;
    setConversationLocked(true);
    try {
      const next = await apiRef.current.openConversation(projectId, conversationId, {
        command_id: newId('command'),
      });
      if (isStaleTransition(seq)) return;
      if (next.project_id !== projectId || (next.conversation_id && next.conversation_id !== conversationId)) {
        throw new ApiError('conversation_scope_mismatch', '打开结果不属于所选对话，请核对后重试。', 409);
      }
      enter(next);
      void refresh();
    } catch (error) {
      if (isStaleTransition(seq)) return;
      const next = asApiError(error);
      failure(next);
      publishToast({ id: 'open-conversation-error', message: next.message, tone: 'error' });
    } finally {
      if (mountedRef.current && transitionSeqRef.current === seq) {
        setConversationLocked(false);
      }
    }
  }
  function upsertPreloadedConversation(projectId: string, item: ConversationSummary) {
    setPreloadedConversations(previous => {
      const existing = previous[projectId] ?? projectsRef.current.find(proj => proj.project_id === projectId)?.conversations ?? [];
      const merged = [
        item,
        ...existing.filter(conv => conv.conversation_id !== item.conversation_id),
      ];
      return { ...previous, [projectId]: merged };
    });
    setTreeVersion(value => value + 1);
  }
  async function quickNewConversation(
    projectId: string,
    handoff?: NewConversationHandoffPayload,
    options?: { bypassNavigationLock?: boolean },
  ) {
    const blocked = options?.bypassNavigationLock
      ? (!active || picking || workbenchLocked || conversationLocked || bootRestoring || command.locked || !!configurationReturn.continuation || !!relocation)
      : switchLocked;
    if (!active || connection !== 'connected' || blocked || conversationTransitionLocked) return;
    const seq = ++transitionSeqRef.current;
    setConversationLocked(true);
    let createdConversation: ConversationSummary | null = null;
    try {
      const created = await apiRef.current.createConversation(projectId, {
        command_id: newId('command'),
        name: '新对话',
      });
      if (isStaleTransition(seq)) return;
      if (created.project_id !== projectId) {
        throw new ApiError('conversation_scope_mismatch', '创建结果不属于当前项目，请核对后重试。', 409);
      }
      createdConversation = created;
      upsertPreloadedConversation(projectId, created);
      const next = await apiRef.current.openConversation(projectId, created.conversation_id, {
        command_id: newId('command'),
      });
      if (isStaleTransition(seq)) return;
      if (next.project_id !== projectId || (next.conversation_id && next.conversation_id !== created.conversation_id)) {
        throw new ApiError('conversation_scope_mismatch', '打开结果不属于新建对话，请核对后重试。', 409);
      }
      const scope = conversationKey(next);
      if (handoff?.sourceReference) {
        updateComposerDraft(scope, previous => (previous ? previous : `${handoff.sourceReference}\n\n`));
      }
      focusDraft.current = scope;
      enter(next);
      setDraftFocusRequest(value => value + 1);
      void refresh();
    } catch (error) {
      if (isStaleTransition(seq)) return;
      const next = asApiError(error);
      failure(next);
      if (createdConversation) {
        void refresh();
        publishToast({
          id: 'quick-new-conversation-error',
          message: `新对话「${createdConversation.name}」已创建，但未能自动打开（${next.message}），请在左侧列表中打开。`,
          tone: 'error',
        });
      } else {
        publishToast({ id: 'quick-new-conversation-error', message: next.message, tone: 'error' });
      }
    } finally {
      if (mountedRef.current && transitionSeqRef.current === seq) {
        setConversationLocked(false);
      }
    }
  }
  async function quickNewScratchConversation(
    handoff?: NewConversationHandoffPayload,
    options?: { bypassNavigationLock?: boolean },
  ) {
    const blocked = options?.bypassNavigationLock
      ? (!active || picking || workbenchLocked || conversationLocked || bootRestoring || command.locked || !!configurationReturn.continuation || !!relocation)
      : switchLocked;
    if (!active || connection !== 'connected' || blocked || conversationTransitionLocked) return;
    const seq = ++transitionSeqRef.current;
    setConversationLocked(true);
    try {
      const result = await apiRef.current.openScratchProject({
        command_id: newId('command'),
        create_conversation: true,
        name: '新对话',
      });
      if (isStaleTransition(seq)) return;
      const projectId = result.project.project_id;
      const targetConversationId = result.conversation?.conversation_id ?? result.project.default_conversation_id;
      const next = targetConversationId
        ? await apiRef.current.openConversation(projectId, targetConversationId, { command_id: newId('command') })
        : await apiRef.current.openProject(projectId, { command_id: newId('command') });
      if (isStaleTransition(seq)) return;
      const scope = conversationKey(next);
      if (handoff?.sourceReference) {
        updateComposerDraft(scope, previous => (previous ? previous : `${handoff.sourceReference}\n\n`));
      }
      focusDraft.current = scope;
      enter(next);
      setDraftFocusRequest(value => value + 1);
      void refresh();
    } catch (error) {
      if (isStaleTransition(seq)) return;
      const next = asApiError(error);
      failure(next);
      publishToast({ id: 'quick-new-scratch-conversation-error', message: next.message, tone: 'error' });
    } finally {
      if (mountedRef.current && transitionSeqRef.current === seq) {
        setConversationLocked(false);
      }
    }
  }
  async function handleSmartNewConversation() {
    const targetProjectId = lastClickedProjectIdRef.current;
    const targetProject = targetProjectId
      ? projectsRef.current.find(item => item.project_id === targetProjectId && !item.is_scratch)
      : undefined;
    if (targetProject) {
      await quickNewConversation(targetProject.project_id);
    } else {
      await quickNewScratchConversation();
    }
  }
  async function handleStartWithPreset(preset: TeamPreset) {
    if (!active || connection !== 'connected' || switchLocked || conversationTransitionLocked) return;
    const seq = ++transitionSeqRef.current;
    setConversationLocked(true);
    let createdProjectId: string | null = null;
    let createdConversationId: string | null = null;
    const initialName = preset.name.trim() || '新对话';
    try {
      const targetProjectId = lastClickedProjectIdRef.current;
      const targetProject = targetProjectId
        ? projectsRef.current.find(item => item.project_id === targetProjectId && !item.is_scratch)
        : undefined;
      if (targetProject) {
        const created = await apiRef.current.createConversation(targetProject.project_id, {
          command_id: newId('command'),
          name: initialName,
        });
        if (isStaleTransition(seq)) return;
        if (created.project_id !== targetProject.project_id) {
          throw new ApiError('conversation_scope_mismatch', '创建结果不属于当前项目，请核对后重试。', 409);
        }
        createdProjectId = targetProject.project_id;
        createdConversationId = created.conversation_id;
        upsertPreloadedConversation(createdProjectId, created);
      } else {
        const scratchResult = await apiRef.current.openScratchProject({
          command_id: newId('command'),
          create_conversation: true,
          name: initialName,
        });
        if (isStaleTransition(seq)) return;
        createdProjectId = scratchResult.project.project_id;
        createdConversationId =
          scratchResult.conversation?.conversation_id ??
          scratchResult.project.default_conversation_id ??
          null;
      }

      const opened = createdConversationId
        ? await apiRef.current.openConversation(createdProjectId, createdConversationId, {
            command_id: newId('command'),
          })
        : await apiRef.current.openProject(createdProjectId, { command_id: newId('command') });
      if (isStaleTransition(seq)) return;

      let finalSnapshot = opened;
      try {
        const applied = await teamPresetsApi.applyToConversation(
          createdProjectId,
          newId('command'),
          preset.id,
          createdConversationId,
        );
        if (isStaleTransition(seq)) return;
        try {
          finalSnapshot = createdConversationId
            ? await apiRef.current.openConversation(createdProjectId, createdConversationId, {
                command_id: newId('command'),
              })
            : await apiRef.current.openProject(createdProjectId, { command_id: newId('command') });
        } catch {
          // Keep the opened snapshot if follow-up refresh transiently fails.
        }
        if (applied.notices?.length) {
          publishToast({
            id: 'team-preset-applied-notice',
            message: `已应用团队预设「${preset.name}」：${applied.notices.join('；')}`,
            tone: 'info',
            durationMs: 3600,
          });
        } else {
          publishToast({
            id: 'team-preset-applied',
            message: `已使用团队预设「${preset.name}」开始新对话`,
            tone: 'success',
            durationMs: 2800,
          });
        }
      } catch (applyError) {
        if (isStaleTransition(seq)) return;
        const err = asApiError(applyError);
        publishToast({
          id: 'team-preset-apply-error',
          message: `已创建新对话，但未能应用团队预设「${preset.name}」（${err.message}）`,
          tone: 'warning',
          durationMs: 4200,
        });
      }

      if (isStaleTransition(seq)) return;
      const scope = conversationKey(finalSnapshot);
      focusDraft.current = scope;
      enter(finalSnapshot);
      setDraftFocusRequest(value => value + 1);
      void refresh();
    } catch (error) {
      if (isStaleTransition(seq)) return;
      const next = asApiError(error);
      failure(next);
      publishToast({ id: 'team-preset-start-error', message: next.message, tone: 'error' });
    } finally {
      if (mountedRef.current && transitionSeqRef.current === seq) {
        setConversationLocked(false);
      }
    }
  }
  const pendingForkRef = useRef<{ key: string; commandId: string } | null>(null);
  const forkInFlightRef = useRef(false);
  async function forkConversation(
    projectId: string,
    conversationId: string,
    request?: ConversationForkRequest,
  ) {
    if (forkInFlightRef.current || !active || connection !== 'connected' || switchLocked || conversationTransitionLocked) return;
    forkInFlightRef.current = true;
    const seq = ++transitionSeqRef.current;
    setConversationLocked(true);
    let createdFork: ConversationSummary | null = null;
    const sourceMessageId = sanitizeForkSourceMessageId(request?.sourceMessageId);
    const sourceLabel = formatForkSourceLabel(request?.sourceLabel ?? request?.excerpt);
    const intentKey = `${projectId}|${conversationId}|${sourceMessageId ?? ''}|${sourceLabel ?? ''}`;
    const forkCommandId =
      pendingForkRef.current?.key === intentKey ? pendingForkRef.current.commandId : newId('command');
    pendingForkRef.current = { key: intentKey, commandId: forkCommandId };
    try {
      const created = await apiRef.current.forkConversation(projectId, conversationId, {
        command_id: forkCommandId,
        ...(sourceMessageId ? { source_message_id: sourceMessageId } : {}),
        ...(sourceLabel ? { source_label: sourceLabel } : {}),
      });
      if (created.project_id === projectId) {
        pendingForkRef.current = null;
      }
      if (isStaleTransition(seq)) return;
      if (created.project_id !== projectId) {
        throw new ApiError('conversation_scope_mismatch', '分叉结果不属于当前项目，请核对后重试。', 409);
      }
      createdFork = created;
      upsertPreloadedConversation(projectId, created);
      const next = await apiRef.current.openConversation(projectId, created.conversation_id, {
        command_id: newId('command'),
      });
      if (isStaleTransition(seq)) return;
      if (next.project_id !== projectId || (next.conversation_id && next.conversation_id !== created.conversation_id)) {
        throw new ApiError('conversation_scope_mismatch', '打开结果不属于新建分支对话，请核对后重试。', 409);
      }
      const scope = conversationKey(next);
      const parentTitle =
        currentRef.current?.project_id === projectId && (currentRef.current.conversation_id ?? 'default') === conversationId
          ? (currentRef.current.conversation_name ?? currentRef.current.name)
          : (preloadedConversations[projectId]?.find(item => item.conversation_id === conversationId)?.name ?? '原对话');
      const seededQuote = buildForkDraftQuote(parentTitle, request?.excerpt);
      if (seededQuote) {
        updateComposerDraft(scope, previous => (previous ? previous : seededQuote));
      }
      focusDraft.current = scope;
      enter(next);
      setDraftFocusRequest(value => value + 1);
      void refresh();
      publishToast({
        id: 'fork-conversation-ok',
        message: '已创建独立分支对话（独立原生会话，修改与删除不影响原对话）',
        tone: 'success',
        durationMs: 3200,
      });
    } catch (error) {
      if (isStaleTransition(seq)) return;
      const next = asApiError(error);
      if (!next.uncertain) {
        pendingForkRef.current = null;
      }
      failure(next);
      if (createdFork) {
        void refresh();
        publishToast({
          id: 'fork-conversation-error',
          message: `分支对话「${createdFork.name}」已创建，但未能自动打开（${next.message}），请在左侧列表中打开。`,
          tone: 'error',
        });
      } else {
        publishToast({ id: 'fork-conversation-error', message: next.message, tone: 'error' });
      }
    } finally {
      forkInFlightRef.current = false;
      if (mountedRef.current && transitionSeqRef.current === seq) {
        setConversationLocked(false);
      }
    }
  }
  async function renameConversation(projectId: string, conversationId: string, name: string) {
    if (!active || connection !== 'connected') {
      throw new ApiError('disconnected', '本地服务未连接，请稍后重试。', 0);
    }
    try {
      const summary = await apiRef.current.renameConversation(projectId, conversationId, {
        command_id: newId('command'),
        name,
      });
      setCurrent(previous =>
        previous &&
        previous.project_id === projectId &&
        (previous.conversation_id ?? 'default') === conversationId
          ? { ...previous, conversation_name: summary.name }
          : previous,
      );
      void refresh();
    } catch (error) {
      const next = asApiError(error);
      failure(next);
      publishToast({ id: 'rename-conversation-error', message: next.message, tone: 'error' });
      throw next;
    }
  }
  async function setConversationFlags(projectId: string, conversationId: string, flags: ConversationFlagsPatch) {
    if (!active || connection !== 'connected') {
      throw new ApiError('disconnected', '本地服务未连接，请稍后重试。', 0);
    }
    try {
      const updated = await apiRef.current.setConversationFlags(projectId, conversationId, flags);
      setPreloadedConversations(previous => {
        const list = previous[projectId];
        if (!list) return previous;
        return {
          ...previous,
          [projectId]: list.map(item =>
            item.conversation_id === conversationId
              ? { ...item, pinned: updated.pinned, archived: updated.archived }
              : item,
          ),
        };
      });
      void refresh();
    } catch (error) {
      const next = asApiError(error);
      failure(next);
      publishToast({ id: 'conversation-flags-error', message: next.message, tone: 'error' });
      throw next;
    }
  }
  async function deleteConversation(projectId: string, conversationId: string, name: string) {
    if (!active || connection !== 'connected') {
      throw new ApiError('disconnected', '本地服务未连接，请稍后重试。', 0);
    }
    setConversationLocked(true);
    try {
      const result = await apiRef.current.deleteConversation(projectId, conversationId);
      if (result?.deleted !== true) {
        throw new ApiError('delete_conversation_unconfirmed', '删除失败，请重试', 500);
      }
      setPreloadedConversations(previous => {
        const list = previous[projectId];
        if (!list) return previous;
        return {
          ...previous,
          [projectId]: list.filter(item => item.conversation_id !== conversationId),
        };
      });
      setRecentConversations(previous =>
        previous.filter(
          item => !(item.project_id === projectId && (item.conversation_id ?? 'default') === conversationId),
        ),
      );
      const deletedTabKey = sessionTabKey(projectId, conversationId);
      updateHiddenTabKeys(previous => previous.includes(deletedTabKey) ? previous.filter(key => key !== deletedTabKey) : previous);
      const deletingActive =
        currentRef.current &&
        currentRef.current.project_id === projectId &&
        (currentRef.current.conversation_id ?? currentRef.current.default_conversation_id ?? 'default') === conversationId;
      if (deletingActive) {
        const nextId = result.remaining_conversation_ids?.[0];
        if (nextId) {
          try {
            const next = await apiRef.current.openConversation(projectId, nextId, { command_id: newId('command') });
            if (activeRef.current) enter(next);
          } catch {
            if (activeRef.current) setCurrent(null);
          }
        } else {
          setCurrent(null);
          setTaskCenter(false);
        }
      }
      setTreeVersion(value => value + 1);
      void refresh();
      publishToast({ id: 'delete-conversation-ok', message: `已删除对话「${name}」`, tone: 'success', durationMs: 2600 });
    } catch (error) {
      const next = asApiError(error);
      failure(next);
      publishToast({ id: 'delete-conversation-error', message: next.message, tone: 'error' });
      throw next;
    } finally {
      setConversationLocked(false);
    }
  }
  function openTaskCenter(
    tab: TaskCenterTab = 'tasks',
    options?: {
      taskId?: string;
      runId?: string;
      monitorView?: TaskCenterMonitorSubView;
      attention?: boolean;
      materialsSubView?: TaskCenterMaterialsSubView;
    },
  ) {
    const blocked = tab === 'tasks'
      ? (teamInteractionLocked || workbenchLocked)
      : (navigationLocked || teamInteractionLocked || workbenchLocked);
    if (blocked) return;
    if (configurationReturn.continuation?.surface === 'workbench' && tab === 'tasks') {
      returnToCurrent();
      return;
    }
    if (!taskCenter) chatFocus.current = document.activeElement as HTMLElement | null;
    if (options?.taskId !== undefined || tab === 'tasks') {
      setTaskTarget(options?.taskId);
      setRunTarget(options?.runId);
    }
    if (tab === 'monitor') {
      setMonitorScope(previous => ({
        conversationId: options?.attention && current ? current.conversation_id : undefined,
        filter: options?.attention ? 'attention' : 'all',
        view: options?.monitorView ?? previous.view,
      }));
    }
    if (tab === 'materials' && options?.materialsSubView) {
      setMaterialsSubView(options.materialsSubView);
    }
    setTaskCenterTab(tab);
    clearSecondaryViews();
    setTaskCenter(true);
    setSidebarOpen(false);
  }
  function openTaskManagement(taskId?: string, runId?: string) {
    openTaskCenter('tasks', { taskId, runId });
  }
  function openWorkbench(view: WorkbenchView) {
    if (view === 'customization') openTaskCenter('plans');
    else if (view === 'sessions') openTaskCenter('materials', { materialsSubView: 'sessions' });
    else if (view === 'workspace') openTaskCenter('materials', { materialsSubView: 'workspace' });
    else openTaskCenter('tasks');
  }
  function openMonitor(attention = false, view: TaskCenterMonitorSubView = 'monitor') {
    openTaskCenter('monitor', { attention, monitorView: view });
  }
  function openAutomations() {
    if (navigationLocked || teamInteractionLocked || workbenchLocked) return;
    if (!automations && !chatHidden) chatFocus.current = document.activeElement as HTMLElement | null;
    clearSecondaryViews();
    setAutomations(true);
    setSidebarOpen(false);
  }
  function openTeams() {
    if (navigationLocked || teamInteractionLocked || workbenchLocked) return;
    if (!teams && !chatHidden) chatFocus.current = document.activeElement as HTMLElement | null;
    clearSecondaryViews();
    setTeams(true);
    setSidebarOpen(false);
  }
  function openMonitoredConversation(id: string, taskId?: string, attention?: MonitorAttention | 'all') {
    if (!current || !active || connection !== 'connected' || navigationLocked || conversationTransitionLocked) return;
    if (id === current.conversation_id) { if (taskId) openTaskManagement(taskId); else { returnToCurrent(!attention); if (attention) setAttentionRequest({ scope: conversationKey(current), id: ++attentionSequence.current, kind: attention }); } return; }
    if (configurationReturn.continuation) return;
    const projectId = current.project_id; const body = { command_id: newId('command') };
    command.execute(async () => {
      const next = await apiRef.current.openConversation(projectId, id, body);
      if (next.project_id !== projectId || next.conversation_id !== id) throw new ApiError('conversation_scope_mismatch', '打开结果不属于所选对话，请重新核对。', 409);
      return next;
    }, next => { enter(next); if (attention) setAttentionRequest({ scope: conversationKey(next), id: ++attentionSequence.current, kind: attention }); if (taskId) { setTaskTarget(taskId); setRunTarget(undefined); setTaskCenterTab('tasks'); clearSecondaryViews(); setTaskCenter(true); } });
  }
  function openResources() {
    if (navigationLocked || teamInteractionLocked || workbenchLocked) return false;
    clearSecondaryViews(); setResources(true); setSidebarOpen(false); return true;
  }
  function useResource(selection: ResourceSelection) {
    if (!current || navigationLocked || teamInteractionLocked || workbenchLocked) return { error: '当前对话正在处理其他操作，请稍后再选择资源。' };
    if (selection.reference && !draftReferences.addResource(selection.reference)) return { error: '每条消息最多附 16 个资源提议。' };
    const scope = conversationKey(current);
    updateComposerDraft(scope, previous => insertResourceDraft(previous, selection));
    setResources(false); focusDraft.current = scope; setDraftFocusRequest(value => value + 1);
  }
  function returnToCurrent(focusInput = true) {
    const workbenchReturn = focusInput && configurationReturn.continuation?.surface === 'workbench';
    const resumingConfiguration = focusInput && configurationReturn.resume();
    if (current && focusInput && !resumingConfiguration) {
      focusDraft.current = conversationKey(current);
      setDraftFocusRequest(value => value + 1);
    } else {
      focusDraft.current = null;
    }
    chatFocus.current = null;
    clearSecondaryViews();
    if (workbenchReturn && resumingConfiguration) {
      setTaskCenterTab('tasks');
      setTaskCenter(true);
    }
    setSidebarOpen(false);
  }
  const navDisabled = navigationLocked || teamInteractionLocked || workbenchLocked;
  const chatHidden = settings || taskCenter || resources || automations || teams;
  const sidebarRoute: SidebarRoute = settings
    ? 'settings'
    : resources
      ? 'resources'
      : automations
        ? 'automations'
        : teams
          ? 'teams'
          : taskCenter
            ? 'task-center'
            : current
              ? 'chat'
              : 'entry';
  useEffect(() => {
    if (!chatHidden && chatFocus.current) {
      const target = chatFocus.current.isConnected && !chatFocus.current.closest('[hidden], [inert]') ? chatFocus.current : document.querySelector<HTMLElement>('[data-chat-focus]');
      target?.focus(); chatFocus.current = null;
    }
  }, [chatHidden]);
  // User-level settings are reachable with or without an open Project; an unresolved chat command or an open chat dialog
  // keeps navigation locked. A navigation request learns whether it was followed.
  function openSetting(id?: string, runtime: string | null = null) {
    if (navigationLocked || teamInteractionLocked || workbenchLocked) return false;
    if (!settings) {
      preSettingsRouteRef.current = {
        route: sidebarRoute,
        taskCenterTab,
        monitorView: monitorScope.view,
        materialsSubView,
      };
    }
    setSettingsInitialRuntime(runtime);
    setSettingsLocation(id ? { id, request: ++settingsSequence.current } : undefined);
    clearSecondaryViews();
    setSettings(true);
    setSidebarOpen(false);
    return true;
  }
  function openSettings() { return openSetting(); }
  function closeSettings() {
    if (!settings || navDisabled) return;
    setSettingsInitialRuntime(null);
    if (configurationReturn.continuation) {
      returnToCurrent();
      return;
    }
    const previous = preSettingsRouteRef.current;
    preSettingsRouteRef.current = null;
    if (!previous || previous.route === 'chat') {
      returnToCurrent();
      return;
    }
    if (previous.route === 'entry') {
      clearSecondaryViews();
      return;
    }
    if (previous.route === 'automations') {
      clearSecondaryViews();
      setAutomations(true);
      return;
    }
    if (previous.route === 'teams') {
      clearSecondaryViews();
      setTeams(true);
      return;
    }
    if (previous.route === 'resources') {
      clearSecondaryViews();
      setResources(true);
      return;
    }
    if (previous.route === 'task-center') {
      setTaskCenterTab(previous.taskCenterTab);
      setMonitorScope(prev => ({ ...prev, view: previous.monitorView }));
      setMaterialsSubView(previous.materialsSubView);
      clearSecondaryViews();
      setTaskCenter(true);
      return;
    }
    returnToCurrent();
  }
  useNavigationRequests(id => id === CHANNEL_SETTINGS ? openSetting('agent-config') : id === 'resource-library' ? openResources() : false);
  function hasBlockingOverlay() {
    const hasLayout = document.body.getClientRects().length > 0;
    return [...document.querySelectorAll<HTMLElement>('dialog[open], [role="dialog"], [role="menu"]')]
      .some(node => !node.closest('[hidden], [inert]') && (node.getClientRects().length > 0 || (!hasLayout && getComputedStyle(node).display !== 'none')));
  }
  const closeSettingsLatest = useLatest(() => closeSettings());
  useEffect(() => {
    if (!settings) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.key !== 'Escape'
        || event.defaultPrevented
        || event.isComposing
        || event.keyCode === 229
      ) {
        return;
      }
      if (hasBlockingOverlay()) return;
      if (document.querySelector('.app-settings-takeover .settings-rail')) return;
      const targetNode = event.target instanceof Element ? event.target : document.activeElement;
      if (targetNode) {
        if (targetNode.closest('select, textarea, [contenteditable="true"], [contenteditable=""]')) return;
        if (targetNode instanceof HTMLInputElement && targetNode.value.length > 0) return;
      }
      event.preventDefault();
      closeSettingsLatest.current();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [settings, closeSettingsLatest]);
  const currentProjectId = current?.project_id ?? null;
  const currentProjectIdRef = useLatest(currentProjectId);
  const currentConversationId = current?.conversation_id ?? null;

  function openChatWorkspaceLayout(action: WorkspaceLayoutAction) {
    if (!current || navDisabled) return;
    if (chatHidden) {
      returnToCurrent(false);
      window.requestAnimationFrame(() => { requestWorkspaceLayout(action); });
    } else {
      requestWorkspaceLayout(action);
    }
  }
  function openWorkspaceFullTextSearch() {
    if (!current || navDisabled) return;
    const scope = conversationKey(current);
    const id = ++fileSearchSequence.current;
    setFileSearchRequest({ scope, id });
    openChatWorkspaceLayout('files');
  }
  function showPalette(initialKind: SearchKind = 'all') {
    if (!active || navigationLocked || teamInteractionLocked || workbenchLocked || command.locked || hasBlockingOverlay()) return;
    setPaletteInitialKind(initialKind);
    setPaletteOpen(true);
  }
  function applyHistoryRoute(entry: NavHistoryEntry) {
    const { route } = entry;
    setSidebarOpen(false);
    if (route === 'entry') {
      setCurrent(null);
      clearSecondaryViews();
      return;
    }
    if (route === 'settings') {
      clearSecondaryViews();
      setSettings(true);
      return;
    }
    if (route === 'resources') {
      clearSecondaryViews();
      setResources(true);
      return;
    }
    if (route === 'automations') {
      clearSecondaryViews();
      setAutomations(true);
      return;
    }
    if (route === 'teams') {
      clearSecondaryViews();
      setTeams(true);
      return;
    }
    if (
      route === 'task-center'
      || route === 'tasks'
      || route === 'monitor'
      || route === 'usage'
      || route === 'templates'
      || route === 'materials'
      || route === 'sessions'
      || route === 'workspace'
    ) {
      const nextTab: TaskCenterTab =
        route === 'task-center'
          ? (entry.taskCenterTab ?? 'tasks')
          : route === 'monitor' || route === 'usage'
            ? 'monitor'
            : route === 'templates'
              ? 'plans'
              : route === 'materials' || route === 'sessions' || route === 'workspace'
                ? 'materials'
                : 'tasks';
      setTaskCenterTab(nextTab);
      if (nextTab === 'monitor') {
        const nextMonitorView: TaskCenterMonitorSubView =
          route === 'usage' ? 'usage' : route === 'monitor' ? 'monitor' : (entry.monitorView ?? 'monitor');
        setMonitorScope(previous => ({ ...previous, view: nextMonitorView }));
      } else if (nextTab === 'materials') {
        const nextMaterialsSub: TaskCenterMaterialsSubView =
          route === 'sessions'
            ? 'sessions'
            : route === 'workspace'
              ? 'workspace'
              : route === 'materials'
                ? 'shared'
                : (entry.materialsSubView ?? 'shared');
        setMaterialsSubView(nextMaterialsSub);
      }
      clearSecondaryViews();
      setTaskCenter(true);
      return;
    }
    clearSecondaryViews();
  }
  useEffect(() => {
    if (!loaded || bootRestoring) return;
    const entry: NavHistoryEntry = {
      route: sidebarRoute,
      projectId: currentProjectId,
      conversationId: currentConversationId,
      ...(sidebarRoute === 'task-center'
        ? { taskCenterTab, monitorView: monitorScope.view, materialsSubView }
        : {}),
    };
    const key = navHistoryKey(entry);
    if (navRestoringKeyRef.current === key) {
      navRestoringKeyRef.current = null;
      return;
    }
    navRestoringKeyRef.current = null;
    const history = navHistoryRef.current;
    const currentEntry = history.index >= 0 ? history.entries[history.index] : null;
    if (currentEntry && navHistoryKey(currentEntry) === key) return;
    const nextEntries = [...history.entries.slice(0, history.index + 1), entry].slice(-MAX_NAV_HISTORY);
    const nextIndex = nextEntries.length - 1;
    navHistoryRef.current = { entries: nextEntries, index: nextIndex };
    setNavHistoryFlags({ canBack: nextIndex > 0, canForward: false });
  }, [loaded, bootRestoring, sidebarRoute, currentProjectId, currentConversationId, taskCenterTab, monitorScope.view, materialsSubView]);
  const stepNavigationHistory = useLatest(async (direction: -1 | 1) => {
    if (!active || navDisabled || switchLocked || command.locked || !!configurationReturn.continuation) return;
    const history = navHistoryRef.current;
    const previousIndex = history.index;
    const nextIndex = previousIndex + direction;
    if (nextIndex < 0 || nextIndex >= history.entries.length) return;
    const target = history.entries[nextIndex];
    const targetKey = navHistoryKey(target);
    const sameProject = target.projectId === currentProjectId;
    const sameConversation = sameProject && target.conversationId === currentConversationId;
    if (!target.projectId || sameConversation) {
      navHistoryRef.current = { entries: history.entries, index: nextIndex };
      navRestoringKeyRef.current = targetKey;
      setNavHistoryFlags({ canBack: nextIndex > 0, canForward: nextIndex < history.entries.length - 1 });
      applyHistoryRoute(target);
      return;
    }
    if (connection !== 'connected' || conversationTransitionLocked) return;
    navHistoryRef.current = { entries: history.entries, index: nextIndex };
    navRestoringKeyRef.current = targetKey;
    setNavHistoryFlags({ canBack: nextIndex > 0, canForward: nextIndex < history.entries.length - 1 });
    setConversationLocked(true);
    try {
      const next = target.conversationId
        ? await apiRef.current.openConversation(target.projectId, target.conversationId, { command_id: newId('command') })
        : await apiRef.current.openProject(target.projectId, { command_id: newId('command') });
      if (!activeRef.current) return;
      enter(next);
      if (target.route !== 'chat') applyHistoryRoute(target);
      void refresh();
    } catch (error) {
      navHistoryRef.current = { entries: history.entries, index: previousIndex };
      navRestoringKeyRef.current = null;
      setNavHistoryFlags({ canBack: previousIndex > 0, canForward: previousIndex < history.entries.length - 1 });
      const nextError = asApiError(error);
      failure(nextError);
      publishToast({ id: 'history-nav-error', message: nextError.message, tone: 'error' });
    } finally {
      setConversationLocked(false);
    }
  });
  const shortcuts = useLatest((id: ShortcutId) => {
    if (id === 'zoomIn') { stepUiZoom(UI_ZOOM_STEP); return; }
    if (id === 'zoomOut') { stepUiZoom(-UI_ZOOM_STEP); return; }
    if (id === 'zoomReset') { resetUiZoom(); return; }
    if (!active || navigationLocked || teamInteractionLocked || workbenchLocked || command.locked || (hasBlockingOverlay() && id !== 'cycleEffort')) return;
    if (id === 'search') showPalette('all');
    else if (id === 'quickOpenFile') {
      if (current) showPalette('file');
    }
    else if (id === 'workspaceSearch') {
      if (current) openWorkspaceFullTextSearch();
    }
    else if (id === 'settings') openSettings();
    else if (id === 'sidebar') setDirectoryCollapsed(value => !value);
    else if (id === 'newConversation') {
      if (connection === 'connected') {
        void handleSmartNewConversation();
      }
    }
    else if (id === 'context' && current && !chatHidden) toggleContextPanel();
    else if ((id === 'modelPicker' || id === 'cycleEffort' || id === 'toggleMode') && current && !chatHidden) {
      dispatchComposerShortcut(id);
    }
  });
  useShortcutCheatsheetKey(
    () => setShortcutsOpen(value => !value),
    !active || paletteOpen || authOpen || taskCenterPending || !!relocation || (!shortcutsOpen && hasBlockingOverlay()),
  );
  useEffect(() => {
    let composing = false;
    const start = () => { composing = true; }; const end = () => { composing = false; };
    const key = (event: KeyboardEvent) => {
      if (composing || document.visibilityState === 'hidden') return;
      if (
        event.altKey
        && !event.ctrlKey
        && !event.metaKey
        && !event.shiftKey
        && (event.key === 'ArrowLeft' || event.key === 'ArrowRight')
        && !event.repeat
        && !event.defaultPrevented
        && !event.isComposing
        && event.keyCode !== 229
      ) {
        if (isEditableTarget(event.target) || isCanvasFocused(event.target) || hasBlockingOverlay()) return;
        event.preventDefault();
        void stepNavigationHistory.current(event.key === 'ArrowLeft' ? -1 : 1);
        return;
      }
      if (event.defaultPrevented) return;
      const id = matchShortcut(event);
      if (!id || id === 'find' || id === 'studioPaneToggle' || id === 'shortcutsHelp') return;
      if (id === 'quickOpenFile' && (!currentRef.current || isEditableTarget(event.target))) return;
      if (id === 'workspaceSearch' && !currentRef.current) return;
      if (hasBlockingOverlay() && id !== 'zoomIn' && id !== 'zoomOut' && id !== 'zoomReset' && id !== 'cycleEffort') return;
      event.preventDefault(); shortcuts.current(id);
    };
    document.addEventListener('keydown', key); document.addEventListener('compositionstart', start, true); document.addEventListener('compositionend', end, true);
    return () => { document.removeEventListener('keydown', key); document.removeEventListener('compositionstart', start, true); document.removeEventListener('compositionend', end, true); };
  }, [shortcuts, stepNavigationHistory, currentRef]);
  useEffect(() => {
    installDesktopDrop();
    const onHover = (event: Event) => {
      const detail = (event as CustomEvent<DesktopDropHover>).detail;
      if (detail) setDropHover(detail);
    };
    window.addEventListener(DESKTOP_DROP_HOVER, onHover);
    return () => window.removeEventListener(DESKTOP_DROP_HOVER, onHover);
  }, []);
  const handleDesktopDropFilesFallback = useLatest((detail: DesktopDropFilesResult) => {
    if (!detail.errors.length) return;
    const outsideActiveChat = !current || sidebarRoute !== 'chat' || teamInteractionLocked || !active || connection !== 'connected';
    const errorsOnly = detail.workspaceFiles.length === 0 && detail.uploaded.length === 0;
    if (!outsideActiveChat && !errorsOnly) return;
    const errorMessages = detail.errors.map(err => (err.name ? `${err.name}（${err.message}）` : err.message));
    publishToast({
      id: 'desktop-drop-files-error',
      message: `部分文件未能附加：${errorMessages.join('、')}`,
      tone: 'error',
      durationMs: 4200,
    });
  });
  useEffect(() => {
    const onDropFiles = (event: Event) => {
      const detail = (event as CustomEvent<DesktopDropFilesResult>).detail;
      if (detail) handleDesktopDropFilesFallback.current(detail);
    };
    window.addEventListener(DESKTOP_DROP_FILES, onDropFiles);
    return () => window.removeEventListener(DESKTOP_DROP_FILES, onDropFiles);
  }, [handleDesktopDropFilesFallback]);
  const handleDroppedFolder = useLatest((path: string) => {
    if (!active || connection !== 'connected') {
      publishToast({ id: 'desktop-drop-folder', message: '本地服务未连接，暂时无法切换或登记项目目录。', tone: 'error' });
      return;
    }
    if (switchLocked) {
      publishToast({ id: 'desktop-drop-folder', message: '当前有未完成的操作，完成后再拖入项目目录。', tone: 'info' });
      return;
    }
    const targetKey = normalizeDirectoryKey(path);
    const match = projects.find(item => normalizeDirectoryKey(item.workspace) === targetKey);
    if (match) {
      if (current?.project_id === match.project_id) {
        returnToCurrent();
        publishToast({ id: 'desktop-drop-folder', message: `已在当前项目「${match.name}」中`, tone: 'info' });
      } else {
        openProject(match.project_id);
      }
      return;
    }
    register(path);
  });
  useEffect(() => {
    const onFolder = (event: Event) => {
      const detail = (event as CustomEvent<DesktopDropFolder>).detail;
      if (detail && typeof detail.path === 'string' && detail.path.trim()) {
        handleDroppedFolder.current(detail.path);
      }
    };
    window.addEventListener(DESKTOP_DROP_FOLDER, onFolder);
    return () => window.removeEventListener(DESKTOP_DROP_FOLDER, onFolder);
  }, [handleDroppedFolder]);
  useEffect(() => {
    gitStatusController.current?.abort();
    setGitStatus(null);
  }, [currentProjectId]);
  useEffect(() => {
    diagnosticEpoch.current += 1;
    setDiagnostic(null);
  }, [currentProjectId]);
  const refreshGitStatus = useCallback(async () => {
    gitStatusController.current?.abort();
    const targetProjectId = currentProjectId;
    if (!targetProjectId || !activeRef.current || connection !== 'connected') {
      setGitStatus(null);
      return;
    }
    const controller = new AbortController();
    gitStatusController.current = controller;
    lastGitFetchRef.current = { projectId: targetProjectId, at: Date.now() };
    try {
      const snapshot = await apiRef.current.gitStatus(targetProjectId, controller.signal);
      if (controller.signal.aborted || gitStatusController.current !== controller || currentProjectIdRef.current !== targetProjectId) return;
      setGitStatus(snapshot);
    } catch {
      if (controller.signal.aborted || gitStatusController.current !== controller || currentProjectIdRef.current !== targetProjectId) return;
      setGitStatus(null);
    }
  }, [currentProjectId, connection, activeRef, apiRef, currentProjectIdRef]);
  useEffect(() => {
    if (!currentProjectId || !active || connection !== 'connected') {
      gitStatusController.current?.abort();
      setGitStatus(null);
      return;
    }
    void refreshGitStatus();
    const onFocus = () => {
      if (document.visibilityState !== 'hidden') void refreshGitStatus();
    };
    window.addEventListener('focus', onFocus);
    return () => {
      window.removeEventListener('focus', onFocus);
      gitStatusController.current?.abort();
    };
  }, [currentProjectId, active, connection, refreshGitStatus]);
  useEffect(() => {
    if (!currentProjectId || !current?.version || !active || connection !== 'connected') return;
    if (document.visibilityState === 'hidden') return;
    const last = lastGitFetchRef.current;
    if (last.projectId !== currentProjectId) return;
    if (Date.now() - last.at < GIT_STATUS_VERSION_REFRESH_COOLDOWN_MS) return;
    void refreshGitStatus();
  }, [currentProjectId, current?.version, active, connection, refreshGitStatus]);
  useEffect(() => {
    publishStatusBarMetrics({
      projectId: current?.project_id ?? null,
      projectName: current?.name ?? null,
      workspacePath: current?.workspace ?? null,
      connectionState: connection,
      gitStatus: current ? gitStatus : null,
    });
  }, [current?.project_id, current?.name, current?.workspace, connection, gitStatus]);
  const gitFileStatuses = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    if (!gitStatus || !gitStatus.is_git_repo || !gitStatus.files?.length) return map;
    for (const file of gitStatus.files) {
      if (!file.path) continue;
      const normalized = file.path.replace(/\\/g, '/').replace(/^\.\//, '');
      const status = file.untracked ? 'U' : (file.unstaged || file.staged || 'M');
      map.set(normalized, status);
    }
    return map;
  }, [gitStatus]);
  const visibleSettingsCatalog = useMemo(
    () => SETTINGS_CATALOG.filter(item => {
      if (!item.desktopOnly) return true;
      if (!desktopCapabilities.available) return false;
      switch (item.desktopCapability) {
        case 'tray': return desktopCapabilities.tray;
        case 'pin': return desktopCapabilities.pin;
        case 'keepAwake': return desktopCapabilities.keepAwake;
        default: return desktopCapabilities.available;
      }
    }),
    [desktopCapabilities.available, desktopCapabilities.tray, desktopCapabilities.pin, desktopCapabilities.keepAwake],
  );
  async function revealProjectWorkspace(projectId: string) {
    if (!active || connection !== 'connected') return;
    try {
      const result = await apiRef.current.revealWorkspacePath(projectId);
      if (!result.opened) throw new ApiError('reveal_failed', '未能打开本机文件管理器，请重试。', 422);
      publishToast({ id: 'workspace-reveal', message: `已在${fileManagerLabel()}中打开工作区`, tone: 'success', durationMs: 2200 });
    } catch (error) {
      publishToast({ id: 'workspace-reveal', message: asApiError(error).message, tone: 'error' });
    }
  }
  async function revealCurrentWorkspace() {
    if (!current) return;
    await revealProjectWorkspace(current.project_id);
  }
  async function openCurrentWorkspaceTerminal() {
    if (!current || !active || connection !== 'connected') return;
    try {
      const result = await apiRef.current.openWorkspaceTerminal(current.project_id);
      if (!result.opened) throw new ApiError('terminal_not_opened', '未能打开本机终端，请重试。', 422);
      publishToast({ id: 'workspace-terminal', message: result.terminal ? `已在 ${result.terminal} 中打开工作区` : '已在终端中打开工作区', tone: 'success', durationMs: 2200 });
    } catch (error) {
      publishToast({ id: 'workspace-terminal', message: asApiError(error).message, tone: 'error' });
    }
  }
  async function openCurrentWorkspaceEditor() {
    if (!current || !active || connection !== 'connected') return;
    try {
      const result = await apiRef.current.openWorkspaceFileEditor(current.project_id, { path: '.' });
      if (!result.opened) throw new ApiError('editor_not_opened', '未检测到可用的外部代码编辑器，请重试。', 422);
      publishToast({ id: 'workspace-editor', message: result.editor ? `已在 ${result.editor} 中打开工作区` : '已在外部编辑器中打开工作区', tone: 'success', durationMs: 2200 });
    } catch (error) {
      publishToast({ id: 'workspace-editor', message: asApiError(error).message, tone: 'error' });
    }
  }
  function handleNavigateNotice(item: ToastHistoryItem) {
    if (!active || navDisabled || command.locked) return;
    const targetProjectId = item.projectId ?? current?.project_id ?? null;
    if (!targetProjectId) return;
    if (targetProjectId === current?.project_id) {
      if (item.conversationId && current.default_conversation_id) {
        openMonitoredConversation(item.conversationId, item.taskId, item.tone === 'error' || item.tone === 'warning' ? 'all' : undefined);
        return;
      }
      if (item.taskId) {
        openTaskManagement(item.taskId);
        return;
      }
      returnToCurrent();
      return;
    }
    if (connection !== 'connected' || switchLocked || conversationTransitionLocked) return;
    if (item.conversationId) {
      setConversationLocked(true);
      void apiRef.current.openConversation(targetProjectId, item.conversationId, { command_id: newId('command') })
        .then(next => {
          if (!activeRef.current) return;
          enter(next);
          if (item.taskId) {
            setTaskTarget(item.taskId);
            setRunTarget(undefined);
            setTaskCenterTab('tasks');
            clearSecondaryViews();
            setTaskCenter(true);
          }
          void refresh();
        })
        .catch(error => {
          const next = asApiError(error);
          failure(next);
          publishToast({ id: 'open-conversation-error', message: next.message, tone: 'error' });
        })
        .finally(() => {
          setConversationLocked(false);
        });
      return;
    }
    openProject(targetProjectId);
  }
  const notificationNavigation = useLatest((target: NotificationOpenTarget) => {
    if (!current || target.projectId !== current.project_id) return;
    if (!active || connection !== 'connected' || navigationLocked || teamInteractionLocked || workbenchLocked || command.locked || configurationReturn.continuation) { setNotificationTarget(target); return; }
    const taskId = typeof target.taskId === 'string' && target.taskId.trim() ? target.taskId : undefined;
    setNotificationTarget(undefined); openMonitoredConversation(target.conversationId, taskId, target.category === 'attention' ? 'all' : undefined);
  });
  useEffect(() => {
    const open = (event: Event) => {
      const target = (event as CustomEvent<NotificationOpenTarget>).detail;
      if (target && typeof target.projectId === 'string' && typeof target.conversationId === 'string' && ['attention', 'failures', 'completion'].includes(target.category)) notificationNavigation.current(target);
    };
    window.addEventListener(ATTENTION_NOTIFICATION_OPEN, open); return () => window.removeEventListener(ATTENTION_NOTIFICATION_OPEN, open);
  }, [notificationNavigation]);
  function searchResult(item: ProjectSearchItem) {
    if (!current || !active || connection !== 'connected' || navigationLocked || teamInteractionLocked || workbenchLocked || command.locked) return;
    const projectId = current.project_id;
    const adopt = (next: ProjectSnapshot) => {
      enter(next);
      if (item.kind !== 'conversation') setSearchNavigation({ scope: conversationKey(next), request: { id: ++searchSequence.current, item } });
    };
    if (!item.conversation_id || item.conversation_id === current.conversation_id) { adopt(current); return; }
    command.execute(async () => {
      const next = await apiRef.current.openConversation(projectId, item.conversation_id!, { command_id: newId('command') });
      if (next.project_id !== projectId || next.conversation_id !== item.conversation_id) throw new ApiError('conversation_scope_mismatch', '搜索结果未能打开所属对话，请重新搜索。', 409);
      return next;
    }, adopt);
  }
  function exportDiagnostics() {
    if (!current || connection !== 'connected' || diagnostic?.busy) return;
    const projectId = current.project_id;
    const epoch = ++diagnosticEpoch.current;
    setDiagnostic({ busy: true, error: false, text: '正在准备脱敏诊断…' });
    downloadProjectDiagnostics(api, projectId)
      .then(() => {
        if (diagnosticEpoch.current !== epoch || currentProjectIdRef.current !== projectId) return;
        setDiagnostic({ busy: false, error: false, text: '已交给浏览器下载脱敏诊断。' });
      })
      .catch(error => {
        if (diagnosticEpoch.current !== epoch || currentProjectIdRef.current !== projectId) return;
        setDiagnostic({ busy: false, error: true, text: asApiError(error).message });
      });
  }

  const allAvailableConversations = useMemo<ConversationRefCandidate[]>(() => {
    const byId = new Map<string, ConversationRefCandidate>();
    for (const project of orderedProjects) {
      const projectLabel = displayWorkspaceName(project.name, project.is_scratch);
      const convs = preloadedConversations[project.project_id] ?? project.conversations ?? [];
      for (const conv of convs) {
        if (conv.archived) continue;
        const candidate = conversationRefFromSummary(conv, projectLabel);
        byId.set(candidate.conversationId, candidate);
      }
    }
    if (current?.conversation_id) {
      const normalized = normalizeConversationId(current.conversation_id) ?? current.conversation_id.trim().toLowerCase();
      const existing = byId.get(normalized);
      const projectLabel = displayWorkspaceName(current.name, current.is_scratch);
      byId.set(normalized, {
        ...existing,
        conversationId: normalized,
        projectId: current.project_id,
        projectName: projectLabel,
        name: current.conversation_name ?? existing?.name ?? projectLabel,
        status: current.status,
        coordinatorRuntime: current.coordinator_runtime ?? existing?.coordinatorRuntime ?? null,
        coordinatorLabel: current.coordinator_label ?? existing?.coordinatorLabel ?? null,
      });
    }
    return [...byId.values()];
  }, [orderedProjects, preloadedConversations, current?.project_id, current?.conversation_id, current?.conversation_name, current?.name, current?.is_scratch, current?.status, current?.coordinator_runtime, current?.coordinator_label]);

  const conversationRefById = useMemo(() => {
    const map = new Map<string, ConversationRefCandidate>();
    for (const item of allAvailableConversations) {
      map.set(item.conversationId, item);
    }
    return map;
  }, [allAvailableConversations]);

  const conversationRefLookup = useCallback(
    (conversationId: string): ConversationRefCandidate | null => {
      const normalized = normalizeConversationId(conversationId) ?? conversationId.trim().toLowerCase();
      return conversationRefById.get(normalized) ?? null;
    },
    [conversationRefById],
  );

  const handleResolveConversationRef = useCallback(
    async (conversationId: string): Promise<ResolvedConversationRef | null> => {
      if (!activeRef.current || connection !== 'connected') return null;
      if (typeof apiRef.current.resolveConversation !== 'function') return null;
      try {
        return await apiRef.current.resolveConversation(conversationId);
      } catch {
        return null;
      }
    },
    [activeRef, apiRef, connection],
  );

  const selectConversationLatest = useLatest(selectConversation);
  const handleOpenConversationRef = useCallback(
    (projectId: string, conversationId: string) => {
      const tabKey = sessionTabKey(projectId, conversationId);
      updateHiddenTabKeys(previous => previous.includes(tabKey) ? previous.filter(key => key !== tabKey) : previous);
      void selectConversationLatest.current(projectId, conversationId);
    },
    [selectConversationLatest],
  );

  const pendingCount = current ? projectAttentionCount(current) : 0;
  const activeSessionTabId = current
    ? sessionTabKey(current.project_id, current.conversation_id ?? current.default_conversation_id ?? 'default')
    : null;
  const sessionTabEntries = useMemo<SessionTabEntry[]>(() => {
    if (!loaded) return EMPTY_SESSION_TAB_ENTRIES;
    const entries: SessionTabEntry[] = [];
    const seen = new Set<string>();
    const hiddenSet = new Set(hiddenTabKeys);
    const projectById = new Map(orderedProjects.map(item => [item.project_id, item]));
    const pushEntry = (entry: SessionTabEntry) => {
      if (entries.length >= MAX_SESSION_TABS || seen.has(entry.key) || hiddenSet.has(entry.key)) return;
      seen.add(entry.key);
      entries.push(entry);
    };

    if (current) {
      const currentConvId = current.conversation_id ?? current.default_conversation_id ?? 'default';
      const currentHasConvId = Boolean(current.conversation_id || current.default_conversation_id);
      const currentTabKey = sessionTabKey(current.project_id, currentConvId);
      const currentStatus = toSessionTabStatus(current.status, pendingCount, current.coordinator_process?.state);
      const activeProjectConvs = preloadedConversations[current.project_id]
        ?? projectById.get(current.project_id)?.conversations
        ?? [];
      const currentConvMeta = activeProjectConvs.find(conv => conv.conversation_id === currentConvId);
      const currentCoordinatorRuntime = current.coordinator_runtime ?? currentConvMeta?.coordinator_runtime ?? null;
      const currentCoordinatorLabel = current.coordinator_label ?? currentConvMeta?.coordinator_label ?? null;

      const currentEntry: SessionTabEntry = {
        key: currentTabKey,
        projectId: current.project_id,
        conversationId: currentConvId,
        hasConversationId: currentHasConvId,
        title: current.conversation_name ?? current.name,
        projectName: current.name,
        coordinatorRuntime: currentCoordinatorRuntime,
        coordinatorLabel: currentCoordinatorLabel,
        pinned: Boolean(currentConvMeta?.pinned),
        status: currentStatus,
      };
      const ensureCurrentEntry = () => {
        if (seen.has(currentTabKey) || hiddenSet.has(currentTabKey)) return;
        seen.add(currentTabKey);
        if (entries.length < MAX_SESSION_TABS) {
          entries.push(currentEntry);
          return;
        }
        entries[MAX_SESSION_TABS - 1] = currentEntry;
      };

      if (activeProjectConvs.length > 0 && currentHasConvId) {
        for (const conv of activeProjectConvs) {
          if (conv.archived) continue;
          const key = sessionTabKey(current.project_id, conv.conversation_id);
          const isCurrent = key === currentTabKey;
          pushEntry({
            key,
            projectId: current.project_id,
            conversationId: conv.conversation_id,
            hasConversationId: true,
            title: isCurrent ? (current.conversation_name ?? conv.name) : conv.name,
            projectName: current.name,
            coordinatorRuntime: isCurrent ? currentCoordinatorRuntime : (conv.coordinator_runtime ?? null),
            coordinatorLabel: isCurrent ? currentCoordinatorLabel : (conv.coordinator_label ?? null),
            pinned: Boolean(conv.pinned),
            status: isCurrent ? currentStatus : toSessionTabStatus(conv.status),
          });
        }
        ensureCurrentEntry();
      } else {
        ensureCurrentEntry();
      }
    }

    for (const item of recentConversations) {
      if (!item.conversation_id) continue;
      const proj = projectById.get(item.project_id);
      const convList = preloadedConversations[item.project_id] ?? proj?.conversations ?? [];
      const convMeta = convList.find(conv => conv.conversation_id === item.conversation_id);
      if (convMeta?.archived) continue;
      pushEntry({
        key: sessionTabKey(item.project_id, item.conversation_id),
        projectId: item.project_id,
        conversationId: item.conversation_id,
        hasConversationId: true,
        title: convMeta?.name ?? item.conversation_name ?? item.name,
        projectName: proj?.name ?? item.name,
        coordinatorRuntime: convMeta?.coordinator_runtime ?? item.coordinator_runtime ?? null,
        coordinatorLabel: convMeta?.coordinator_label ?? item.coordinator_label ?? null,
        pinned: Boolean(convMeta?.pinned),
        status: toSessionTabStatus(convMeta?.status ?? proj?.status),
      });
    }

    // Keep pinned tabs stably grouped at the left, like browser pinned tabs.
    const pinnedEntries = entries.filter(entry => entry.pinned);
    if (pinnedEntries.length > 0 && pinnedEntries.length < entries.length) {
      return [...pinnedEntries, ...entries.filter(entry => !entry.pinned)];
    }
    return entries;
  }, [loaded, hiddenTabKeys, orderedProjects, current, pendingCount, preloadedConversations, recentConversations]);

  const sessionTabByKey = useMemo(
    () => new Map(sessionTabEntries.map(entry => [entry.key, entry])),
    [sessionTabEntries],
  );
  const tabsLocked = navDisabled || switchLocked || conversationTransitionLocked;
  const sessionTabItems = useMemo<SessionTabItem[]>(() => {
    if (sessionTabEntries.length === 0) return EMPTY_SESSION_TAB_ITEMS;
    return sessionTabEntries.map(entry => ({
      id: entry.key,
      conversationId: entry.hasConversationId ? entry.conversationId : undefined,
      title: entry.title,
      projectName: entry.projectName,
      coordinatorRuntime: entry.coordinatorRuntime ?? null,
      coordinatorLabel: entry.coordinatorLabel ?? null,
      pinned: Boolean(entry.pinned),
      status: entry.status,
      closable: !tabsLocked,
    }));
  }, [sessionTabEntries, tabsLocked]);

  if (!loaded) {
    if (isDesktop && !connectionError) {
      return <div className="desktop-boot-canvas" aria-busy="true" />;
    }
    if (token && connection === 'connecting' && !connectionError) {
      return (
        <div className="app-boot-skeleton" role="status" aria-busy="true" aria-label="正在连接 PrismLab 本地服务">
          <div className="app-boot-skeleton-brand">
            <Prism />
            <strong>PrismLab</strong>
          </div>
          <div className="app-boot-skeleton-bar" aria-hidden="true" />
        </div>
      );
    }
    return <ConnectionScreen busy={connection === 'connecting'} error={connectionError} description="选择项目，与 Agent 一起推进工作。" onConnect={reconnect} onRetry={token ? () => void refresh() : undefined}/>;
  }
  const desktopRecovering = runtime.mode === 'desktop' && runtime.desktopState?.state === 'recovering';
  const supportsMultiConversation = Boolean(current?.default_conversation_id);
  const taskWorkbenchActive = taskCenter && (
    taskCenterTab === 'tasks'
    || taskCenterTab === 'plans'
    || (taskCenterTab === 'materials' && materialsSubView !== 'shared')
  );
  function handleSidebarNavigate(target: SidebarUtilityRoute) {
    if (target === 'automations') openAutomations();
    else if (target === 'teams') openTeams();
    else if (target === 'task-center') openTaskCenter('tasks');
    else if (target === 'tasks') openTaskCenter('tasks');
    else if (target === 'monitor') openTaskCenter('monitor', { monitorView: 'monitor' });
    else if (target === 'usage') openTaskCenter('monitor', { monitorView: 'usage' });
    else if (target === 'templates') openTaskCenter('plans');
    else if (target === 'materials') openTaskCenter('materials', { materialsSubView: 'shared' });
    else if (target === 'sessions') openTaskCenter('materials', { materialsSubView: 'sessions' });
    else if (target === 'workspace') openTaskCenter('materials', { materialsSubView: 'workspace' });
    else if (target === 'resources') openResources();
    else if (target === 'settings') openSettings();
  }
  const paletteRecentItems: PaletteRecentItem[] = paletteOpen ? (() => {
    const items: PaletteRecentItem[] = [];
    const seen = new Set<string>();
    const currentKey = current ? `${current.project_id}:${current.conversation_id ?? 'default'}` : null;
    const projectById = new Map(orderedProjects.map(item => [item.project_id, item]));
    const pushConversation = (projectId: string, projectName: string, conversationId: string, title: string) => {
      if (items.length >= 9) return;
      const key = `${projectId}:${conversationId}`;
      if (seen.has(key) || (key === currentKey && sidebarRoute === 'chat')) return;
      seen.add(key);
      items.push({
        id: `conv:${key}`,
        title,
        subtitle: projectName,
        onSelect: () => { void selectConversation(projectId, conversationId); },
      });
    };
    for (const item of recentConversations) {
      if (!item.conversation_id) continue;
      const proj = projectById.get(item.project_id);
      const workspaceLabel = displayWorkspaceName(proj?.name ?? item.name, proj?.is_scratch);
      pushConversation(item.project_id, workspaceLabel, item.conversation_id, item.conversation_name ?? workspaceLabel);
    }
    for (const project of orderedProjects) {
      if (items.length >= 9) break;
      const projectLabel = displayWorkspaceName(project.name, project.is_scratch);
      const convs = preloadedConversations[project.project_id] ?? project.conversations ?? [];
      if (convs.length > 0 && project.default_conversation_id) {
        for (const conv of convs) {
          if (items.length >= 9) break;
          if (conv.archived) continue;
          pushConversation(project.project_id, projectLabel, conv.conversation_id, conv.name);
        }
      } else {
        const key = `${project.project_id}:default`;
        if (!seen.has(key) && !(project.project_id === current?.project_id && sidebarRoute === 'chat')) {
          seen.add(key);
          items.push({
            id: `proj:${project.project_id}`,
            title: projectLabel,
            subtitle: displayPath(project.workspace),
            onSelect: () => selectProject(project.project_id),
          });
        }
      }
    }
    return items.slice(0, 9);
  })() : EMPTY_PALETTE_RECENT_ITEMS;

  async function copyConversationId(projectId: string, conversationId: string, title?: string) {
    const normalized = normalizeConversationId(conversationId) ?? conversationId.trim().toLowerCase();
    const proj = projectsRef.current.find(item => item.project_id === projectId);
    const projectName = proj
      ? displayWorkspaceName(proj.name, proj.is_scratch)
      : (currentRef.current?.project_id === projectId ? displayWorkspaceName(currentRef.current.name, currentRef.current.is_scratch) : undefined);
    const known = conversationRefById.get(normalized);
    const payload: ConversationRefCandidate = {
      ...known,
      conversationId,
      projectId,
      ...(projectName ? { projectName } : {}),
      ...(title?.trim() ? { name: title.trim() } : {}),
    };
    try {
      let copied = false;
      if (typeof ClipboardItem !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.write === 'function') {
        try {
          const item = new ClipboardItem({
            'text/plain': new Blob([conversationId], { type: 'text/plain' }),
            [`web ${PRISMLAB_CONVERSATION_REF_MIME}`]: new Blob([serializeConversationClipboardRef(payload)], {
              type: PRISMLAB_CONVERSATION_REF_MIME,
            }),
          });
          await navigator.clipboard.write([item]);
          copied = true;
        } catch {
          // Fall back to plain clipboard write when web custom MIME is unsupported.
        }
      }
      if (!copied && navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(conversationId);
        copied = true;
      }
      if (!copied) throw new Error('clipboard_unavailable');
      publishToast({
        id: 'copy-conversation-id-ok',
        message: `已复制对话 ID ${formatShortConversationId(conversationId)}（可粘贴到其他对话中引用）`,
        tone: 'success',
        durationMs: 2800,
      });
    } catch {
      publishToast({
        id: 'copy-conversation-id-error',
        message: '未能写入系统剪贴板，请稍后重试。',
        tone: 'error',
      });
    }
  }

  async function exportConversation(projectId: string, conversationId: string) {
    if (!active || connection !== 'connected') {
      publishToast({ id: 'export-conversation-disconnected', message: '本地服务未连接，暂时无法导出对话。', tone: 'error' });
      return;
    }
    const proj = projectsRef.current.find(item => item.project_id === projectId);
    const convList = preloadedConversations[projectId] ?? proj?.conversations ?? [];
    const convMeta = convList.find(item => item.conversation_id === conversationId);
    const isActiveConv =
      currentRef.current?.project_id === projectId &&
      (currentRef.current.conversation_id ?? currentRef.current.default_conversation_id ?? 'default') === conversationId;
    const title = isActiveConv
      ? (currentRef.current?.conversation_name ?? convMeta?.name ?? currentRef.current?.name ?? '未命名对话')
      : (convMeta?.name ?? proj?.name ?? '未命名对话');
    const projectName = proj
      ? displayWorkspaceName(proj.name, proj.is_scratch)
      : (currentRef.current?.project_id === projectId ? displayWorkspaceName(currentRef.current.name, currentRef.current.is_scratch) : undefined);

    const scopedApi = apiRef.current.forConversation(projectId, conversationId);
    const fetchAllMessages = async (): Promise<Message[]> => {
      const collected: Message[] = [];
      let after: string | null | undefined = undefined;
      for (let pageIndex = 0; pageIndex < 20; pageIndex += 1) {
        const page = await scopedApi.messages(projectId, after);
        collected.push(...page.items);
        if (!page.next_after) break;
        after = page.next_after;
      }
      return collected;
    };

    try {
      let messages: Message[];
      try {
        messages = await fetchAllMessages();
      } catch (firstError) {
        const err = asApiError(firstError);
        if (err.status === 409 || err.status === 400 || err.status === 404) {
          await apiRef.current.openConversation(projectId, conversationId, { command_id: newId('command') });
          messages = await fetchAllMessages();
        } else {
          throw firstError;
        }
      }
      const [instancesResp, workersResp] = await Promise.all([
        scopedApi.instances(projectId).catch(() => ({ items: [] })),
        scopedApi.workers(projectId).catch(() => ({ items: [] })),
      ]);
      const turns: SimpleTranscriptTurn[] = messages
        .filter(msg => msg.kind !== 'tool')
        .flatMap(msg => {
          if (msg.author === 'lab' && msg.kind === 'status' && msg.display_text == null) {
            const trimmed = msg.text.trim();
            if (trimmed.startsWith('{') && trimmed.includes('"resource_routing"')) return [];
          }
          const text = stripReferencedConversationsBlock(msg.display_text ?? msg.text ?? '').trim();
          if (!text) return [];
          return [{
            id: msg.id,
            role: msg.author,
            instanceId: msg.instance_id,
            text,
          }];
        });
      if (turns.length === 0) {
        publishToast({ id: 'chat-export-empty', message: '该对话暂无可导出的消息。', tone: 'info' });
        return;
      }
      exportConversationMarkdown({
        title,
        projectName,
        turns,
        workers: workersResp.items,
        instances: instancesResp.items,
      });
    } catch (error) {
      const next = asApiError(error);
      failure(next);
      publishToast({ id: 'chat-export-error', message: `导出失败：${next.message}`, tone: 'error' });
    }
  }

  const navigationControl = <button type="button" ref={navigation.trigger} className="icon-button mobile-menu" aria-label="展开导航" aria-expanded={sidebarOpen} onClick={() => setSidebarOpen(true)}><Menu size={20}/></button>;

  function handleSelectSessionTab(tabId: string) {
    const target = sessionTabByKey.get(tabId);
    if (!target) return;
    const currentConvId = current?.conversation_id ?? current?.default_conversation_id ?? 'default';
    if (current && target.projectId === current.project_id && target.conversationId === currentConvId) {
      if (!navDisabled) returnToCurrent();
      return;
    }
    if (target.hasConversationId) {
      void selectConversation(target.projectId, target.conversationId);
    } else {
      selectProject(target.projectId);
    }
  }

  function handleCloseSessionTab(tabId: string) {
    if (tabsLocked) return;
    const index = sessionTabEntries.findIndex(entry => entry.key === tabId);
    if (index < 0) return;
    updateHiddenTabKeys(previous => previous.includes(tabId) ? previous : [...previous, tabId]);
    if (tabId === activeSessionTabId) {
      const neighbor = sessionTabEntries[index + 1] ?? sessionTabEntries[index - 1];
      if (neighbor) {
        handleSelectSessionTab(neighbor.key);
      } else if (current) {
        chooseProject();
      }
    }
  }

  function handleCloseOtherSessionTabs(tabId: string) {
    if (tabsLocked) return;
    const keysToHide = sessionTabEntries
      .filter(entry => entry.key !== tabId && !entry.pinned)
      .map(entry => entry.key);
    if (keysToHide.length === 0) return;
    const hidingSet = new Set(keysToHide);
    updateHiddenTabKeys(previous => [...new Set([...previous, ...keysToHide])]);
    if (activeSessionTabId && hidingSet.has(activeSessionTabId)) {
      handleSelectSessionTab(tabId);
    }
  }

  function handleCloseSessionTabsToRight(tabId: string) {
    if (tabsLocked) return;
    const index = sessionTabEntries.findIndex(entry => entry.key === tabId);
    if (index < 0) return;
    const keysToHide = sessionTabEntries
      .slice(index + 1)
      .filter(entry => !entry.pinned)
      .map(entry => entry.key);
    if (keysToHide.length === 0) return;
    const hidingSet = new Set(keysToHide);
    updateHiddenTabKeys(previous => [...new Set([...previous, ...keysToHide])]);
    if (activeSessionTabId && hidingSet.has(activeSessionTabId)) {
      handleSelectSessionTab(tabId);
    }
  }

  function handleCloseIdleSessionTabs() {
    if (tabsLocked) return;
    const keysToHide = sessionTabEntries
      .filter(entry => entry.key !== activeSessionTabId && !entry.pinned && entry.status === 'idle')
      .map(entry => entry.key);
    if (keysToHide.length === 0) return;
    updateHiddenTabKeys(previous => [...new Set([...previous, ...keysToHide])]);
  }

  function handlePinSessionTab(tabId: string, pinned: boolean) {
    if (tabsLocked || !active || connection !== 'connected') return;
    const target = sessionTabByKey.get(tabId);
    if (!target || !target.hasConversationId) return;
    void setConversationFlags(target.projectId, target.conversationId, { pinned });
  }

  function handleRenameSessionTab(tabId: string) {
    if (tabsLocked || !active || connection !== 'connected') return;
    const target = sessionTabByKey.get(tabId);
    if (!target || !target.hasConversationId) return;
    setRenamingTab({ projectId: target.projectId, conversationId: target.conversationId, title: target.title });
    setRenamingTabDraft(target.title);
  }

  async function submitRenameTab() {
    if (!renamingTab || renamingTabSaving) return;
    const trimmed = renamingTabDraft.trim();
    if (!trimmed) return;
    if (trimmed === renamingTab.title.trim()) {
      setRenamingTab(null);
      return;
    }
    setRenamingTabSaving(true);
    try {
      await renameConversation(renamingTab.projectId, renamingTab.conversationId, trimmed);
      setRenamingTab(null);
    } catch {
      // Error toast already published by renameConversation.
    } finally {
      setRenamingTabSaving(false);
    }
  }

  function handleCopySessionTabId(tabId: string) {
    const target = sessionTabByKey.get(tabId);
    if (!target) return;
    void copyConversationId(target.projectId, target.conversationId, target.title);
  }

  function handleForkSessionTab(tabId: string) {
    if (tabsLocked || !active || connection !== 'connected') return;
    const target = sessionTabByKey.get(tabId);
    if (!target || !target.hasConversationId) return;
    void forkConversation(target.projectId, target.conversationId);
  }

  function handleExportSessionTab(tabId: string) {
    if (!active || connection !== 'connected') return;
    const target = sessionTabByKey.get(tabId);
    if (!target) return;
    void exportConversation(target.projectId, target.conversationId);
  }

  function handleNewSessionTab() {
    if (!active || connection !== 'connected' || switchLocked || conversationTransitionLocked) return;
    if (current?.default_conversation_id && !current.is_scratch) {
      void quickNewConversation(current.project_id);
    } else {
      void quickNewScratchConversation();
    }
  }

  const sessionTabStripProps: SessionTabStripProps = {
    tabs: sessionTabItems,
    activeTabId: activeSessionTabId,
    newTabLabel: '新建会话标签',
    onSelectTab: handleSelectSessionTab,
    onCloseTab: handleCloseSessionTab,
    onNewTab: active && connection === 'connected' ? handleNewSessionTab : undefined,
    onCloseOtherTabs: handleCloseOtherSessionTabs,
    onCloseTabsToRight: handleCloseSessionTabsToRight,
    onCloseIdleTabs: handleCloseIdleSessionTabs,
    onPinTab: active && connection === 'connected' ? handlePinSessionTab : undefined,
    onRenameTab: active && connection === 'connected' ? handleRenameSessionTab : undefined,
    onCopyTabId: handleCopySessionTabId,
    onForkTab: active && connection === 'connected' ? handleForkSessionTab : undefined,
    onExportTab: active && connection === 'connected' ? handleExportSessionTab : undefined,
  };

  const titlebarPageTitle = settings
    ? '设置'
    : resources
      ? '资源库'
      : automations
        ? '自动化'
        : teams
          ? '多 Agent 团队'
          : taskCenter
            ? '任务中心'
            : current?.name ?? '项目空间';

  const titlebarLeftSlot = (
    <div className="breadcrumb">
      {(chatHidden || !current) && navigationControl}
      {current && chatHidden && (
        <IconButton
          size="sm"
          className="return-to-chat"
          label={configurationReturn.continuation ? '返回助手配置' : '返回对话'}
          icon={<ArrowLeft size={16}/>}
          disabled={navDisabled}
          onClick={() => returnToCurrent()}
        />
      )}
      <strong>{titlebarPageTitle}</strong>
    </div>
  );

  const titlebarRightSlot = (
    <div className="topbar-actions">
      <span className="shell-page-actions" ref={setPageActions}/>
      {current && chatHidden && pendingCount > 0 && (
        <button
          type="button"
          className="topbar-pending"
          aria-label={`查看待处理事项：${pendingCount} 项`}
          disabled={navDisabled}
          onClick={() => {
            returnToCurrent(false);
            setAttentionRequest({ scope: conversationKey(current), id: ++attentionSequence.current, kind: 'all' });
          }}
        >
          <CircleHelp size={15}/>
          <span>待处理</span>
          <strong>{pendingCount}</strong>
        </button>
      )}
      <button
        type="button"
        className="titlebar-icon-btn"
        aria-label="打开命令面板"
        title={`搜索与快速打开（${shortcutLabel('search')}）`}
        disabled={!active || navDisabled || command.locked}
        onClick={() => showPalette('all')}
      >
        <Search size={14} aria-hidden="true"/>
      </button>
      <button
        type="button"
        className="titlebar-icon-btn"
        aria-label={appearance === 'dark' ? '切换为浅色外观' : '切换为深色外观'}
        title={appearance === 'dark' ? '切换为浅色外观' : '切换为深色外观'}
        onClick={onToggleAppearance}
      >
        {appearance === 'dark' ? <Sun size={14} aria-hidden="true"/> : <Moon size={14} aria-hidden="true"/>}
      </button>
      <button
        type="button"
        className="titlebar-icon-btn"
        aria-label="打开工作台设置"
        title={`设置（${shortcutLabel('settings')}）`}
        disabled={navDisabled}
        onClick={() => openSettings()}
      >
        <Settings size={14} aria-hidden="true"/>
      </button>
    </div>
  );

  const paletteActions: PaletteAction[] = paletteOpen ? (() => {
    const commandContext: AppCommandContext = {
      active,
      connected: active && connection === 'connected',
      navDisabled,
      switchLocked,
      conversationTransitionLocked,
      chatHidden,
      refreshing,
      current,
      supportsMultiConversation,
      orderedProjects,
      recentConversations,
      appearance,
      themeChoice: preferences.theme,
      themePreset: preferences.themePreset,
      directoryCollapsed,
      preferences,
      desktopCapabilities,
      navHistoryFlags,
      diagnosticBusy: Boolean(diagnostic?.busy),
      hasConfigurationContinuation: Boolean(configurationReturn.continuation),
      visibleSettingsCatalog,
      returnToCurrent: () => returnToCurrent(),
      quickNewConversation: projectId => { void quickNewConversation(projectId); },
      quickNewScratchConversation: () => { void quickNewScratchConversation(); },
      forkCurrentConversation: () => {
        if (!current) return;
        void forkConversation(current.project_id, current.conversation_id ?? current.default_conversation_id ?? 'default');
      },
      openRecentConversation: (projectId, conversationId) => {
        if (current && current.project_id === projectId && current.default_conversation_id) {
          openMonitoredConversation(conversationId);
        } else {
          void selectConversation(projectId, conversationId);
        }
      },
      selectProject,
      chooseProject: () => chooseProject(),
      stepHistory: direction => { void stepNavigationHistory.current(direction); },
      showPalette,
      openWorkspaceFullTextSearch,
      openChatWorkspaceLayout,
      revealCurrentWorkspace: () => { void revealCurrentWorkspace(); },
      openCurrentWorkspaceTerminal: () => { void openCurrentWorkspaceTerminal(); },
      openTaskManagement: () => openTaskManagement(),
      openTaskCenter: () => openTaskCenter('tasks'),
      openAutomations: () => openAutomations(),
      openTeams: () => openTeams(),
      openWorkbench,
      openMonitor,
      exportDiagnostics,
      openResources: () => { openResources(); },
      openSettings: () => { openSettings(); },
      openSetting: id => { openSetting(id); },
      onToggleAppearance,
      openShortcuts: () => setShortcutsOpen(true),
      toggleSidebar: () => setDirectoryCollapsed(value => !value),
      refreshProjectState: () => {
        void refresh();
        if (current) void refreshGitStatus();
      },
    };
    return APP_COMMAND_REGISTRY.resolve(commandContext).map(commandItem => ({
      id: commandItem.id,
      label: commandItem.label,
      category: commandItem.category,
      detail: commandItem.detail,
      keywords: commandItem.searchKeywords || commandItem.keywords,
      shortcut: commandItem.shortcut,
      shortcutBadge: commandItem.shortcutBadge,
      shortcutId: commandItem.shortcutId,
      searchOnly: commandItem.searchOnly,
      icon: commandItem.icon,
      disabled: commandItem.disabled,
      disabledReason: commandItem.disabledReason,
      onSelect: () => { void commandItem.onSelect(); },
    }));
  })() : EMPTY_PALETTE_ACTIONS;

  return <div
    className={`app-shell chat-app-shell workspace-shell${directoryCollapsed ? ' directory-collapsed' : ''}${taskCenter ? ' managing-tasks' : ''}${settings ? ' settings-takeover-active' : ''}`}
    data-sidebar-width={sidebarResize.width}
    data-sidebar-resizing={sidebarResize.dragging ? 'true' : undefined}
  >{!settings && sidebarOpen && <button className="sidebar-scrim" aria-label="收起导航" tabIndex={-1} onClick={() => setSidebarOpen(false)}/>}
    <aside ref={navigation.panel} hidden={settings} inert={settings || navigation.hidden || undefined} aria-hidden={settings || navigation.hidden || undefined} className={`sidebar workspace-sidebar ${sidebarOpen ? 'open' : ''}`} aria-label="主导航">
      <WorkspaceTreeSidebar
        api={api}
        onHome={() => chooseProject()}
        onToggleCollapse={() => setDirectoryCollapsed(value => !value)}
        collapsed={directoryCollapsed}
        onOpenCommandPalette={() => showPalette('all')}
        onOpenDirectoryPicker={() => {
          if (sidebarPicker.supported === true) sidebarPicker.choose('open');
          else chooseProject('open');
        }}
        directoryPickerSupported={sidebarPicker.supported}
        directoryPickerPending={sidebarPicker.pending}
        onOpenCreateProject={() => chooseProject('create')}
        onManageProjects={() => chooseProject()}
        mobileOpen={sidebarOpen}
        onCloseMobile={() => setSidebarOpen(false)}
        projects={orderedProjects}
        activeProjectId={current?.project_id ?? null}
        activeConversationId={current?.conversation_id ?? null}
        preloadedConversations={preloadedConversations}
        pinnedProjectIds={pinnedProjects}
        onTogglePinProject={togglePinProject}
        switchLocked={switchLocked}
        conversationTransitionLocked={conversationTransitionLocked}
        navigationLocked={navDisabled}
        onSelectConversation={selectConversation}
        onSelectProject={selectProject}
        onQuickNewConversation={quickNewConversation}
        onSmartNewConversation={handleSmartNewConversation}
        onQuickNewScratchConversation={quickNewScratchConversation}
        unreadAutomationsCount={unreadAutomationsCount}
        onRenameConversation={renameConversation}
        onDeleteConversation={deleteConversation}
        onSetConversationFlags={setConversationFlags}
        onForkConversation={forkConversation}
        onExportConversation={exportConversation}
        onRevealProject={revealProjectWorkspace}
        onRevealProjectDirectory={revealProjectWorkspace}
        onCopyConversationId={copyConversationId}
        treeVersion={treeVersion}
        route={sidebarRoute}
        hasActiveProject={Boolean(current)}
        supportsMultiConversation={supportsMultiConversation}
        onNavigate={handleSidebarNavigate}
        theme={appearance}
        onToggleTheme={onToggleAppearance}
        onRefresh={() => void refresh()}
        refreshing={refreshing}
        connectionStatus={connection}
        active={active}
        pendingAttentionCount={pendingCount}
        agentUpdateCount={agentUpdates.count}
        agentUpdateNames={agentUpdates.names}
        onOpenAgentUpdates={() => { openSetting('agent-management'); }}
      />
      {!directoryCollapsed && !narrowViewport && (
        <div
          className="sidebar-boundary-resizer"
          aria-label="调整左侧栏宽度"
          title="拖动调整宽度（双击恢复默认）"
          data-dragging={sidebarResize.dragging ? 'true' : undefined}
          {...sidebarResize.handleProps}
        />
      )}
    </aside>
    {settings && (
      <div className="app-settings-takeover" data-settings-takeover="true">
        <IntegratedTitlebar
          showBrand={true}
          leftSlot={
            <div className="breadcrumb">
              <strong>设置</strong>
            </div>
          }
          rightSlot={
            <div className="topbar-actions">
              <span className="shell-page-actions" ref={setPageActions}/>
              {current && pendingCount > 0 && (
                <button
                  type="button"
                  className="topbar-pending"
                  aria-label={`查看待处理事项：${pendingCount} 项`}
                  disabled={navDisabled}
                  onClick={() => {
                    returnToCurrent(false);
                    setAttentionRequest({ scope: conversationKey(current), id: ++attentionSequence.current, kind: 'all' });
                  }}
                >
                  <CircleHelp size={15}/>
                  <span>待处理</span>
                  <strong>{pendingCount}</strong>
                </button>
              )}
              <button
                type="button"
                className="titlebar-icon-btn"
                aria-label="打开命令面板"
                title={`搜索与快速打开（${shortcutLabel('search')}）`}
                disabled={!active || navDisabled || command.locked}
                onClick={() => showPalette('all')}
              >
                <Search size={14} aria-hidden="true"/>
              </button>
              <button
                type="button"
                className="titlebar-icon-btn"
                aria-label={appearance === 'dark' ? '切换为浅色外观' : '切换为深色外观'}
                title={appearance === 'dark' ? '切换为浅色外观' : '切换为深色外观'}
                onClick={onToggleAppearance}
              >
                {appearance === 'dark' ? <Sun size={14} aria-hidden="true"/> : <Moon size={14} aria-hidden="true"/>}
              </button>
            </div>
          }
        />
        <div className="app-settings-takeover-body">
          <PageActionsTarget.Provider value={pageActions}>
            <Suspense fallback={ROUTE_FALLBACK}>
              <ChannelSettings
                onClose={closeSettings}
                location={settingsLocation}
                projectId={current?.project_id}
                initialRuntime={settingsInitialRuntime && isConfigRuntime(settingsInitialRuntime) ? settingsInitialRuntime : isConfigRuntime(configurationReturn.continuation?.runtime) ? configurationReturn.continuation.runtime : undefined}
                token={token}
                connected={active && connection === 'connected'}
                onFailure={failure}
                onOpenResources={openResources}
                systemProps={{
                  api,
                  connectionStatus: connection,
                  active,
                  refreshing,
                  onRefresh: () => void refresh(),
                  onExportDiagnostics: current ? exportDiagnostics : undefined,
                  diagnosticBusy: diagnostic?.busy,
                  hasActiveProject: Boolean(current),
                  supportsMultiConversation,
                  onNavigateWorkbench: handleSidebarNavigate,
                  onManageProjects: !switchLocked ? () => chooseProject() : undefined,
                  onOpenShortcuts: () => setShortcutsOpen(true),
                }}
              />
            </Suspense>
          </PageActionsTarget.Provider>
        </div>
      </div>
    )}
    <div className="main-shell" hidden={settings} inert={settings || undefined}>
      {!settings && (
        <IntegratedTitlebar
          showBrand={false}
          sidebarCollapsed={directoryCollapsed}
          onToggleSidebar={!narrowViewport && directoryCollapsed ? () => setDirectoryCollapsed(false) : undefined}
          leftSlot={titlebarLeftSlot}
          tabStripProps={sessionTabStripProps}
          rightSlot={titlebarRightSlot}
        />
      )}
      <LabRetainedNotice/>
      {notificationTarget && notificationTarget.projectId === current?.project_id && <div className="connection-banner" role="status"><span>通知对应的对话等待打开。完成当前操作后可继续查看。</span><TextButton disabled={navDisabled || command.locked || connection !== 'connected' || !!configurationReturn.continuation} onClick={() => notificationNavigation.current(notificationTarget)}>查看通知对话</TextButton><IconButton size="xs" label="收起通知入口" icon={<X size={14}/>} onClick={() => setNotificationTarget(undefined)}/></div>}
      {diagnostic && <div className={`connection-banner${diagnostic.error ? ' error' : ''}`} role={diagnostic.error ? 'alert' : 'status'}><span>{diagnostic.text}</span>{!diagnostic.busy && <IconButton size="xs" label="收起诊断下载状态" icon={<X size={14}/>} onClick={() => setDiagnostic(null)}/>}</div>}
      {active && !taskWorkbenchActive && !desktopRecovering && connection !== 'connected' && <div className="connection-banner" role="status"><span>{connection === 'authentication' ? '连接密钥已失效，未提交内容会保留。' : '本地服务连接中断；恢复连接后再提交决定。'}</span><TextButton onClick={() => connection === 'authentication' ? setAuthOpen(true) : void refresh()}>{connection === 'authentication' ? '重新连接' : '重新检查'}</TextButton></div>}
      {current && <CommandNotice command={command} connected={active && connection === 'connected'} onReview={refresh}/>}
      <main><PageActionsTarget.Provider value={settings ? null : pageActions}>
        <Suspense fallback={ROUTE_FALLBACK}>
          {resources && <ResourceLibrary api={conversationApi} projectId={current?.project_id} connected={active && connection === 'connected'} onSelectResource={current ? useResource : undefined} onOpenTask={current ? openTaskManagement : undefined}/>}
          {automations && <AutomationWorkspace token={token} connected={active && connection === 'connected'} projects={orderedProjects} onOpenConversation={(projectId, conversationId) => { void selectConversation(projectId, conversationId); }} onFailure={failure}/>}
          {teams && <TeamPresetsWorkspace token={token} connected={active && connection === 'connected'} projects={orderedProjects} activeProjectId={current?.project_id ?? null} onStartWithPreset={handleStartWithPreset} onOpenGlobalSettings={() => { openSetting('collaboration-team'); }} onOpenAgentConfig={agentId => { openSetting('agent-management', agentId); }} onOpenChannels={() => { openSetting('channels'); }} onFailure={failure}/>}
          {configurationReturn.continuation?.surface === 'workbench' && !settings && !taskCenter && <div className="connection-banner" role="status"><span>派发配置已保留 · {configurationReturn.continuation.label}</span><TextButton disabled={navDisabled} onClick={() => returnToCurrent()}>继续派发配置</TextButton></div>}
          {(taskCenter || (configurationReturn.continuation?.surface === 'workbench' && Boolean(current))) && (
            <div className="task-center-host" hidden={!taskCenter} inert={!taskCenter || teamInteractionLocked || undefined}>
              <TaskCenterWorkspace
                api={api}
                conversationApi={conversationApi}
                token={token}
                reconnect={reconnect}
                connected={active && connection === 'connected'}
                project={current}
                projects={orderedProjects}
                activeTab={taskCenterTab}
                onTabChange={setTaskCenterTab}
                monitorView={monitorScope.view}
                onMonitorViewChange={view => setMonitorScope(previous => ({ ...previous, view }))}
                monitorConversationId={monitorScope.conversationId}
                monitorFilter={monitorScope.filter}
                materialsSubView={materialsSubView}
                onMaterialsSubViewChange={setMaterialsSubView}
                initialTaskId={taskTarget}
                initialRunId={runTarget}
                preserveTasksWorkbench={configurationReturn.continuation?.surface === 'workbench'}
                visible={taskCenter}
                interactionLocked={teamInteractionLocked}
                backDisabled={navDisabled}
                onBackToChat={current ? () => returnToCurrent() : undefined}
                onChooseProject={!switchLocked ? () => chooseProject() : undefined}
                onSelectProject={!switchLocked ? selectProject : undefined}
                onConfigureChannels={request => configurationReturn.begin({ ...request, surface: 'workbench' })}
                onOpenFile={target => searchResult({ kind: 'file', id: target.path, title: target.path, path: target.path, line: target.line })}
                onMonitorConversation={id => openMonitoredConversation(id)}
                onMonitorAttention={(id, kind) => openMonitoredConversation(id, undefined, kind)}
                onMonitorTask={openMonitoredConversation}
                onPendingChange={setTaskCenterPending}
                onFailure={failure}
              />
            </div>
          )}
        </Suspense>
        {current ? <div ref={chatFrame} className="preserved-chat" hidden={chatHidden} inert={chatHidden || teamInteractionLocked}><ProjectChat key={conversationKey(current)} navigationControl={!chatHidden ? navigationControl : undefined} onConfigureChannels={configurationReturn.begin} onResumeConfiguration={configurationReturn.resume} onOpenGlobalTeamSettings={() => { openSetting('collaboration-team'); }} onCreateConversation={supportsMultiConversation || current.is_scratch ? handoff => { if (current.is_scratch) void quickNewScratchConversation(handoff, { bypassNavigationLock: true }); else void quickNewConversation(current.project_id, handoff, { bypassNavigationLock: true }); } : undefined} projectConversations={preloadedConversations[current.project_id] ?? projects.find(item => item.project_id === current.project_id)?.conversations} onSelectConversation={supportsMultiConversation || current.is_scratch ? conversationId => { void selectConversation(current.project_id, conversationId); } : undefined} onForkConversation={supportsMultiConversation || current.is_scratch ? request => { void forkConversation(current.project_id, current.conversation_id ?? current.default_conversation_id ?? 'default', request); } : undefined} availableConversations={allAvailableConversations} conversationRefLookup={conversationRefLookup} onResolveConversationRef={handleResolveConversationRef} onOpenConversationRef={handleOpenConversationRef} api={conversationApi} configApi={configApi} initialProject={current} connected={active && connection === 'connected'} interactionLocked={teamInteractionLocked || chatHidden} visible={!chatHidden} draftFocusRequest={draftFocusRequest} gitStatus={gitStatus} gitFileStatuses={gitFileStatuses} fileSearchRequest={fileSearchRequest?.scope === conversationKey(current) ? fileSearchRequest.id : 0} searchNavigation={searchNavigation?.scope === conversationKey(current) ? searchNavigation.request : undefined} attentionRequest={attentionRequest?.scope === conversationKey(current) ? attentionRequest : undefined} pinnedMaterial={pinnedMaterials[conversationKey(current)]} pinnedMaterials={materialTabs[conversationKey(current)]} materialReadings={materialReading.current[conversationKey(current)]} onPinnedMaterial={pinMaterial} onClosePinnedMaterial={closePinnedMaterial} onSnapshot={snapshot} onFailure={failure} onConnected={connected} onTaskManagement={openTaskManagement} onNavigationLock={setNavigationLocked}/></div>
        : !chatHidden && (bootRestoring ? ROUTE_FALLBACK : <Suspense fallback={ROUTE_FALLBACK}><ProjectEntry projects={orderedProjects.filter(project => !project.is_scratch).map(project => ({ id: project.project_id, name: project.name, directory: displayPath(project.workspace), statusLabel: PROJECT_STATUS[project.status], closed: !project.open, pinned: pinnedProjectSet.has(project.project_id), recent: recentProjects.includes(project.project_id) }))} onOpen={openProject} onTogglePin={togglePinProject} onRegister={register} onCreate={createDirectory} creation={creation} onReconcile={reconcileCreation} onOpenCreated={openCreated} onDismissCreated={() => { if (!command.locked) { setCreation(null); command.clear(); } }} request={entryRequest} directoryPicker={api} relocationApi={api} onRelocate={relocateProject} onPickerFailure={failure} onPickerStateChange={setEntryPicking} busy={!active || command.busy || connection !== 'connected' || sidebarPicker.pending || !!relocation} locked={command.uncertain} error={command.error?.message} onRetry={active && command.uncertain && connection === 'connected' ? () => void command.retry() : undefined}/></Suspense>)}</PageActionsTarget.Provider></main>
    </div>
    {preferences.showStatusBar && <DesktopStatusBar
      onRevealWorkspace={current && active && connection === 'connected' ? revealCurrentWorkspace : undefined}
      onOpenTerminal={current && active && connection === 'connected' ? openCurrentWorkspaceTerminal : undefined}
      onOpenEditor={current && active && connection === 'connected' ? openCurrentWorkspaceEditor : undefined}
      onSwitchProject={!switchLocked ? () => chooseProject() : undefined}
      onOpenGit={current && !navDisabled ? () => openChatWorkspaceLayout('git') : undefined}
      onRefreshGitStatus={current && active && connection === 'connected' ? refreshGitStatus : undefined}
      onOpenTasks={current && !navDisabled ? () => openChatWorkspaceLayout('tasks') : undefined}
      tasksDisabled={!current || navDisabled}
      onOpenMonitor={supportsMultiConversation && !navDisabled ? () => openMonitor() : undefined}
      onCycleKeepAwake={next => { updateAppPreferences({ keepAwake: next }); }}
      onToggleAlwaysOnTop={next => { updateAppPreferences({ alwaysOnTop: next }); }}
      onNavigateNotice={handleNavigateNotice}
      onConnectionClick={() => { if (!active) return; if (connection === 'authentication') setAuthOpen(true); else void refresh(); }}
    />}
    {authOpen && !taskWorkbenchActive && <Modal title="重新连接本地服务" onClose={() => setAuthOpen(false)}><ConnectForm busy={connection === 'connecting'} error={connectionError} onConnect={reconnect}/></Modal>}
    {renamingTab && (
      <Modal
        title="重命名对话"
        onClose={() => { if (!renamingTabSaving) setRenamingTab(null); }}
      >
        <form
          onSubmit={event => {
            event.preventDefault();
            void submitRenameTab();
          }}
        >
          <Field label="对话名称">
            <input
              id="rename-session-tab-input"
              type="text"
              value={renamingTabDraft}
              onChange={event => setRenamingTabDraft(event.target.value)}
              maxLength={120}
              autoFocus
              disabled={renamingTabSaving}
            />
          </Field>
          <ModalFooter>
            <Button
              variant="secondary"
              disabled={renamingTabSaving}
              onClick={() => setRenamingTab(null)}
            >
              取消
            </Button>
            <Button
              type="submit"
              variant="primary"
              busy={renamingTabSaving}
              disabled={!renamingTabDraft.trim()}
            >
              保存
            </Button>
          </ModalFooter>
        </form>
      </Modal>
    )}
    {paletteOpen && <CommandPalette api={api} projectId={current?.project_id} projectName={current ? displayWorkspaceName(current.name, current.is_scratch) : undefined} connected={active && connection === 'connected'} initialKind={paletteInitialKind} actions={paletteActions} recentItems={!navDisabled && connection === 'connected' ? paletteRecentItems : undefined} recentFiles={current ? loadStoredRecentFiles(current.project_id) : undefined} onResult={searchResult} onClose={() => { setPaletteOpen(false); setPaletteInitialKind('all'); }}/>}
    <ShortcutCheatsheet open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} onOpenCommandPalette={() => showPalette('all')}/>
    {relocation && <ProjectRelocation key={relocation.project.project_id} api={api} project={relocation.project} initialState={relocation.state} connected={active && connection === 'connected'} onClose={() => { setRelocation(null); void refresh(); }} onUpdated={relocated} onOpen={() => { const id = relocation.project.project_id; setRelocation(null); openProject(id); }} onFailure={failure}/>}
    {dropHover.active && <div className="desktop-drop-overlay" role="status" aria-live="polite">
      <div className="desktop-drop-card">
        <span className="desktop-drop-icon" aria-hidden="true">
          {dropHover.kind === 'folder' ? <FolderOpen size={28}/> : <FileUp size={28}/>}
        </span>
        <strong>
          {dropHover.kind === 'folder'
            ? '松开以打开或登记项目目录'
            : `松开以附加${dropHover.count > 1 ? ` ${dropHover.count} 个文件` : '文件'}到当前对话`}
        </strong>
        <p>
          {dropHover.kind === 'folder'
            ? '已登记目录会直接切换，新目录将自动加入 PrismLab 项目列表'
            : '工作区内文件会直接引用，外部文件将上传保存到附件目录'}
        </p>
      </div>
    </div>}
  </div>;
}
