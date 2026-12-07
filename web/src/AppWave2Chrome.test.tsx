import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App';
import { saveToken } from './api';
import type { ConversationSummary, ProjectSnapshot } from './chat/types';
import { WORKSPACE_LAYOUT_REQUEST } from './chat/workspaceLayout';
import { DESKTOP_TITLEBAR_READY, type DesktopWindowControls } from './shell/IntegratedTitlebar';
import { updateAppPreferences } from './settings/preferences';
import { project } from './test/chatFixtures';
import { feedMessage, feedResponse } from './test/feedFixtures';
import { error, json } from './test/fixtures';

beforeAll(async () => {
  if (typeof globalThis.ResizeObserver === 'undefined') {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
  if (!HTMLElement.prototype.scrollTo) HTMLElement.prototype.scrollTo = () => {};
  await Promise.all([
    import('./chat/ProjectEntry'),
    import('./settings/ChannelSettings'),
    import('./resources/ResourceLibrary'),
  ]);
});

beforeEach(() => {
  window.localStorage.clear();
  updateAppPreferences({ theme: 'light', themePreset: 'slate' });
  Object.defineProperty(window.navigator, 'platform', { value: 'Win32', configurable: true });
});

afterEach(() => {
  delete window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__;
  delete window.__PRISMLAB_WINDOW_CONTROLS__;
  delete window.__PRISMLAB_WINDOW_MAXIMIZED__;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  window.localStorage.clear();
  updateAppPreferences({ theme: 'system', themePreset: 'slate' });
});

function makeDesktopControls(overrides: Partial<DesktopWindowControls> = {}): DesktopWindowControls {
  return {
    minimize: vi.fn(),
    toggleMaximize: vi.fn().mockResolvedValue(true),
    close: vi.fn(),
    startDragging: vi.fn(),
    isMaximized: vi.fn().mockResolvedValue(false),
    ...overrides,
  };
}

function makeEmptyBackend() {
  const transport = vi.fn<typeof fetch>().mockImplementation(async input => {
    const url = new URL(String(input), 'http://localhost');
    if (url.pathname === '/api/v1/service') {
      return json({ service_id: 'wave2-empty', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    }
    if (url.pathname === '/api/v1/projects') {
      return json({ items: [] });
    }
    if (url.pathname === '/api/v1/agent-config/resources') {
      return json({ items: [] });
    }
    if (url.pathname === '/api/v1/app/update') {
      return json({ current_version: '0.1.0', status: 'idle', available: null });
    }
    return error('not_found', 404);
  });
  vi.stubGlobal('fetch', transport);
  saveToken('wave2-key');
  const rendered = render(<App />);
  return { transport, ...rendered };
}

function makeMultiConversationBackend() {
  let createdSeq = 0;
  let forkedSeq = 0;
  const projectId = 'proj-wave2';
  const conversations: Record<string, ProjectSnapshot> = {
    default: project({
      project_id: projectId,
      name: '研究项目',
      workspace: 'D:\\research\\wave2',
      conversation_id: 'default',
      conversation_name: '基线消融',
      default_conversation_id: 'default',
      conversation_count: 2,
      status: 'running',
      coordinator: { instance_id: 'codex-one', session_id: 'sess-default' },
      coordinator_process: { state: 'running', reason: null, session_id: 'sess-default', native_confirmed: true },
      mode: 'automatic',
      available_actions: ['send', 'pause', 'stop', 'authorize'],
      authorization: { native_config: true, model_calls: true, used_turns: 1, max_turns: 10 },
    }),
    beta: project({
      project_id: projectId,
      name: '研究项目',
      workspace: 'D:\\research\\wave2',
      conversation_id: 'beta',
      conversation_name: '论文润色',
      default_conversation_id: 'default',
      conversation_count: 2,
      status: 'needs_attention',
      coordinator: { instance_id: 'codex-one', session_id: 'sess-beta' },
      mode: 'automatic',
      available_actions: ['send', 'pause', 'authorize'],
      authorization: { native_config: true, model_calls: true, used_turns: 1, max_turns: 10 },
      pending_questions: [{ id: 'q-beta', task_id: null, question: '请确认图表配色', answer: null }],
    }),
  };

  const toSummary = (snap: ProjectSnapshot): ConversationSummary => ({
    project_id: snap.project_id,
    conversation_id: snap.conversation_id!,
    name: snap.conversation_name ?? snap.name,
    workspace: snap.workspace,
    open: true,
    status: snap.status,
  });

  const calls: { path: string; method: string }[] = [];

  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const url = new URL(String(input), 'http://localhost');
    const path = url.pathname;
    const method = init?.method ?? 'GET';
    calls.push({ path, method });

    if (path === '/api/v1/service') {
      return json({ service_id: 'wave2-multi', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    }
    if (path === '/api/v1/projects' && method === 'GET') {
      return json({
        items: [{
          ...conversations.default,
          conversation_count: Object.keys(conversations).length,
          conversations: Object.values(conversations).map(toSummary),
        }],
      });
    }
    if (path === `/api/v1/projects/${projectId}/open`) {
      return json(conversations.default);
    }
    if (path === `/api/v1/projects/${projectId}/conversations` && method === 'GET') {
      return json({ items: Object.values(conversations).map(toSummary) });
    }
    if (path === `/api/v1/projects/${projectId}/conversations` && method === 'POST') {
      const nextId = `conv-new-${++createdSeq}`;
      const body = JSON.parse(String(init?.body ?? '{}')) as { name?: string };
      const title = body.name?.trim() || `新对话 ${createdSeq}`;
      const createdSnap = project({
        project_id: projectId,
        name: '研究项目',
        workspace: 'D:\\research\\wave2',
        conversation_id: nextId,
        conversation_name: title,
        default_conversation_id: 'default',
        conversation_count: Object.keys(conversations).length + 1,
        status: 'idle',
        coordinator: { instance_id: 'codex-one', session_id: `sess-${nextId}` },
        mode: 'automatic',
        available_actions: ['send', 'pause', 'authorize'],
        authorization: { native_config: true, model_calls: true, used_turns: 0, max_turns: 10 },
      });
      conversations[nextId] = createdSnap;
      return json(toSummary(createdSnap));
    }
    if (path === `/api/v1/projects/${projectId}/git/status`) {
      return json({ is_git_repo: true, branch: 'main', ahead: 0, behind: 0, files: [] });
    }
    if (path === `/api/v1/projects/${projectId}/team-overview`) {
      return json({ project_id: projectId, items: Object.values(conversations).map(snap => ({ ...toSummary(snap), detail: null })) });
    }
    if (path === `/api/v1/projects/${projectId}/published-materials`) {
      return json({ items: [] });
    }
    if (path === '/api/v1/agent-config/resources') {
      return json({ items: [] });
    }
    if (path === '/api/v1/app/update') {
      return json({ current_version: '0.1.0', status: 'idle', available: null });
    }

    const convMatch = path.match(/^\/api\/v1\/projects\/proj-wave2\/conversations\/([^/]+)(.*)$/);
    if (convMatch) {
      const [, convId, suffix] = convMatch;
      const snap = conversations[convId];
      if (!snap) return error('not_found', 404);
      if (suffix === '' || suffix === '/open') return json(snap);
      if (suffix === '/fork' && method === 'POST') {
        const nextId = `fork-${++forkedSeq}`;
        const forkedSnap = project({
          project_id: projectId,
          name: '研究项目',
          workspace: 'D:\\research\\wave2',
          conversation_id: nextId,
          conversation_name: `${snap.conversation_name ?? snap.name} 分支`,
          default_conversation_id: 'default',
          conversation_count: Object.keys(conversations).length + 1,
          status: 'idle',
          coordinator: { instance_id: 'codex-one', session_id: `sess-${nextId}` },
          mode: 'automatic',
          available_actions: ['send', 'pause', 'authorize'],
          authorization: { native_config: true, model_calls: true, used_turns: 0, max_turns: 10 },
        });
        conversations[nextId] = forkedSnap;
        return json({
          ...toSummary(forkedSnap),
          parent_conversation_id: convId,
        });
      }
      if (suffix === '/instances') {
        return json({
          items: [{
            instance_id: 'codex-one',
            version: '1',
            label: '分析助手',
            runtime: 'codex',
            model: null,
            availability: 'available',
            roles: ['coordinator', 'executor'],
            detail: null,
          }],
        });
      }
      if (suffix === '/ui-drafts') {
        return json({ project_id: projectId, conversation_id: convId, items: [] });
      }
      if (suffix === '/feed') {
        return json(feedResponse({
          rev: '1',
          messages: [feedMessage({ id: `msg-${convId}`, rev: '1', sequence: '1', text: `${snap.conversation_name} 进展同步`, instance_id: 'codex-one' })],
        }));
      }
      if (suffix === '/tasks' || suffix === '/task-records' || suffix === '/sessions' || suffix === '/plans' || suffix === '/materials') {
        return json({ items: [], next_after: null });
      }
    }

    return error('not_found', 404);
  });

  vi.stubGlobal('fetch', transport);
  saveToken('wave2-key');
  const rendered = render(<App />);
  return { transport, calls, conversations, ...rendered };
}

describe('Wave 2 Chrome Integration (IntegratedTitlebar + SessionTabStrip + Categorized CommandPalette)', () => {
  it('mounts IntegratedTitlebar in graceful Web fallback mode with session tab switching, creation, and close/hide', async () => {
    const { container, calls } = makeMultiConversationBackend();

    await screen.findByRole('heading', { name: '基线消融' });

    const titlebar = screen.getByRole('banner', { name: '工作台顶栏' });
    expect(titlebar).toBeVisible();
    expect(titlebar).not.toHaveAttribute('data-desktop-titlebar');
    expect(screen.queryByRole('button', { name: '最小化' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '最大化' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '关闭窗口' })).not.toBeInTheDocument();

    // Preserved breadcrumb + slotted right actions
    expect(within(titlebar).getByText('研究项目', { selector: '.breadcrumb strong' })).toBeVisible();
    expect(within(titlebar).getByRole('button', { name: '打开命令面板' })).toBeVisible();
    expect(within(titlebar).getByRole('button', { name: '打开工作台设置' })).toBeVisible();

    // SessionTabStrip shows active project conversations with status dots
    const tablist = within(titlebar).getByRole('tablist', { name: '已打开会话' });
    const tabs = within(tablist).getAllByRole('tab');
    expect(tabs).toHaveLength(2);
    expect(tabs[0]).toHaveTextContent('基线消融');
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    expect(tabs[0].closest('.session-tab-wrap')).toHaveAttribute('data-status', 'working');
    expect(tabs[1]).toHaveTextContent('论文润色');
    expect(tabs[1].closest('.session-tab-wrap')).toHaveAttribute('data-status', 'needs_you');

    // Click inactive tab -> opens beta conversation
    fireEvent.click(tabs[1]);
    await screen.findByRole('heading', { name: '论文润色' });
    await waitFor(() => {
      expect(within(tablist).getByRole('tab', { name: /论文润色/ })).toHaveAttribute('aria-selected', 'true');
    });

    // Click + button -> creates and activates a new conversation tab
    fireEvent.click(within(titlebar).getByRole('button', { name: '新建会话标签' }));
    await screen.findByRole('heading', { name: '新对话' });
    await waitFor(() => {
      expect(within(tablist).getAllByRole('tab')).toHaveLength(3);
    });

    // Close/hide tab -> removes from strip without issuing any DELETE request
    fireEvent.click(within(tablist).getByRole('button', { name: '关闭标签 论文润色' }));
    await waitFor(() => {
      expect(within(tablist).queryByRole('tab', { name: /论文润色/ })).not.toBeInTheDocument();
    });
    expect(calls.some(call => call.method === 'DELETE')).toBe(false);

    // Strict CSP check: zero inline style attributes in rendered titlebar
    expect(titlebar.querySelector('[style]')).toBeNull();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('activates Desktop frameless bridge controls and drag guards when __PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__ is true', async () => {
    const controls = makeDesktopControls();
    window.__PRISMLAB_WINDOW_CONTROLS__ = controls;
    window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__ = true;

    makeMultiConversationBackend();
    await screen.findByRole('heading', { name: '基线消融' });

    const titlebar = screen.getByRole('banner', { name: '工作台顶栏' });
    expect(titlebar).toHaveAttribute('data-desktop-titlebar', 'true');

    await waitFor(() => expect(controls.isMaximized).toHaveBeenCalledTimes(1));

    fireEvent.click(within(titlebar).getByRole('button', { name: '最小化' }));
    expect(controls.minimize).toHaveBeenCalledTimes(1);

    const dragRegion = within(titlebar).getByTestId('titlebar-drag-region');
    fireEvent.mouseDown(dragRegion, { button: 0 });
    expect(controls.startDragging).toHaveBeenCalledTimes(1);

    // Interactive tab & utility buttons must not initiate window dragging
    fireEvent.mouseDown(within(titlebar).getByRole('tab', { name: /基线消融/ }), { button: 0 });
    fireEvent.mouseDown(within(titlebar).getByRole('button', { name: '打开命令面板' }), { button: 0 });
    expect(controls.startDragging).toHaveBeenCalledTimes(1);

    fireEvent.doubleClick(dragRegion);
    await waitFor(() => expect(controls.toggleMaximize).toHaveBeenCalledTimes(1));
    await waitFor(() => {
      expect(within(titlebar).getByRole('button', { name: '向下还原' })).toBeVisible();
    });

    fireEvent.click(within(titlebar).getByRole('button', { name: '关闭窗口' }));
    expect(controls.close).toHaveBeenCalledTimes(1);
  });

  it('upgrades to Desktop titlebar dynamically when prismlab:desktop-titlebar-ready fires after mount', async () => {
    const controls = makeDesktopControls();
    makeEmptyBackend();

    await screen.findByRole('banner', { name: '工作台顶栏' });
    expect(screen.queryByRole('button', { name: '最小化' })).not.toBeInTheDocument();

    act(() => {
      window.__PRISMLAB_WINDOW_CONTROLS__ = controls;
      window.__PRISMLAB_DESKTOP_TITLEBAR_AVAILABLE__ = true;
      window.dispatchEvent(new Event(DESKTOP_TITLEBAR_READY));
    });

    expect(screen.getByRole('button', { name: '最小化' })).toBeVisible();
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeVisible();
  });

  it('registers all 5 CommandPalette categories with truthful disabledReason when no project is open', async () => {
    makeEmptyBackend();
    await screen.findByRole('banner', { name: '工作台顶栏' });

    fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
    const dialog = await screen.findByRole('dialog', { name: '搜索与快速打开' });

    for (const heading of ['对话与分叉', '模型与模式', '工作区与快照', '设置与导航', '当前任务与旁路']) {
      expect(within(dialog).getByText(heading)).toBeVisible();
    }

    // Conversation & project scoped commands stay visible with truthful Chinese disabledReason
    const forkOption = within(dialog).getByRole('option', { name: /分叉当前对话/ });
    expect(forkOption).toHaveAttribute('aria-disabled', 'true');
    expect(within(forkOption).getByText('请先打开一条对话后再分叉')).toBeVisible();

    const snapshotOption = within(dialog).getByRole('option', { name: /打开快照时间线/ });
    expect(snapshotOption).toHaveAttribute('aria-disabled', 'true');
    expect(within(snapshotOption).getByText('请先打开一个项目工作区')).toBeVisible();

    const progressOption = within(dialog).getByRole('option', { name: /查看委派进展/ });
    expect(progressOption).toHaveAttribute('aria-disabled', 'true');
    expect(within(progressOption).getByText('请先打开一个项目工作区')).toBeVisible();

    // Theme preset & light/dark/system commands work even with no project open
    const input = within(dialog).getByRole('combobox', { name: '搜索内容或操作' });
    fireEvent.change(input, { target: { value: '> paper' } });
    const paperOption = within(dialog).getByRole('option', { name: /应用主题预设：暖纸/ });
    expect(paperOption).not.toHaveAttribute('aria-disabled', 'true');
    fireEvent.click(paperOption);
    await waitFor(() => {
      expect(document.documentElement.dataset.themePreset).toBe('paper');
    });

    // Re-open via titlebar Command Palette trigger and switch appearance to system
    fireEvent.click(screen.getByRole('button', { name: '打开命令面板' }));
    const dialog2 = await screen.findByRole('dialog', { name: '搜索与快速打开' });
    const input2 = within(dialog2).getByRole('combobox', { name: '搜索内容或操作' });
    fireEvent.change(input2, { target: { value: '> system' } });
    fireEvent.click(within(dialog2).getByRole('option', { name: /外观模式：跟随系统/ }));
    await waitFor(() => {
      expect(document.documentElement.dataset.themePreference).toBe('system');
    });
  });

  it('unlocks conversation fork, workspace snapshots, and task progress commands when a conversation is active', async () => {
    const { calls } = makeMultiConversationBackend();
    await screen.findByRole('heading', { name: '基线消融' });

    const layoutEvents: string[] = [];
    const onLayout = (event: Event) => {
      layoutEvents.push(String((event as CustomEvent).detail));
    };
    window.addEventListener(WORKSPACE_LAYOUT_REQUEST, onLayout);

    try {
      // Snapshot timeline command dispatches 'git' layout request
      fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
      let dialog = await screen.findByRole('dialog', { name: '搜索与快速打开' });
      let input = within(dialog).getByRole('combobox', { name: '搜索内容或操作' });
      fireEvent.change(input, { target: { value: '> snapshot' } });
      const snapshotOption = within(dialog).getByRole('option', { name: /打开快照时间线/ });
      expect(snapshotOption).not.toHaveAttribute('aria-disabled', 'true');
      fireEvent.click(snapshotOption);
      expect(layoutEvents).toContain('git');

      // Delegation progress command dispatches 'tasks' layout request
      fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
      dialog = await screen.findByRole('dialog', { name: '搜索与快速打开' });
      input = within(dialog).getByRole('combobox', { name: '搜索内容或操作' });
      fireEvent.change(input, { target: { value: '> 委派' } });
      const progressOption = within(dialog).getByRole('option', { name: /查看委派进展/ });
      expect(progressOption).not.toHaveAttribute('aria-disabled', 'true');
      fireEvent.click(progressOption);
      expect(layoutEvents).toContain('tasks');

      // Fork current conversation command calls POST .../fork and opens the forked tab
      fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
      dialog = await screen.findByRole('dialog', { name: '搜索与快速打开' });
      input = within(dialog).getByRole('combobox', { name: '搜索内容或操作' });
      fireEvent.change(input, { target: { value: '> fork' } });
      const forkOption = within(dialog).getByRole('option', { name: /分叉当前对话/ });
      expect(forkOption).not.toHaveAttribute('aria-disabled', 'true');
      fireEvent.click(forkOption);

      await screen.findByRole('heading', { name: '基线消融 分支' });
      expect(calls.some(call => call.method === 'POST' && call.path.endsWith('/conversations/default/fork'))).toBe(true);
    } finally {
      window.removeEventListener(WORKSPACE_LAYOUT_REQUEST, onLayout);
    }
  });

  it('retains the active conversation tab within MAX_SESSION_TABS (16) even when 17+ conversations exist', async () => {
    const projectId = 'proj-many-tabs';
    const convSnaps: Record<string, ProjectSnapshot> = {};
    for (let i = 1; i <= 18; i += 1) {
      const convId = `conv-${String(i).padStart(2, '0')}`;
      convSnaps[convId] = project({
        project_id: projectId,
        name: '多标签项目',
        workspace: 'D:\\research\\many-tabs',
        conversation_id: convId,
        conversation_name: `第 ${i} 会话`,
        default_conversation_id: 'conv-01',
        conversation_count: 18,
        status: i === 18 ? 'running' : 'idle',
        coordinator: { instance_id: 'codex-one', session_id: `sess-${convId}` },
        mode: 'automatic',
        available_actions: ['send', 'pause', 'authorize'],
        authorization: { native_config: true, model_calls: true, used_turns: 0, max_turns: 10 },
      });
    }
    const summaries: ConversationSummary[] = Object.values(convSnaps).map(snap => ({
      project_id: snap.project_id,
      conversation_id: snap.conversation_id!,
      name: snap.conversation_name ?? snap.name,
      workspace: snap.workspace,
      open: true,
      status: snap.status,
    }));

    const transport = vi.fn<typeof fetch>().mockImplementation(async input => {
      const url = new URL(String(input), 'http://localhost');
      const path = url.pathname;
      if (path === '/api/v1/service') {
        return json({ service_id: 'many-tabs', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
      }
      if (path === '/api/v1/projects') {
        return json({ items: [{ ...convSnaps['conv-18'], conversation_count: 18, conversations: summaries }] });
      }
      if (path === `/api/v1/projects/${projectId}/open`) {
        return json(convSnaps['conv-18']);
      }
      if (path === `/api/v1/projects/${projectId}/conversations`) {
        return json({ items: summaries });
      }
      if (path === `/api/v1/projects/${projectId}/git/status`) {
        return json({ is_git_repo: true, branch: 'main', ahead: 0, behind: 0, files: [] });
      }
      if (path === `/api/v1/projects/${projectId}/team-overview`) {
        return json({ project_id: projectId, items: summaries.map(item => ({ ...item, detail: null })) });
      }
      if (path === `/api/v1/projects/${projectId}/published-materials` || path === '/api/v1/agent-config/resources') {
        return json({ items: [] });
      }
      if (path === '/api/v1/app/update') {
        return json({ current_version: '0.1.0', status: 'idle', available: null });
      }
      const match = path.match(/^\/api\/v1\/projects\/proj-many-tabs\/conversations\/([^/]+)(.*)$/);
      if (match) {
        const [, convId, suffix] = match;
        if (suffix === '/instances') {
          return json({
            items: [{
              instance_id: 'codex-one',
              version: '1',
              label: '分析助手',
              runtime: 'codex',
              model: null,
              availability: 'available',
              roles: ['coordinator', 'executor'],
              detail: null,
            }],
          });
        }
        if (suffix === '/ui-drafts') return json({ project_id: projectId, conversation_id: convId, items: [] });
        if (suffix === '/feed') return json(feedResponse({ rev: '1', messages: [] }));
        if (suffix === '/tasks' || suffix === '/task-records' || suffix === '/sessions' || suffix === '/plans' || suffix === '/materials') {
          return json({ items: [], next_after: null });
        }
      }
      return error('not_found', 404);
    });

    vi.stubGlobal('fetch', transport);
    saveToken('many-tabs-key');
    render(<App />);

    await screen.findByRole('heading', { name: '第 18 会话' });
    const tablist = within(screen.getByRole('banner', { name: '工作台顶栏' })).getByRole('tablist', { name: '已打开会话' });
    const tabs = within(tablist).getAllByRole('tab');
    expect(tabs).toHaveLength(16);
    const activeTab = within(tablist).getByRole('tab', { name: /第 18 会话/ });
    expect(activeTab).toHaveAttribute('aria-selected', 'true');
  });

  it('drops stale async conversation switch results when superseded or unmounted', async () => {
    const projectId = 'proj-race';
    const defaultSnap = project({
      project_id: projectId,
      name: '竞态测试项目',
      workspace: 'D:\\research\\race',
      conversation_id: 'default',
      conversation_name: '默认对话',
      default_conversation_id: 'default',
      conversation_count: 2,
      status: 'idle',
      coordinator: { instance_id: 'codex-one', session_id: 'sess-default' },
      mode: 'automatic',
      available_actions: ['send', 'pause', 'authorize'],
      authorization: { native_config: true, model_calls: true, used_turns: 0, max_turns: 10 },
    });
    const betaSnap = project({
      ...defaultSnap,
      conversation_id: 'beta',
      conversation_name: '旧切换目标',
      coordinator: { instance_id: 'codex-one', session_id: 'sess-beta' },
    });
    const createdSnap = project({
      ...defaultSnap,
      conversation_id: 'conv-fresh',
      conversation_name: '新对话',
      conversation_count: 3,
      coordinator: { instance_id: 'codex-one', session_id: 'sess-fresh' },
    });
    const allSnaps: Record<string, ProjectSnapshot> = { default: defaultSnap, beta: betaSnap, 'conv-fresh': createdSnap };
    const toSummary = (snap: ProjectSnapshot): ConversationSummary => ({
      project_id: snap.project_id,
      conversation_id: snap.conversation_id!,
      name: snap.conversation_name ?? snap.name,
      workspace: snap.workspace,
      open: true,
      status: snap.status,
    });

    let resolveBetaOpen!: (res: Response) => void;
    const betaOpenDeferred = new Promise<Response>(resolve => {
      resolveBetaOpen = resolve;
    });
    let resolveDefaultOpen!: (res: Response) => void;
    const defaultOpenDeferred = new Promise<Response>(resolve => {
      resolveDefaultOpen = resolve;
    });
    let unmountOpenedFeed = false;

    const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
      const url = new URL(String(input), 'http://localhost');
      const path = url.pathname;
      const method = init?.method ?? 'GET';
      if (path === '/api/v1/service') {
        return json({ service_id: 'race-svc', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
      }
      if (path === '/api/v1/projects') {
        return json({ items: [{ ...defaultSnap, conversation_count: 2, conversations: [toSummary(defaultSnap), toSummary(betaSnap)] }] });
      }
      if (path === `/api/v1/projects/${projectId}/open`) return json(defaultSnap);
      if (path === `/api/v1/projects/${projectId}/conversations` && method === 'GET') {
        return json({ items: Object.values(allSnaps).map(toSummary) });
      }
      if (path === `/api/v1/projects/${projectId}/conversations` && method === 'POST') {
        return json(toSummary(createdSnap));
      }
      if (path === `/api/v1/projects/${projectId}/git/status`) {
        return json({ is_git_repo: true, branch: 'main', ahead: 0, behind: 0, files: [] });
      }
      if (path === `/api/v1/projects/${projectId}/team-overview`) {
        return json({ project_id: projectId, items: [toSummary(defaultSnap), toSummary(betaSnap)].map(item => ({ ...item, detail: null })) });
      }
      if (path === `/api/v1/projects/${projectId}/published-materials` || path === '/api/v1/agent-config/resources') {
        return json({ items: [] });
      }
      if (path === '/api/v1/app/update') return json({ current_version: '0.1.0', status: 'idle', available: null });
      if (path === `/api/v1/projects/${projectId}/conversations/beta/open`) {
        return betaOpenDeferred;
      }
      if (path === `/api/v1/projects/${projectId}/conversations/default/open`) {
        return defaultOpenDeferred;
      }
      const match = path.match(/^\/api\/v1\/projects\/proj-race\/conversations\/([^/]+)(.*)$/);
      if (match) {
        const [, convId, suffix] = match;
        const snap = allSnaps[convId];
        if (!snap) return error('not_found', 404);
        if (suffix === '' || suffix === '/open') return json(snap);
        if (suffix === '/instances') {
          return json({
            items: [{
              instance_id: 'codex-one',
              version: '1',
              label: '分析助手',
              runtime: 'codex',
              model: null,
              availability: 'available',
              roles: ['coordinator', 'executor'],
              detail: null,
            }],
          });
        }
        if (suffix === '/ui-drafts') return json({ project_id: projectId, conversation_id: convId, items: [] });
        if (suffix === '/feed') {
          if (unmountOpenedFeed && convId === 'default') {
            throw new Error('stale post-unmount feed started');
          }
          return json(feedResponse({ rev: '1', messages: [] }));
        }
        if (suffix === '/tasks' || suffix === '/task-records' || suffix === '/sessions' || suffix === '/plans' || suffix === '/materials') {
          return json({ items: [], next_after: null });
        }
      }
      return error('not_found', 404);
    });

    vi.stubGlobal('fetch', transport);
    saveToken('race-key');
    const { unmount } = render(<App />);

    await screen.findByRole('heading', { name: '默认对话' });
    const titlebar = screen.getByRole('banner', { name: '工作台顶栏' });
    const betaTab = within(titlebar).getByRole('tab', { name: /旧切换目标/ });
    const newBtn = within(titlebar).getByRole('button', { name: '新建会话标签' });

    // Trigger beta open (delayed) and immediately supersede in the same React batch with quickNewConversation
    act(() => {
      betaTab.click();
      newBtn.click();
    });

    await screen.findByRole('heading', { name: '新对话' });

    // Stale beta open resolves after newer transition finished: must NOT overwrite active 新对话
    await act(async () => {
      resolveBetaOpen(json(betaSnap));
      await Promise.resolve();
    });

    expect(screen.getByRole('heading', { name: '新对话' })).toBeVisible();
    expect(within(titlebar).getByRole('tab', { name: /新对话/ })).toHaveAttribute('aria-selected', 'true');

    // Trigger switch to 默认对话, unmount before resolution, then resolve: mountedRef drops stale commit
    const defaultTab = within(titlebar).getByRole('tab', { name: /默认对话/ });
    fireEvent.click(defaultTab);
    unmountOpenedFeed = true;
    unmount();

    await act(async () => {
      resolveDefaultOpen(json(defaultSnap));
      await Promise.resolve();
    });
  });

  it('persists closed session tabs across reloads and restores them only when reopened', async () => {
    const first = makeMultiConversationBackend();
    await screen.findByRole('heading', { name: '基线消融' });

    const firstTitlebar = screen.getByRole('banner', { name: '工作台顶栏' });
    const firstTablist = within(firstTitlebar).getByRole('tablist', { name: '已打开会话' });
    expect(within(firstTablist).getAllByRole('tab')).toHaveLength(2);

    // Close 论文润色 tab and unmount (simulating reload / restart)
    fireEvent.click(within(firstTablist).getByRole('button', { name: '关闭标签 论文润色' }));
    await waitFor(() => {
      expect(within(firstTablist).queryByRole('tab', { name: /论文润色/ })).not.toBeInTheDocument();
    });
    first.unmount();

    // Remount App with the same localStorage -> closed tab must stay closed
    makeMultiConversationBackend();
    await screen.findByRole('heading', { name: '基线消融' });
    const reloadedTitlebar = screen.getByRole('banner', { name: '工作台顶栏' });
    const reloadedTablist = within(reloadedTitlebar).getByRole('tablist', { name: '已打开会话' });
    expect(within(reloadedTablist).getAllByRole('tab')).toHaveLength(1);
    expect(within(reloadedTablist).getByRole('tab', { name: /基线消融/ })).toBeVisible();
    expect(within(reloadedTablist).queryByRole('tab', { name: /论文润色/ })).not.toBeInTheDocument();

    // Reopening 论文润色 from the sidebar restores its tab and clears it from hidden storage
    fireEvent.click(document.querySelector('button[data-conversation-id="beta"]')!);
    await screen.findByRole('heading', { name: '论文润色' });
    await waitFor(() => {
      expect(within(reloadedTablist).getByRole('tab', { name: /论文润色/ })).toHaveAttribute('aria-selected', 'true');
    });
  });
});
