import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ConversationSummary, Project } from '../chat/types';
import { clearToastHistory, dismissToast, ToastHost } from '../ui';
import { resetAppUpdateStore } from './AppUpdateControl';
import WorkspaceTreeSidebar, {
  formatCompactRelativeTime,
  partitionConversationsForStrata,
  resolveConversationStratum,
  splitConversationTitle,
  type WorkspaceTreeSidebarApi,
  type WorkspaceTreeSidebarProps,
} from './WorkspaceTreeSidebar';

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    project_id: 'proj-alpha',
    name: 'Alpha Lab',
    workspace: 'D:\\work\\alpha',
    open: true,
    status: 'idle',
    default_conversation_id: 'conv-default',
    ...overrides,
  };
}

function makeConversation(overrides: Partial<ConversationSummary> = {}): ConversationSummary {
  return {
    project_id: 'proj-alpha',
    conversation_id: 'conv-1',
    name: '数据清洗分析',
    workspace: 'D:\\work\\alpha',
    open: true,
    status: 'idle',
    pinned: false,
    archived: false,
    ...overrides,
  };
}

function makeSidebarProps(
  overrides: Partial<WorkspaceTreeSidebarProps> = {},
): WorkspaceTreeSidebarProps {
  return {
    api: null,
    onHome: vi.fn(),
    onToggleCollapse: vi.fn(),
    collapsed: false,
    onOpenDirectoryPicker: vi.fn(),
    directoryPickerSupported: true,
    projects: [makeProject()],
    activeProjectId: 'proj-alpha',
    activeConversationId: 'conv-1',
    preloadedConversations: {
      'proj-alpha': [makeConversation()],
    },
    onSelectConversation: vi.fn(),
    onSelectProject: vi.fn(),
    onQuickNewConversation: vi.fn(),
    onRenameConversation: vi.fn(),
    onSetConversationFlags: vi.fn(),
    route: 'chat',
    hasActiveProject: true,
    supportsMultiConversation: true,
    onNavigate: vi.fn(),
    theme: 'light',
    onToggleTheme: vi.fn(),
    onRefresh: vi.fn(),
    connectionStatus: 'connected',
    active: true,
    pendingAttentionCount: 0,
    ...overrides,
  };
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  window.localStorage.clear();
  resetAppUpdateStore();
  dismissToast();
  clearToastHistory();
});

describe('formatCompactRelativeTime', () => {
  it('formats timestamps into compact relative labels', () => {
    const now = Date.UTC(2026, 10, 26, 12, 0, 0);
    expect(formatCompactRelativeTime(null, now)).toBeNull();
    expect(formatCompactRelativeTime(undefined, now)).toBeNull();
    expect(formatCompactRelativeTime(now - 15_000, now)).toBe('刚刚');
    expect(formatCompactRelativeTime(now - 5 * 60_000, now)).toBe('5m');
    expect(formatCompactRelativeTime(now - 2 * 3_600_000, now)).toBe('2h');
    expect(formatCompactRelativeTime(now - 3 * 86_400_000, now)).toBe('3d');
  });
});

describe('splitConversationTitle', () => {
  it('keeps short and normal titles intact as a single segment', () => {
    expect(splitConversationTitle('数据清洗分析')).toBeNull();
    expect(splitConversationTitle('快速翻译一段英文')).toBeNull();
    expect(splitConversationTitle('Short ASCII title')).toBeNull();
  });

  it('splits long titles cleanly while preserving trailing identifiers and word boundaries', () => {
    const cjkWithId = splitConversationTitle('长上下文实验对比与消融分析 exp-042');
    expect(cjkWithId).toEqual({
      head: '长上下文实验对比与消融分析 ',
      tail: 'exp-042',
    });

    const asciiRelease = splitConversationTitle('PrismLab release checklist and CSP audit v0.1.33');
    expect(asciiRelease).toEqual({
      head: 'PrismLab release checklist and CSP audit ',
      tail: 'v0.1.33',
    });

    const hyphenated = splitConversationTitle('benchmark-pipeline-exp-042');
    expect(hyphenated).toEqual({
      head: 'benchmark-pipeline-',
      tail: 'exp-042',
    });

    const pureCjk = splitConversationTitle('长上下文多轮对话基准测试记录表第一版');
    expect(pureCjk).not.toBeNull();
    expect(`${pureCjk!.head}${pureCjk!.tail}`).toBe('长上下文多轮对话基准测试记录表第一版');
    expect(Array.from(pureCjk!.tail).length).toBeGreaterThanOrEqual(4);
  });

  it('cuts on grapheme clusters so ZWJ emoji, flags and combining marks are never split', () => {
    const family = '👨‍👩‍👧‍👦';
    const flag = '🇨🇳';
    const countOccurrences = (text: string, part: string) => text.split(part).length - 1;

    const withEmoji = `多轮对话实验记录与结果对比${family}${flag}`;
    const emojiSplit = splitConversationTitle(withEmoji);
    expect(emojiSplit).not.toBeNull();
    expect(`${emojiSplit!.head}${emojiSplit!.tail}`).toBe(withEmoji);
    // A mid-cluster cut leaves neither side holding the whole cluster, so the total count drops to 0.
    const emojiParts = [emojiSplit!.head, emojiSplit!.tail];
    expect(emojiParts.reduce((sum, part) => sum + countOccurrences(part, family), 0)).toBe(1);
    expect(emojiParts.reduce((sum, part) => sum + countOccurrences(part, flag), 0)).toBe(1);
    expect(emojiSplit!.tail).toMatch(/^[^\u200D\uFE0F\p{M}\u{1F1E6}-\u{1F1FF}]/u);

    const combining = 'e\u0301';
    const withMarks = `多轮对话实验记录与结果对比${combining.repeat(4)}00042`;
    const markSplit = splitConversationTitle(withMarks);
    expect(markSplit).not.toBeNull();
    expect(`${markSplit!.head}${markSplit!.tail}`).toBe(withMarks);
    expect(
      countOccurrences(markSplit!.head, combining) + countOccurrences(markSplit!.tail, combining),
    ).toBe(4);
    // The tail must never open with an orphaned combining mark or joiner from a split cluster.
    expect(markSplit!.tail.startsWith('\u0301')).toBe(false);
    expect(markSplit!.head.endsWith('\u200D')).toBe(false);
  });

  it('counts CJK Extension-B ideographs as double width instead of declining to split', () => {
    const extB = Array.from({ length: 12 }, (_, index) => String.fromCodePoint(0x20000 + index)).join('');
    const title = `${extB} exp-042`;
    const split = splitConversationTitle(title);
    expect(split).not.toBeNull();
    expect(split!.tail).toBe('exp-042');
    expect(Array.from(split!.head.trimEnd())).toHaveLength(12);
  });
});

describe('WorkspaceTreeSidebar', () => {
  it('renders top-4 navigation (新对话 / 自动化 / 团队 / 资源库) and simplified bottom bar (任务中心 / 设置) in expanded and collapsed states', async () => {
    vi.useFakeTimers();
    const onNavigate = vi.fn();
    const onSmartNewConversation = vi.fn();
    const { container, rerender } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          onNavigate,
          onSmartNewConversation,
          unreadAutomationsCount: 3,
          pendingAttentionCount: 2,
          connectionStatus: 'disconnected',
          active: true,
        })}
      />,
    );

    // Top-4 navigation block above the project/conversation tree.
    const topNav = container.querySelector('.wts-top-nav') as HTMLElement;
    expect(topNav).not.toBeNull();
    const newChatBtn = within(topNav).getByRole('button', { name: '新对话' });
    const automationsBtn = within(topNav).getByRole('button', { name: '自动化（3 项未读）' });
    const teamsBtn = within(topNav).getByRole('button', { name: '团队' });
    const resourcesBtn = within(topNav).getByRole('button', { name: '资源库' });

    expect(automationsBtn.querySelector('.wts-nav-badge.is-live')).toHaveTextContent('3');
    fireEvent.click(automationsBtn);
    expect(onNavigate).toHaveBeenCalledWith('automations');
    fireEvent.click(teamsBtn);
    expect(onNavigate).toHaveBeenCalledWith('teams');
    fireEvent.click(resourcesBtn);
    expect(onNavigate).toHaveBeenCalledWith('resources');

    // Bottom bar has two clear labeled controls (任务中心 & 设置) plus AppUpdateControl.
    const bottomBar = container.querySelector('.wts-bottom-bar') as HTMLElement;
    expect(bottomBar).not.toBeNull();
    expect(within(bottomBar).queryByRole('button', { name: '资源库' })).not.toBeInTheDocument();

    const taskCenterBtn = within(bottomBar).getByRole('button', { name: '任务中心（2 项待处理）' });
    const settingsBtn = within(bottomBar).getByRole('button', { name: '设置' });
    const updateBtn = within(bottomBar).getByRole('button', { name: /检查更新/ });

    expect(taskCenterBtn).toHaveClass('wts-bottom-nav-btn', 'wts-bottom-task-center');
    expect(taskCenterBtn.querySelector('.wts-nav-badge.is-attention')).toHaveTextContent('2');
    expect(settingsBtn).toHaveClass('wts-bottom-nav-btn', 'wts-bottom-settings');
    expect(settingsBtn.querySelector('.wts-bottom-connection-badge')).not.toBeNull();
    expect(settingsBtn.querySelector('svg.lucide-settings')).not.toBeNull();
    expect(updateBtn).toHaveClass('wts-bottom-icon-btn');

    fireEvent.click(taskCenterBtn);
    expect(onNavigate).toHaveBeenCalledWith('task-center');
    fireEvent.click(settingsBtn);
    expect(onNavigate).toHaveBeenCalledWith('settings');

    // Active project overflow menu consolidates the old 5 workbench items into one 打开任务中心 entry.
    fireEvent.click(screen.getByRole('button', { name: 'Alpha Lab：项目操作' }));
    const openTaskCenterItem = screen.getByRole('menuitem', { name: '打开任务中心' });
    expect(screen.queryByRole('menuitem', { name: '模板与计划' })).not.toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Lab 会话' })).not.toBeInTheDocument();
    fireEvent.click(openTaskCenterItem);
    expect(onNavigate).toHaveBeenLastCalledWith('task-center');

    // Clicking 新对话 triggers onSmartNewConversation when connected.
    rerender(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          onNavigate,
          onSmartNewConversation,
          connectionStatus: 'connected',
          route: 'automations',
        })}
      />,
    );
    expect(within(container.querySelector('.wts-top-nav') as HTMLElement).getByRole('button', { name: '自动化' })).toHaveClass('is-active');
    fireEvent.click(newChatBtn);
    await act(async () => {
      await Promise.resolve();
    });
    expect(onSmartNewConversation).toHaveBeenCalledTimes(1);

    // Collapsed rail keeps all 4 top nav icons and simplified bottom icons with Hints & legacy route highlight.
    rerender(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          collapsed: true,
          route: 'usage',
          onNavigate,
          unreadAutomationsCount: 1,
          pendingAttentionCount: 1,
          connectionStatus: 'connected',
        })}
      />,
    );
    const railNav = container.querySelector('.wts-rail-nav') as HTMLElement;
    expect(railNav).not.toBeNull();
    expect(within(railNav).getByRole('button', { name: '新对话' })).toBeInTheDocument();
    const railAutomationsBtn = within(railNav).getByRole('button', { name: '自动化（1 项未读）' });
    expect(railAutomationsBtn.querySelector('.wts-bottom-dot.is-live')).not.toBeNull();
    expect(within(railNav).getByRole('button', { name: '团队' })).toBeInTheDocument();
    expect(within(railNav).getByRole('button', { name: '资源库' })).toBeInTheDocument();

    const railBottom = container.querySelector('.wts-rail-bottom .wts-bottom-bar') as HTMLElement;
    expect(railBottom).not.toBeNull();
    const railTaskCenterBtn = within(railBottom).getByRole('button', { name: '任务中心（1 项待处理）' });
    expect(railTaskCenterBtn).toHaveClass('wts-bottom-icon-btn', 'is-active');
    expect(railTaskCenterBtn).toHaveAttribute('aria-current', 'page');
    expect(railTaskCenterBtn.querySelector('.wts-bottom-dot.is-attention')).not.toBeNull();

    fireEvent.pointerMove(railTaskCenterBtn);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(600);
    });
    expect(screen.getByRole('tooltip')).toHaveTextContent('任务中心（1 项待处理）');

    const railSettingsBtn = within(railBottom).getByRole('button', { name: '设置' });
    expect(railSettingsBtn).toHaveClass('wts-bottom-icon-btn');
    expect(railSettingsBtn.querySelector('svg.lucide-settings')).not.toBeNull();
    expect(within(railBottom).getByRole('button', { name: /检查更新/ })).toHaveClass(
      'wts-bottom-icon-btn',
      'is-collapsed',
    );
  });

  it('separates regular projects under 项目 and standalone scratch conversations flat under 对话', async () => {
    const regularProject = makeProject({ project_id: 'proj-alpha', name: 'Alpha Lab' });
    const scratchProject = makeProject({
      project_id: 'proj-scratch',
      name: '__scratch__',
      workspace: 'C:\\Users\\demo\\.prismlab\\scratch',
      is_scratch: true,
    });
    const onSelectConversation = vi.fn();
    const onQuickNewConversation = vi.fn();
    const onQuickNewScratchConversation = vi.fn();
    const onOpenDirectoryPicker = vi.fn();

    const { container, rerender } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          projects: [regularProject, scratchProject],
          preloadedConversations: {
            'proj-alpha': [
              makeConversation({ project_id: 'proj-alpha', conversation_id: 'c-1', name: '实验设计' }),
            ],
            'proj-scratch': [
              makeConversation({
                project_id: 'proj-scratch',
                conversation_id: 'scratch-1',
                name: '快速翻译一段英文',
              }),
            ],
          },
          onSelectConversation,
          onQuickNewConversation,
          onQuickNewScratchConversation,
          onOpenDirectoryPicker,
        })}
      />,
    );

    const projectsSection = container.querySelector('[data-section="projects"]') as HTMLElement;
    const chatsSection = container.querySelector('[data-section="conversations"]') as HTMLElement;
    expect(projectsSection).not.toBeNull();
    expect(chatsSection).not.toBeNull();

    // Scratch project is hidden from 项目 and its conversations render flat under 对话.
    expect(within(projectsSection).getByText('Alpha Lab')).toBeVisible();
    expect(within(projectsSection).queryByText('__scratch__')).not.toBeInTheDocument();
    expect(within(chatsSection).getByText('快速翻译一段英文')).toBeVisible();

    // Clicking a standalone conversation selects it under the scratch project.
    fireEvent.click(within(chatsSection).getByRole('button', { name: '快速翻译一段英文' }));
    expect(onSelectConversation).toHaveBeenCalledWith('proj-scratch', 'scratch-1');

    // Top 新对话 nav item (fallback when onSmartNewConversation omitted) and 对话 section + both invoke onQuickNewScratchConversation.
    const topNewChatBtn = screen.getByRole('button', { name: '新对话' });
    fireEvent.click(topNewChatBtn);
    await waitFor(() => expect(onQuickNewScratchConversation).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(topNewChatBtn).toBeEnabled());

    const sectionNewChatBtn = within(chatsSection).getByRole('button', { name: '新建独立对话' });
    fireEvent.click(sectionNewChatBtn);
    await waitFor(() => expect(onQuickNewScratchConversation).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(sectionNewChatBtn).toBeEnabled());

    // Project row + creates a conversation directly under that project.
    fireEvent.click(within(projectsSection).getByRole('button', { name: '在 Alpha Lab 中新建对话' }));
    await waitFor(() => expect(onQuickNewConversation).toHaveBeenCalledWith('proj-alpha'));

    // Section 1 header exposes Search toggle and Add Folder action.
    fireEvent.click(within(projectsSection).getByRole('button', { name: '筛选项目与对话' }));
    expect(screen.getByRole('searchbox', { name: '筛选项目或对话' })).toBeVisible();
    fireEvent.click(within(projectsSection).getByRole('button', { name: '打开文件夹' }));
    expect(onOpenDirectoryPicker).toHaveBeenCalledTimes(1);

    // Collapsing sections toggles aria-expanded.
    const projectsToggle = within(projectsSection).getByRole('button', { name: '项目' });
    expect(projectsToggle).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(projectsToggle);
    expect(projectsToggle).toHaveAttribute('aria-expanded', 'false');

    // In collapsed rail mode, scratch project never renders as a project monogram.
    rerender(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          collapsed: true,
          projects: [regularProject, scratchProject],
        })}
      />,
    );
    const railProjects = screen.getByRole('navigation', { name: '项目快捷切换' });
    expect(within(railProjects).getByRole('button', { name: 'Alpha Lab（就绪）' })).toBeVisible();
    expect(within(railProjects).queryByRole('button', { name: /^__scratch__/ })).not.toBeInTheDocument();
  });

  it('falls back gracefully via api.openScratchProject when onQuickNewScratchConversation is omitted', async () => {
    const scratchProject = makeProject({
      project_id: 'proj-scratch-new',
      name: '快速对话',
      is_scratch: true,
    });
    const scratchConversation = makeConversation({
      project_id: 'proj-scratch-new',
      conversation_id: 'conv-scratch-99',
      name: '新对话',
    });
    const openScratchProject = vi.fn().mockResolvedValue({
      project: scratchProject,
      conversation: scratchConversation,
    });
    const api: WorkspaceTreeSidebarApi = {
      conversations: vi.fn().mockResolvedValue({ items: [scratchConversation] }),
      openScratchProject,
    };
    const onSelectConversation = vi.fn();

    render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          api,
          projects: [],
          activeProjectId: null,
          activeConversationId: null,
          preloadedConversations: {},
          onSelectConversation,
        })}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: '新对话' }));
    await waitFor(() => expect(openScratchProject).toHaveBeenCalledTimes(1));
    expect(openScratchProject).toHaveBeenCalledWith(
      expect.objectContaining({
        command_id: expect.any(String),
        create_conversation: true,
        name: '新对话',
      }),
    );
    await waitFor(() =>
      expect(onSelectConversation).toHaveBeenCalledWith('proj-scratch-new', 'conv-scratch-99'),
    );
  });

  it('shows compact relative timestamps and copies conversation ID from the row menu with a toast', async () => {
    const now = Date.UTC(2026, 10, 26, 12, 0, 0);
    vi.spyOn(Date, 'now').mockReturnValue(now);

    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });

    render(
      <>
        <WorkspaceTreeSidebar
          {...makeSidebarProps({
            preloadedConversations: {
              'proj-alpha': [
                makeConversation({
                  conversation_id: 'conv-copy-me',
                  name: '代码审阅记录',
                  updated_at_ms: now - 5 * 60_000,
                }),
                makeConversation({
                  conversation_id: 'conv-older',
                  name: '基线回归测试',
                  updated_at_ms: now - 3 * 86_400_000,
                }),
              ],
            },
          })}
        />
        <ToastHost />
      </>,
    );

    expect(screen.getByText('5m')).toBeInTheDocument();
    expect(screen.getByText('3d')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '代码审阅记录：更多操作' }));
    const copyItem = screen.getByRole('menuitem', { name: '复制对话 ID' });
    fireEvent.click(copyItem);

    await waitFor(() => expect(writeText).toHaveBeenCalledWith('conv-copy-me'));
    expect(
      await screen.findByText('已复制对话 ID conv-copy-me（可粘贴到其他对话中引用）'),
    ).toBeVisible();
  });

  it('shows 删除对话 confirmation modal when onDeleteConversation is provided and allows renaming default conversation', async () => {
    const onDeleteConversation = vi.fn().mockResolvedValue(undefined);
    const onRenameConversation = vi.fn().mockResolvedValue(undefined);

    render(
      <>
        <WorkspaceTreeSidebar
          {...makeSidebarProps({
            activeConversationId: 'default',
            preloadedConversations: {
              'proj-alpha': [
                makeConversation({
                  conversation_id: 'default',
                  name: '主要对话',
                }),
                makeConversation({
                  conversation_id: 'conv-delete-me',
                  name: '待删除实验对话',
                }),
              ],
            },
            onRenameConversation,
            onDeleteConversation,
          })}
        />
        <ToastHost />
      </>,
    );

    // Renaming `default` conversation is enabled and works cleanly.
    fireEvent.click(screen.getByRole('button', { name: '主要对话：更多操作' }));
    const renameItem = screen.getByRole('menuitem', { name: '重命名' });
    expect(renameItem).toBeEnabled();
    expect(renameItem).not.toHaveAttribute('title');
    fireEvent.click(renameItem);

    const renameInput = screen.getByRole('textbox', { name: '重命名对话' });
    fireEvent.change(renameInput, { target: { value: '主线实验分析' } });
    fireEvent.submit(renameInput.closest('form')!);
    await waitFor(() =>
      expect(onRenameConversation).toHaveBeenCalledWith('proj-alpha', 'default', '主线实验分析'),
    );

    // Opening menu on a conversation with onDeleteConversation shows 删除对话 and opens modal.
    fireEvent.click(screen.getByRole('button', { name: '待删除实验对话：更多操作' }));
    const deleteItem = screen.getByRole('menuitem', { name: '删除对话' });
    expect(deleteItem).toHaveClass('wts-menu-item-danger');
    fireEvent.click(deleteItem);

    const dialog = screen.getByRole('dialog', { name: '删除对话' });
    expect(within(dialog).getByText('待删除实验对话')).toBeVisible();
    expect(
      within(dialog).getByText('聊天记录、任务和会话状态会被删除，工作区文件不受影响。'),
    ).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: '确认删除' }));
    await waitFor(() =>
      expect(onDeleteConversation).toHaveBeenCalledWith(
        'proj-alpha',
        'conv-delete-me',
        '待删除实验对话',
      ),
    );
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: '待删除实验对话' })).not.toBeInTheDocument(),
    );
  });

  it('renders legacy archived conversation with .is-archived visually even when active and offers restore + delete', async () => {
    const onDeleteConversation = vi.fn().mockResolvedValue(undefined);
    const onSetConversationFlags = vi.fn().mockResolvedValue(undefined);

    const { container } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          activeConversationId: 'conv-archived-active',
          preloadedConversations: {
            'proj-alpha': [
              makeConversation({
                conversation_id: 'conv-archived-active',
                name: '历史归档对话',
                archived: true,
              }),
            ],
          },
          onSetConversationFlags,
          onDeleteConversation,
        })}
      />,
    );

    const archivedTrigger = screen.getByRole('button', { name: /^历史归档对话\s*已归档$/ });
    const row = archivedTrigger.closest('.tree-conversation-row') as HTMLElement;
    expect(row).not.toBeNull();
    expect(row).toHaveClass('is-active', 'is-archived');
    expect(within(row).getByText('已归档')).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '历史归档对话：更多操作' }));
    expect(screen.getByRole('menuitem', { name: '恢复' })).toBeVisible();
    expect(screen.getByRole('menuitem', { name: '删除对话' })).toBeVisible();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('renders semantic 12px status glyphs, working/settled tiers, and middle-truncated long titles with zero inline styles', () => {
    const longTitle = '长上下文实验对比与消融分析 exp-042';
    const { container } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          activeConversationId: 'conv-idle-active',
          preloadedConversations: {
            'proj-alpha': [
              makeConversation({
                conversation_id: 'conv-running',
                name: '运行中实验',
                status: 'running',
              }),
              {
                ...makeConversation({
                  conversation_id: 'conv-attention',
                  name: '需要审批任务',
                  status: 'needs_attention',
                }),
                open_problem: { message: '等待确认执行命令' },
              } as ConversationSummary,
              makeConversation({
                conversation_id: 'conv-paused',
                name: '已暂停分析',
                status: 'paused',
              }),
              makeConversation({
                conversation_id: 'conv-pinned',
                name: '置顶基线',
                status: 'idle',
                pinned: true,
              }),
              makeConversation({
                conversation_id: 'conv-idle-active',
                name: longTitle,
                status: 'idle',
              }),
            ],
          },
        })}
      />,
    );

    // Zero bare .wts-conv-dot placeholders remain anywhere in the sidebar.
    expect(container.querySelectorAll('.wts-conv-dot')).toHaveLength(0);

    const rowFor = (convId: string) =>
      container
        .querySelector(`[data-conversation-id="${convId}"]`)
        ?.closest('.tree-conversation-row') as HTMLElement;

    const runningRow = rowFor('conv-running');
    expect(runningRow).toHaveAttribute('data-indicator', 'running');
    expect(runningRow).toHaveAttribute('data-status-tier', 'working');
    expect(runningRow.querySelector('.wts-conv-indicator .wts-conv-spinner')).not.toBeNull();
    expect(within(runningRow).getByRole('img', { name: '进行中' })).toBeInTheDocument();

    const attentionRow = rowFor('conv-attention');
    expect(attentionRow).toHaveAttribute('data-indicator', 'needs_attention');
    expect(attentionRow).toHaveAttribute('data-status-tier', 'working');
    expect(attentionRow.querySelector('.wts-conv-indicator .wts-conv-alert')).not.toBeNull();
    expect(
      within(attentionRow).getByRole('img', { name: '待处理：等待确认执行命令' }),
    ).toBeInTheDocument();

    const pausedRow = rowFor('conv-paused');
    expect(pausedRow).toHaveAttribute('data-indicator', 'paused');
    expect(pausedRow).toHaveAttribute('data-status-tier', 'settled');
    expect(pausedRow.querySelector('.wts-conv-indicator .wts-conv-pause')).not.toBeNull();
    expect(within(pausedRow).getByRole('img', { name: '已暂停' })).toBeInTheDocument();

    const pinnedRow = rowFor('conv-pinned');
    expect(pinnedRow).toHaveAttribute('data-indicator', 'pinned');
    expect(pinnedRow).toHaveAttribute('data-status-tier', 'settled');
    expect(pinnedRow.querySelector('.wts-conv-indicator .wts-conv-star')).not.toBeNull();
    expect(within(pinnedRow).getByRole('img', { name: '已置顶' })).toBeInTheDocument();

    const idleLongRow = rowFor('conv-idle-active');
    expect(idleLongRow).toHaveAttribute('data-indicator', 'idle');
    expect(idleLongRow).toHaveAttribute('data-status-tier', 'settled');
    const idleIndicator = idleLongRow.querySelector('.wts-conv-indicator') as HTMLElement;
    expect(idleIndicator).toHaveAttribute('aria-hidden', 'true');
    expect(idleIndicator).not.toHaveAttribute('role');
    expect(idleIndicator.querySelector('.wts-conv-settled')).not.toBeNull();

    // Long conversation title renders split head/tail for middle truncation while preserving accessible button name.
    const longButton = screen.getByRole('button', { name: longTitle });
    expect(longButton.querySelector('.wts-conv-title.has-middle-truncate')).not.toBeNull();
    expect(longButton.querySelector('.wts-conv-title-tail')).toHaveTextContent('exp-042');
    expect(longButton.querySelector('.wts-conv-title')?.textContent).toBe(longTitle);

    // Short titles remain a single unsplit span.
    const shortButton = runningRow.querySelector('.wts-conv-trigger') as HTMLElement;
    expect(shortButton.querySelector('.wts-conv-title.has-middle-truncate')).toBeNull();

    // Project row status also renders a semantic SVG glyph (no bare dot).
    const projectStatus = container.querySelector('.wts-status-dot') as HTMLElement;
    expect(projectStatus).not.toBeNull();
    expect(projectStatus.querySelector('svg')).not.toBeNull();

    // Inline rename preserves the semantic glyph for the row.
    fireEvent.click(screen.getByRole('button', { name: '运行中实验：更多操作' }));
    fireEvent.click(screen.getByRole('menuitem', { name: '重命名' }));
    const renameForm = container.querySelector('.wts-inline-rename-form') as HTMLElement;
    expect(renameForm).not.toBeNull();
    expect(renameForm.querySelector('.wts-conv-spinner')).not.toBeNull();
    expect(renameForm.querySelector('.wts-conv-dot')).toBeNull();

    // Strict CSP: zero inline styles or <style> elements across all states.
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);
  });

  it('announces the project status in the collapsed rail button instead of relying on the color dot', () => {
    const { container } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          collapsed: true,
          projects: [makeProject({ status: 'needs_attention' })],
        })}
      />,
    );

    const rail = container.querySelector('.wts-rail-projects') as HTMLElement;
    const button = within(rail).getByRole('button', { name: 'Alpha Lab（待处理）' });
    const dot = button.querySelector('.wts-rail-dot') as HTMLElement;
    expect(dot.getAttribute('data-status')).toBe('needs_attention');
    expect(dot).toHaveAttribute('aria-hidden', 'true');
    expect(button.querySelector('.wts-rail-monogram')).toHaveAttribute('aria-hidden', 'true');
  });

  it('passes activeConversationId to NativeQuotaRing so root api scopes quota requests to the active conversation', async () => {
    const rootQuota = vi.fn();
    const scopedQuota = vi.fn().mockResolvedValue({
      project_id: 'proj-alpha',
      conversation_id: 'conversation-2',
      scope: { kind: 'coordinator' },
      coverage: 'reported_only',
      attempts: [
        {
          attempt_id: 'att-conv-2',
          session_id: 'sess-conv-2',
          instance_id: 'inst-claude',
          observation_current: true,
          evidence: {
            source: 'claude_rate_limit_event',
            incomplete: false,
            buckets: [
              {
                bucket_key: 'five_hour',
                bucket_id: 'five_hour',
                limit_name: null,
                model_alias: null,
                plan_type: 'max',
                primary: {
                  utilization: { value: '44', scale: 'percent' },
                  duration_minutes: 300,
                  reset_at_ms: Date.now() + 3_600_000,
                  status: 'allowed',
                  observed_at_ms: Date.now(),
                },
                secondary: null,
                credits: null,
                spend_control_reached: null,
                reached_type: null,
                overage: null,
                surpassed_threshold: null,
                observed_at_ms: Date.now(),
              },
            ],
          },
        },
      ],
    });
    const forConversation = vi.fn((_projectId: string, conversationId: string) => ({
      conversationId,
      coordinatorNativeQuota: scopedQuota,
    }));
    const api: WorkspaceTreeSidebarApi = {
      conversations: vi.fn().mockResolvedValue({
        items: [
          makeConversation({ conversation_id: 'conversation-2', name: '第二个对话' }),
        ],
      }),
      coordinatorNativeQuota: rootQuota,
      forConversation,
    };

    const { container } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          api,
          activeProjectId: 'proj-alpha',
          activeConversationId: 'conversation-2',
          preloadedConversations: {
            'proj-alpha': [
              makeConversation({ conversation_id: 'conversation-2', name: '第二个对话' }),
            ],
          },
        })}
      />,
    );

    const quotaBtn = await screen.findByRole('button', { name: /Claude Code 原生额度.*44%/ });
    expect(quotaBtn).toBeInTheDocument();
    expect(forConversation).toHaveBeenCalledWith('proj-alpha', 'conversation-2');
    expect(scopedQuota).toHaveBeenCalledWith('proj-alpha', expect.any(AbortSignal));
    expect(rootQuota).not.toHaveBeenCalled();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);
  });

  it('contains zero inline style attributes and zero <style> tags (strict CSP compliance)', () => {
    const { container, rerender } = render(<WorkspaceTreeSidebar {...makeSidebarProps()} />);
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);

    rerender(<WorkspaceTreeSidebar {...makeSidebarProps({ collapsed: true })} />);
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);
  });

  it('keeps single-span titles crisp and snaps overflowing middle-truncated heads tight around ellipsis', () => {
    const split = splitConversationTitle('超长标题测试_消息回流确认_验证实验流程_final.py');
    expect(split).toEqual({
      head: '超长标题测试_消息回流确认_验证实验流程_',
      tail: 'final.py',
    });

    const originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth');
    const originalScrollWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollWidth');
    const createRangeSpy = vi.spyOn(document, 'createRange');

    Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
      configurable: true,
      get(this: HTMLElement) {
        if (this.classList.contains('has-middle-truncate')) return 170;
        if (this.classList.contains('wts-conv-title-head')) return 116;
        return 0;
      },
    });
    Object.defineProperty(HTMLElement.prototype, 'scrollWidth', {
      configurable: true,
      get(this: HTMLElement) {
        if (this.classList.contains('wts-conv-title-head')) {
          return (this.textContent?.length ?? 0) * 13;
        }
        return 0;
      },
    });
    createRangeSpy.mockImplementation(() => {
      let end = 0;
      return {
        setStart: () => {},
        setEnd: (_node: Node, offset: number) => {
          end = offset;
        },
        getBoundingClientRect: () => ({
          width: end * 13,
          height: 18,
          top: 0,
          left: 0,
          right: end * 13,
          bottom: 18,
          x: 0,
          y: 0,
          toJSON: () => ({}),
        }),
      } as unknown as Range;
    });

    try {
      const api: WorkspaceTreeSidebarApi = {
        conversations: vi.fn().mockResolvedValue({
          items: [
            makeConversation({
              conversation_id: 'conv-short',
              name: '中等长度标题不会截断',
            }),
            makeConversation({
              conversation_id: 'conv-long-split',
              name: '超长标题测试_消息回流确认_验证实验流程_final.py',
            }),
          ],
        }),
      };

      const { container } = render(
        <WorkspaceTreeSidebar
          {...makeSidebarProps({
            api,
            activeProjectId: 'proj-alpha',
            activeConversationId: 'conv-short',
            preloadedConversations: {
              'proj-alpha': [
                makeConversation({
                  conversation_id: 'conv-short',
                  name: '中等长度标题不会截断',
                }),
                makeConversation({
                  conversation_id: 'conv-long-split',
                  name: '超长标题测试_消息回流确认_验证实验流程_final.py',
                }),
              ],
            },
          })}
        />,
      );

      const singleTitle = Array.from(container.querySelectorAll('.wts-conv-title')).find(
        (node) => !node.classList.contains('has-middle-truncate'),
      );
      expect(singleTitle?.textContent).toBe('中等长度标题不会截断');

      const headEl = container.querySelector('.wts-conv-title.has-middle-truncate .wts-conv-title-head');
      const tailEl = container.querySelector('.wts-conv-title.has-middle-truncate .wts-conv-title-tail');
      expect(headEl?.textContent).toMatch(/…$/);
      expect(headEl?.textContent).not.toMatch(/\s…$/);
      expect(tailEl?.textContent).toBe('final.py');

      const bottomChildren = Array.from(container.querySelectorAll('.wts-bottom-bar > *'));
      const lastBottomChild = bottomChildren[bottomChildren.length - 1];
      expect(lastBottomChild?.querySelector('.app-update-trigger') ?? (lastBottomChild?.classList.contains('app-update-trigger') ? lastBottomChild : null)).toBeTruthy();

      expect(container.querySelectorAll('[style]')).toHaveLength(0);
      expect(container.querySelectorAll('style')).toHaveLength(0);
    } finally {
      createRangeSpy.mockRestore();
      if (originalClientWidth) {
        Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth);
      } else {
        delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
      }
      if (originalScrollWidth) {
        Object.defineProperty(HTMLElement.prototype, 'scrollWidth', originalScrollWidth);
      } else {
        delete (HTMLElement.prototype as { scrollWidth?: number }).scrollWidth;
      }
    }
  });

  it('wraps middle-truncated head and tail in <bdi> for bidi isolation and falls back safely when Intl.Segmenter is unavailable', () => {
    const mixedBidiTitle = 'تقرير تجربة التحليل طويل جدا مع تفاصيل كثيرة exp-042';
    const split = splitConversationTitle(mixedBidiTitle);
    expect(split).toEqual({
      head: 'تقرير تجربة التحليل طويل جدا مع تفاصيل كثيرة ',
      tail: 'exp-042',
    });

    const { container, unmount } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          preloadedConversations: {
            'proj-alpha': [
              makeConversation({
                conversation_id: 'conv-bidi',
                name: mixedBidiTitle,
              }),
            ],
          },
        })}
      />,
    );

    const headBdi = container.querySelector('.wts-conv-title.has-middle-truncate bdi.wts-conv-title-head');
    const tailBdi = container.querySelector('.wts-conv-title.has-middle-truncate bdi.wts-conv-title-tail');
    expect(headBdi).not.toBeNull();
    expect(tailBdi).not.toBeNull();
    expect(headBdi?.tagName).toBe('BDI');
    expect(tailBdi?.tagName).toBe('BDI');
    expect(tailBdi?.textContent).toBe('exp-042');
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);
    unmount();

    // When Intl.Segmenter is unavailable, do not slice with Array.from; fall back to native single-span ellipsis.
    const originalDescriptor = Object.getOwnPropertyDescriptor(Intl, 'Segmenter');
    Object.defineProperty(Intl, 'Segmenter', {
      configurable: true,
      writable: true,
      value: undefined,
    });
    try {
      const zwjFlagTitle = '多轮实验记录对比分析👨‍👩‍👧‍👦🇨🇳_final';
      expect(splitConversationTitle(zwjFlagTitle)).toBeNull();

      const fallbackRender = render(
        <WorkspaceTreeSidebar
          {...makeSidebarProps({
            preloadedConversations: {
              'proj-alpha': [
                makeConversation({
                  conversation_id: 'conv-no-segmenter',
                  name: zwjFlagTitle,
                }),
              ],
            },
          })}
        />,
      );

      expect(fallbackRender.container.querySelector('.wts-conv-title.has-middle-truncate')).toBeNull();
      const singleSpan = fallbackRender.container.querySelector('.wts-conv-title.wts-convo-title');
      expect(singleSpan).not.toBeNull();
      expect(singleSpan?.textContent).toBe(zwjFlagTitle);
      expect(fallbackRender.container.querySelectorAll('[style]')).toHaveLength(0);
      expect(fallbackRender.container.querySelectorAll('style')).toHaveLength(0);
    } finally {
      if (originalDescriptor) {
        Object.defineProperty(Intl, 'Segmenter', originalDescriptor);
      }
    }
  });

  it('stratifies Working / Waiting / Settled conversations with an unobtrusive collapsible 已完成 / 静默 shelf', () => {
    const running = makeConversation({
      conversation_id: 'conv-run',
      name: '运行中训练',
      status: 'running',
    });
    const waiting = makeConversation({
      conversation_id: 'conv-wait',
      name: '待确认审批',
      status: 'needs_attention',
    });
    const paused = makeConversation({
      conversation_id: 'conv-pause',
      name: '已暂停试验',
      status: 'paused',
    });
    const idle1 = makeConversation({ conversation_id: 'conv-i1', name: '已完成基线 1', status: 'idle' });
    const idle2 = makeConversation({ conversation_id: 'conv-i2', name: '已完成基线 2', status: 'idle' });
    const idle3 = makeConversation({ conversation_id: 'conv-i3', name: '已完成基线 3', status: 'idle' });
    const idle4 = makeConversation({ conversation_id: 'conv-i4', name: '已完成基线 4', status: 'idle' });

    expect(resolveConversationStratum(running)).toBe('working');
    expect(resolveConversationStratum(waiting)).toBe('waiting');
    expect(resolveConversationStratum(paused)).toBe('waiting');
    expect(resolveConversationStratum(idle1)).toBe('settled');

    const smallMix = partitionConversationsForStrata([running, idle1, idle2]);
    expect(smallMix.shouldStratify).toBe(true);
    expect(smallMix.foreground).toHaveLength(1);
    expect(smallMix.settled).toHaveLength(2);

    // Small mixed list (2 settled < 4): shows 已完成 / 静默 toggle, defaulted EXPANDED.
    const { container, rerender } = render(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          activeConversationId: 'conv-run',
          preloadedConversations: {
            'proj-alpha': [running, waiting, idle1, idle2],
          },
        })}
      />,
    );

    const smallToggle = screen.getByRole('button', { name: /已完成 \/ 静默\s*2/ });
    expect(smallToggle).toHaveAttribute('aria-expanded', 'true');
    const smallShelf = container.querySelector('.wts-settled-collapse') as HTMLElement;
    expect(smallShelf).toHaveAttribute('data-expanded', 'true');
    expect(container.querySelector('[data-conversation-id="conv-run"]')?.closest('.tree-conversation-row')).toHaveAttribute(
      'data-strata',
      'working',
    );
    expect(container.querySelector('[data-conversation-id="conv-wait"]')?.closest('.tree-conversation-row')).toHaveAttribute(
      'data-strata',
      'waiting',
    );
    expect(container.querySelector('[data-conversation-id="conv-i1"]')?.closest('.tree-conversation-row')).toHaveAttribute(
      'data-strata',
      'settled',
    );

    // Manual click collapses and re-expands smoothly.
    fireEvent.click(smallToggle);
    expect(smallToggle).toHaveAttribute('aria-expanded', 'false');
    expect(smallShelf).toHaveAttribute('data-expanded', 'false');
    fireEvent.click(smallToggle);
    expect(smallToggle).toHaveAttribute('aria-expanded', 'true');

    // Larger mixed list (1 running + 4 settled >= 4, active is running): defaults COLLAPSED cleanly.
    rerender(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          activeProjectId: 'proj-beta',
          activeConversationId: 'conv-run',
          projects: [makeProject({ project_id: 'proj-beta', name: 'Beta Lab' })],
          preloadedConversations: {
            'proj-beta': [
              { ...running, project_id: 'proj-beta' },
              { ...idle1, project_id: 'proj-beta' },
              { ...idle2, project_id: 'proj-beta' },
              { ...idle3, project_id: 'proj-beta' },
              { ...idle4, project_id: 'proj-beta' },
            ],
          },
        })}
      />,
    );

    const largeToggle = screen.getByRole('button', { name: /已完成 \/ 静默\s*4/ });
    expect(largeToggle).toHaveAttribute('aria-expanded', 'false');
    const largeShelf = container.querySelector('.wts-settled-collapse') as HTMLElement;
    expect(largeShelf).toHaveAttribute('data-expanded', 'false');

    // When the active conversation lives inside settled items, shelf auto-expands so active work is never hidden.
    rerender(
      <WorkspaceTreeSidebar
        {...makeSidebarProps({
          activeProjectId: 'proj-beta',
          activeConversationId: 'conv-i3',
          projects: [makeProject({ project_id: 'proj-beta', name: 'Beta Lab' })],
          preloadedConversations: {
            'proj-beta': [
              { ...running, project_id: 'proj-beta' },
              { ...idle1, project_id: 'proj-beta' },
              { ...idle2, project_id: 'proj-beta' },
              { ...idle3, project_id: 'proj-beta' },
              { ...idle4, project_id: 'proj-beta' },
            ],
          },
        })}
      />,
    );

    expect(screen.getByRole('button', { name: /已完成 \/ 静默\s*4/ })).toHaveAttribute(
      'aria-expanded',
      'true',
    );
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);
  });

  it('provides expanded per-conversation actions (新建分支对话 / 同项目新建对话 / 复制对话标题 / 复制工作区路径 / 打开工作区目录 / 导出对话) and subtle coordinator avatar', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    const writeClipboard = vi.fn().mockResolvedValue(undefined);
    const originalClipboardItem = (globalThis as { ClipboardItem?: unknown }).ClipboardItem;
    class MockClipboardItem {
      readonly types: string[];
      readonly items: Record<string, Blob>;
      constructor(items: Record<string, Blob>) {
        this.items = items;
        this.types = Object.keys(items);
      }
    }
    Object.defineProperty(globalThis, 'ClipboardItem', {
      value: MockClipboardItem,
      configurable: true,
    });
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText, write: writeClipboard },
      configurable: true,
    });

    const onForkConversation = vi.fn().mockResolvedValue(undefined);
    const onQuickNewConversation = vi.fn().mockResolvedValue(undefined);
    const onRevealProjectDirectory = vi.fn().mockResolvedValue(undefined);
    const onExportConversation = vi.fn().mockResolvedValue(undefined);
    const onRenameConversation = vi.fn().mockResolvedValue(undefined);

    try {
      const { container } = render(
        <>
          <WorkspaceTreeSidebar
            {...makeSidebarProps({
              preloadedConversations: {
                'proj-alpha': [
                  makeConversation({
                    conversation_id: 'conv-rich-actions',
                    name: '多智能体消融分析',
                    workspace: 'D:\\work\\alpha',
                    coordinator_runtime: 'claude',
                    coordinator_label: 'Claude Opus',
                  }),
                ],
              },
              activeConversationId: 'conv-rich-actions',
              onForkConversation,
              onQuickNewConversation,
              onRevealProjectDirectory,
              onExportConversation,
              onRenameConversation,
            })}
          />
          <ToastHost />
        </>,
      );

      // Subtle coordinator avatar renders without disturbing accessible row button label.
      const row = container
        .querySelector('[data-conversation-id="conv-rich-actions"]')
        ?.closest('.tree-conversation-row') as HTMLElement;
      expect(row.querySelector('.wts-conv-agent-avatar.agent-avatar-claude')).not.toBeNull();
      expect(screen.getByRole('button', { name: '多智能体消融分析' })).toBeVisible();

      const openRowMenu = () => {
        fireEvent.click(screen.getByRole('button', { name: '多智能体消融分析：更多操作' }));
        return screen.getByRole('menu', { name: '多智能体消融分析 对话操作' });
      };

      // 1. 新建分支对话
      let menu = openRowMenu();
      fireEvent.click(within(menu).getByRole('menuitem', { name: '新建分支对话' }));
      await waitFor(() =>
        expect(onForkConversation).toHaveBeenCalledWith('proj-alpha', 'conv-rich-actions'),
      );

      // 2. 同项目新建对话
      menu = openRowMenu();
      fireEvent.click(within(menu).getByRole('menuitem', { name: '同项目新建对话' }));
      await waitFor(() => expect(onQuickNewConversation).toHaveBeenCalledWith('proj-alpha'));

      // 3. 复制对话 ID (uses rich ClipboardItem MIME when available)
      menu = openRowMenu();
      fireEvent.click(within(menu).getByRole('menuitem', { name: '复制对话 ID' }));
      await waitFor(() => expect(writeClipboard).toHaveBeenCalledTimes(1));
      const writtenItem = writeClipboard.mock.calls[0][0][0] as MockClipboardItem;
      expect(writtenItem.types).toContain('text/plain');
      expect(writtenItem.types).toContain('web application/x-prismlab-conversation-ref+json');
      expect(await screen.findByText(/已复制对话 ID/)).toBeVisible();

      // 4. 复制对话标题
      menu = openRowMenu();
      fireEvent.click(within(menu).getByRole('menuitem', { name: '复制对话标题' }));
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('多智能体消融分析'));
      expect(await screen.findByText('已复制对话标题')).toBeVisible();

      // 5. 复制工作区路径
      menu = openRowMenu();
      fireEvent.click(within(menu).getByRole('menuitem', { name: '复制工作区路径' }));
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('D:\\work\\alpha'));
      expect(await screen.findByText('已复制工作区路径')).toBeVisible();

      // 6. 打开工作区目录
      menu = openRowMenu();
      fireEvent.click(within(menu).getByRole('menuitem', { name: '打开工作区目录' }));
      await waitFor(() => expect(onRevealProjectDirectory).toHaveBeenCalledWith('proj-alpha'));

      // 7. 导出对话
      menu = openRowMenu();
      fireEvent.click(within(menu).getByRole('menuitem', { name: '导出对话' }));
      await waitFor(() =>
        expect(onExportConversation).toHaveBeenCalledWith('proj-alpha', 'conv-rich-actions'),
      );

      // 8. F2 keyboard shortcut triggers inline rename
      const convTrigger = screen.getByRole('button', { name: '多智能体消融分析' });
      convTrigger.focus();
      fireEvent.keyDown(convTrigger, { key: 'F2' });
      const renameInput = screen.getByRole('textbox', { name: '重命名对话' });
      expect(renameInput).toHaveValue('多智能体消融分析');
      fireEvent.keyDown(renameInput, { key: 'Escape' });

      expect(container.querySelectorAll('[style]')).toHaveLength(0);
      expect(container.querySelectorAll('style')).toHaveLength(0);
    } finally {
      if (originalClipboardItem === undefined) {
        delete (globalThis as { ClipboardItem?: unknown }).ClipboardItem;
      } else {
        Object.defineProperty(globalThis, 'ClipboardItem', {
          value: originalClipboardItem,
          configurable: true,
        });
      }
    }
  });
});
