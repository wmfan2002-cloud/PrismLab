import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ApiClient } from '../api';
import { ApiError } from '../api';
import type { GitStatusSnapshot } from '../shell/statusBarContext';
import { instances as fixtureInstances, project as makeProject, worker as baseWorker } from '../test/chatFixtures';
import { dismissToast } from '../ui';
import { fileManagerLabel } from '../settings/labels';
import { runKey, type FeedState } from './feed/feedStore';
import ChatContextRail, {
  CONTEXT_RAIL_WIDTH_KEY,
  CONTEXT_RAIL_WIDTH_STEPS,
  DEFAULT_CONTEXT_RAIL_WIDTH,
  MAX_CONTEXT_RAIL_WIDTH,
  MIN_CONTEXT_RAIL_WIDTH,
} from './ChatContextRail';
import type { WorkerCard } from './types';

const cssFilePath = existsSync(resolve(process.cwd(), 'src/chat/chat-context-rail.css'))
  ? resolve(process.cwd(), 'src/chat/chat-context-rail.css')
  : resolve(process.cwd(), 'web/src/chat/chat-context-rail.css');
const railStyles = readFileSync(cssFilePath, 'utf8');

function createMockApi(overrides: Partial<{
  gitStatus: (projectId: string, signal?: AbortSignal) => Promise<GitStatusSnapshot>;
  revealWorkspacePath: (projectId: string, path?: string) => Promise<{ opened: boolean; path: string }>;
  openWorkspaceFileEditor: (projectId: string, body: { path: string; line?: number }) => Promise<{ opened: boolean; editor?: string; message?: string }>;
  openWorkspaceTerminal: (projectId: string, path?: string) => Promise<{ opened: boolean; directory: string; terminal: string }>;
}> = {}) {
  const gitStatus = vi.fn(
    overrides.gitStatus ??
      (async (): Promise<GitStatusSnapshot> => ({
        is_git_repo: true,
        branch: 'main',
        detached: false,
        dirty_count: 4,
        staged_count: 2,
        untracked_count: 1,
        ahead: 1,
        behind: 0,
      })),
  );
  const revealWorkspacePath = vi.fn(
    overrides.revealWorkspacePath ?? (async () => ({ opened: true, path: 'D:\\research' })),
  );
  const openWorkspaceFileEditor = vi.fn(
    overrides.openWorkspaceFileEditor ?? (async () => ({ opened: true, editor: 'VS Code' })),
  );
  const openWorkspaceTerminal = vi.fn(
    overrides.openWorkspaceTerminal ?? (async () => ({ opened: true, directory: 'D:\\research', terminal: 'PowerShell' })),
  );
  const api = {
    gitStatus,
    revealWorkspacePath,
    openWorkspaceFileEditor,
    openWorkspaceTerminal,
  } as unknown as ApiClient;
  return { api, gitStatus, revealWorkspacePath, openWorkspaceFileEditor, openWorkspaceTerminal };
}

function makeWorker(overrides: Partial<WorkerCard>): WorkerCard {
  return {
    ...baseWorker,
    ...overrides,
  };
}

describe('ChatContextRail', () => {
  beforeEach(() => {
    window.localStorage.clear();
    delete document.body.dataset.resizing;
    dismissToast();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    delete document.body.dataset.resizing;
    dismissToast();
  });

  it('renders workspace quick actions, calls APIs cleanly, handles errors, and keeps zero inline styles', async () => {
    const user = userEvent.setup();
    const onOpenFiles = vi.fn();
    const onClose = vi.fn();
    const { api, revealWorkspacePath, openWorkspaceFileEditor, openWorkspaceTerminal } = createMockApi({
      openWorkspaceFileEditor: async () => {
        throw new ApiError('editor_missing', '未检测到已安装的代码编辑器', 404);
      },
    });
    const project = makeProject({
      project_id: 'proj-alpha',
      name: 'PrismLab Workspace',
      workspace: '\\\\?\\D:\\project\\prismlab',
    });

    const { container } = render(
      <ChatContextRail
        api={api}
        project={project}
        instances={fixtureInstances}
        workers={[]}
        connected
        onOpenFiles={onOpenFiles}
        onClose={onClose}
      />,
    );

    // Zero inline styles anywhere in DOM (strict CSP).
    expect(container.querySelector('[style]')).toBeNull();

    // Workspace row shows clean name with normalized path tooltip.
    const workspaceBtn = screen.getByRole('button', { name: 'PrismLab Workspace' });
    expect(workspaceBtn).toHaveAttribute('title', 'D:\\project\\prismlab');
    await user.click(workspaceBtn);
    expect(onOpenFiles).toHaveBeenCalledWith('tree');

    // Reveal in file manager.
    await user.click(screen.getByRole('button', { name: fileManagerLabel() }));
    expect(revealWorkspacePath).toHaveBeenCalledWith('proj-alpha');

    // Open in editor -> calls with path: '.' and displays inline feedback on failure.
    await user.click(screen.getByRole('button', { name: '编辑器' }));
    expect(openWorkspaceFileEditor).toHaveBeenCalledWith('proj-alpha', { path: '.' });
    expect(await screen.findByRole('alert')).toHaveTextContent('未检测到已安装的代码编辑器');

    // Open in terminal.
    await user.click(screen.getByRole('button', { name: '终端' }));
    expect(openWorkspaceTerminal).toHaveBeenCalledWith('proj-alpha');

    // Optional close action.
    await user.click(screen.getByRole('button', { name: '收起卡片' }));
    expect(onClose).toHaveBeenCalledTimes(1);

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders Git branch and uncommitted changes summary from real GitStatusSnapshot fields and hides cleanly for non-git repos', async () => {
    const user = userEvent.setup();
    const onOpenFiles = vi.fn();
    const { api, gitStatus } = createMockApi();
    const project = makeProject({ project_id: 'proj-git', version: '1' });

    const { rerender } = render(
      <ChatContextRail
        api={api}
        project={project}
        instances={fixtureInstances}
        workers={[]}
        connected
        onOpenFiles={onOpenFiles}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText('main')).toBeInTheDocument();
    });
    expect(gitStatus).toHaveBeenCalledWith('proj-git', expect.any(AbortSignal));
    expect(screen.getByText('↑1')).toBeInTheDocument();
    expect(screen.getByText('4 个未提交')).toBeInTheDocument();
    expect(screen.getByText('+2')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /个未提交/ }));
    expect(onOpenFiles).toHaveBeenCalledWith('changes');

    // Clean working tree.
    gitStatus.mockResolvedValueOnce({
      is_git_repo: true,
      branch: 'release/v2',
      detached: false,
      dirty_count: 0,
      staged_count: 0,
      untracked_count: 0,
      ahead: 0,
      behind: 0,
    });
    rerender(
      <ChatContextRail
        api={api}
        project={makeProject({ project_id: 'proj-clean', version: '1' })}
        instances={fixtureInstances}
        workers={[]}
        connected
        onOpenFiles={onOpenFiles}
      />,
    );
    await waitFor(() => {
      expect(screen.getByText('release/v2')).toBeInTheDocument();
    });
    expect(screen.getByText('干净')).toBeInTheDocument();
    expect(screen.queryByText(/个未提交/)).not.toBeInTheDocument();

    // Non-git repo auto-hides Section 2 cleanly (no empty section or extra divider).
    gitStatus.mockResolvedValueOnce({ is_git_repo: false });
    rerender(
      <ChatContextRail
        api={api}
        project={makeProject({ project_id: 'proj-nongit', version: '1' })}
        instances={fixtureInstances}
        workers={[]}
        connected
        onOpenFiles={onOpenFiles}
      />,
    );
    await waitFor(() => {
      expect(screen.queryByText('release/v2')).not.toBeInTheDocument();
    });
  });

  it('throttles gitStatus refreshes to at least 5s when project.version changes rapidly on the same project', async () => {
    vi.useFakeTimers();
    const { api, gitStatus } = createMockApi();
    const projectV1 = makeProject({ project_id: 'proj-debounce', version: '1' });

    const { rerender } = render(
      <ChatContextRail
        api={api}
        project={projectV1}
        instances={fixtureInstances}
        workers={[]}
        connected
      />,
    );

    // Initial mount fetches immediately.
    expect(gitStatus).toHaveBeenCalledTimes(1);

    // Rapid version bumps during the 5s cooldown coalesce into a single trailing refresh.
    rerender(
      <ChatContextRail
        api={api}
        project={makeProject({ project_id: 'proj-debounce', version: '2' })}
        instances={fixtureInstances}
        workers={[]}
        connected
      />,
    );
    rerender(
      <ChatContextRail
        api={api}
        project={makeProject({ project_id: 'proj-debounce', version: '3' })}
        instances={fixtureInstances}
        workers={[]}
        connected
      />,
    );

    expect(gitStatus).toHaveBeenCalledTimes(1);
    await act(async () => {
      vi.advanceTimersByTime(4999);
    });
    expect(gitStatus).toHaveBeenCalledTimes(1);
    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    expect(gitStatus).toHaveBeenCalledTimes(2);

    // Once the 5s cooldown has elapsed, a new version bump debounces normally (450ms).
    await act(async () => {
      vi.advanceTimersByTime(5000);
    });
    rerender(
      <ChatContextRail
        api={api}
        project={makeProject({ project_id: 'proj-debounce', version: '4' })}
        instances={fixtureInstances}
        workers={[]}
        connected
      />,
    );
    await act(async () => {
      vi.advanceTimersByTime(500);
    });
    expect(gitStatus).toHaveBeenCalledTimes(3);
  });

  it('renders idle team row when there are no workers', async () => {
    const user = userEvent.setup();
    const onOpenTeam = vi.fn();
    const { api } = createMockApi({ gitStatus: async () => ({ is_git_repo: false }) });

    render(
      <ChatContextRail
        api={api}
        project={makeProject()}
        instances={fixtureInstances}
        workers={[]}
        connected
        onOpenTeam={onOpenTeam}
      />,
    );

    expect(screen.getByRole('heading', { name: '团队' })).toBeInTheDocument();
    const teamRow = screen.getByRole('button', { name: '添加成员' });
    await user.click(teamRow);
    expect(onOpenTeam).toHaveBeenCalledTimes(1);
  });

  it('renders active live sessions with full-color AgentAvatar, status dots, elapsed time, pagination, and collapsible previous runs', async () => {
    const user = userEvent.setup();
    const onOpenTask = vi.fn();
    const onOpenTasksTab = vi.fn();
    const onOpenTeam = vi.fn();
    const { api } = createMockApi({ gitStatus: async () => ({ is_git_repo: false }) });

    const now = Date.now();
    const activeWorkers: WorkerCard[] = [
      makeWorker({
        task_id: 'task-run-1',
        run_id: 'run-run-1',
        instance_id: 'codex-one',
        current_goal: '构建前端上下文卡片',
        goal: '构建前端上下文卡片',
        status: 'running',
        turn_state: 'running',
        started: true,
        stage: {
          stage: 'working',
          waiting_on: 'executor',
          attempts: 1,
          last_activity_ms: now - 75_000, // 1 分钟
        },
      }),
      makeWorker({
        task_id: 'task-wait-1',
        instance_id: 'claude-one',
        current_goal: '确认高风险文件改动审批',
        goal: '确认高风险文件改动审批',
        status: 'awaiting_authorization',
        started: false,
      }),
      makeWorker({
        task_id: 'task-queue-1',
        instance_id: 'codex-one',
        current_goal: '补充单元测试覆盖率',
        goal: '补充单元测试覆盖率',
        status: 'pending_execution',
        queue_reason: 'parallel_limit',
        started: false,
      }),
      ...Array.from({ length: 5 }, (_, idx) =>
        makeWorker({
          task_id: `task-extra-${idx + 1}`,
          instance_id: 'claude-one',
          current_goal: `额外并行任务 ${idx + 1}`,
          goal: `额外并行任务 ${idx + 1}`,
          status: 'pending_execution',
          started: false,
        }),
      ),
    ];

    const previousWorkers: WorkerCard[] = [
      makeWorker({
        task_id: 'task-done-1',
        instance_id: 'codex-one',
        current_goal: '梳理接口字段定义',
        goal: '梳理接口字段定义',
        status: 'completed',
        exit: 'succeeded',
        submitted: true,
      }),
      makeWorker({
        task_id: 'task-fail-1',
        instance_id: 'claude-one',
        current_goal: '运行回归脚本',
        goal: '运行回归脚本',
        status: 'needs_attention',
        exit: 'failed',
        turn_state: 'failed',
      }),
    ];
    const runs: FeedState['runs'] = {
      [runKey('task-run-1', 'run-run-1')]: {
        task_id: 'task-run-1',
        run_id: 'run-run-1',
        instance_id: 'codex-one',
        turn_state: 'running',
        latest_activity: null,
        active_since_ms: now - 75_000,
        seen_rev: '1',
      },
    };

    const { container } = render(
      <ChatContextRail
        api={api}
        project={makeProject()}
        instances={fixtureInstances}
        workers={[...activeWorkers, ...previousWorkers]}
        runs={runs}
        connected
        onOpenTask={onOpenTask}
        onOpenTasksTab={onOpenTasksTab}
        onOpenTeam={onOpenTeam}
      />,
    );

    // Header shows live active count and action icons.
    expect(screen.getByRole('heading', { name: '当前工作' })).toBeInTheDocument();

    // All active rows render; there is no pagination.
    expect(screen.getByText('构建前端上下文卡片')).toBeInTheDocument();
    expect(screen.getByText('1 分钟')).toBeInTheDocument();
    expect(screen.getByText('确认高风险文件改动审批')).toBeInTheDocument();
    expect(screen.getByText('待审批')).toBeInTheDocument();
    expect(screen.getByText('补充单元测试覆盖率')).toBeInTheDocument();

    // Full-color AgentAvatar rendered with corner status dots; needs_user surfaces first.
    const avatarWraps = container.querySelectorAll('.ccr-avatar-wrap');
    expect(avatarWraps[0]).toHaveAttribute('data-status', 'waiting');
    expect(avatarWraps[0].querySelector('[data-runtime="claude"]')).not.toBeNull();
    expect(avatarWraps[1]).toHaveAttribute('data-status', 'running');
    expect(avatarWraps[1].querySelector('[data-runtime="codex"]')).not.toBeNull();
    expect(avatarWraps[2]).toHaveAttribute('data-status', 'queued');

    expect(screen.getByText('额外并行任务 5')).toBeInTheDocument();

    // Clicking an active task directly opens it in 1 click; the secondary chevron expands inline summary/actions.
    await user.click(screen.getByRole('button', { name: /^构建前端上下文卡片/ }));
    expect(onOpenTask).toHaveBeenCalledTimes(1);
    expect(onOpenTask).toHaveBeenCalledWith('task-run-1', 'run-run-1');

    const expandActiveBtn = screen.getByRole('button', { name: '展开 构建前端上下文卡片 摘要' });
    expect(expandActiveBtn).toHaveAttribute('aria-expanded', 'false');
    await user.click(expandActiveBtn);
    expect(expandActiveBtn).toHaveAttribute('aria-expanded', 'true');
    await user.click(screen.getByRole('button', { name: '查看详情' }));
    expect(onOpenTask).toHaveBeenCalledTimes(2);
    expect(onOpenTask).toHaveBeenLastCalledWith('task-run-1', 'run-run-1');

    // Collapsible previous tasks summary row with failed count + total count.
    const prevToggle = screen.getByRole('button', { name: /之前的任务/ });
    expect(prevToggle).toHaveAttribute('aria-expanded', 'false');
    expect(prevToggle).toHaveTextContent('1 失败');
    expect(prevToggle).toHaveTextContent('2');
    expect(screen.queryByText('梳理接口字段定义')).not.toBeInTheDocument();

    // Toggle open and 1-click open a previous task.
    await user.click(prevToggle);
    expect(prevToggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('梳理接口字段定义')).toBeInTheDocument();
    expect(screen.getByText('运行回归脚本')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /^运行回归脚本/ }));
    expect(onOpenTask).toHaveBeenCalledWith('task-fail-1', 'run-one');

    // Header actions work cleanly.
    await user.click(screen.getByRole('button', { name: '团队设置' }));
    expect(onOpenTeam).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole('button', { name: '全部任务' }));
    expect(onOpenTasksTab).toHaveBeenCalledTimes(1);
  });

  it('counts paused and needs-user rows as pending, and never turns last activity into elapsed time', async () => {
    const user = userEvent.setup();
    const lastActivity = Date.now() - 2 * 60 * 60 * 1000;
    const paused = makeWorker({
      task_id: 'task-paused',
      run_id: 'run-paused',
      current_goal: '等待手动恢复',
      goal: '等待手动恢复',
      status: 'paused',
      control: 'paused',
      started: false,
      stage: { stage: 'paused', waiting_on: 'user', attempts: 1, last_activity_ms: lastActivity },
    });
    const needsUser = makeWorker({
      task_id: 'task-question',
      run_id: 'run-question',
      current_goal: '等待用户补充信息',
      goal: '等待用户补充信息',
      status: 'needs_attention',
      pending_question: '采用哪种数据切分？',
      stage: { stage: 'executor_question', waiting_on: 'user', attempts: 1, last_activity_ms: lastActivity },
    });
    const queued = makeWorker({
      task_id: 'task-queued',
      run_id: 'run-queued',
      current_goal: '等待并行空位',
      goal: '等待并行空位',
      status: 'pending_execution',
      started: false,
      stage: { stage: 'queued', waiting_on: 'lab', attempts: 0, last_activity_ms: lastActivity },
    });
    const completed = makeWorker({
      task_id: 'task-completed',
      run_id: 'run-completed',
      current_goal: '已完成的历史任务',
      goal: '已完成的历史任务',
      status: 'completed',
      turn_state: 'completed',
      exit: 'succeeded',
      stage: { stage: 'done', waiting_on: 'nobody', attempts: 1, last_activity_ms: lastActivity },
    });
    const { api } = createMockApi({ gitStatus: async () => ({ is_git_repo: false }) });

    const { container } = render(
      <ChatContextRail
        api={api}
        project={makeProject({ status: 'running' })}
        instances={fixtureInstances}
        workers={[paused, needsUser, queued, completed]}
        runs={{}}
        connected
      />,
    );

    expect(screen.getByRole('heading', { name: '当前工作' })).toBeInTheDocument();
    expect(container.querySelector('[aria-label="当前任务"]')).toBeInTheDocument();
    expect(screen.queryByText('2 小时')).not.toBeInTheDocument();
    const activeList = container.querySelector('.ccr-session-list[aria-label="当前任务"]');
    expect(activeList).toHaveTextContent('已暂停');
    expect(activeList).toHaveTextContent('待答复');
    expect(activeList).toHaveTextContent('排队中');

    await user.click(screen.getByRole('button', { name: /之前的任务/ }));
    const completedRow = container.querySelector('.ccr-previous-list .ccr-session-item')!;
    expect(completedRow).toHaveTextContent('已完成');
    expect(completedRow).not.toHaveTextContent('2 小时');
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('supports left-edge pointer drag-resize, keyboard resize, localStorage persistence, and double-click reset to 264px', () => {
    const { api } = createMockApi({ gitStatus: async () => ({ is_git_repo: false }) });

    const { container, unmount } = render(
      <ChatContextRail
        api={api}
        project={makeProject()}
        instances={fixtureInstances}
        workers={[]}
        connected
      />,
    );

    const rail = container.querySelector('.chat-context-rail')!;
    const handle = screen.getByRole('separator', { name: '卡片宽度' });

    // Default width is 264px.
    expect(rail).toHaveAttribute('data-rail-width', String(DEFAULT_CONTEXT_RAIL_WIDTH));
    expect(handle).toHaveAttribute('aria-valuenow', '264');

    // Drag left edge 56px to the left -> widens 264 + 56 = 320px.
    const setPointerCapture = vi.fn();
    const releasePointerCapture = vi.fn();
    Object.assign(handle, {
      setPointerCapture,
      hasPointerCapture: () => true,
      releasePointerCapture,
    });
    const dispatchPointer = (type: string, clientX: number) => {
      const event = new MouseEvent(type, { bubbles: true, button: 0, clientX });
      Object.defineProperty(event, 'pointerId', { value: 1 });
      fireEvent(handle, event);
    };

    dispatchPointer('pointerdown', 500);
    expect(rail).toHaveAttribute('data-resizing', 'true');
    expect(document.body.dataset.resizing).toBe('true');
    expect(setPointerCapture).toHaveBeenCalledWith(1);

    dispatchPointer('pointermove', 444);
    expect(rail).toHaveAttribute('data-rail-width', '320');
    expect(window.localStorage.getItem(CONTEXT_RAIL_WIDTH_KEY)).toBe('320');

    dispatchPointer('pointerup', 444);
    expect(rail).not.toHaveAttribute('data-resizing');
    expect(document.body.dataset.resizing).toBeUndefined();
    expect(releasePointerCapture).toHaveBeenCalledWith(1);

    // Keyboard ArrowLeft widens, ArrowRight narrows, Home/End jump to bounds.
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(rail).toHaveAttribute('data-rail-width', '336');
    fireEvent.keyDown(handle, { key: 'End' });
    expect(rail).toHaveAttribute('data-rail-width', String(MAX_CONTEXT_RAIL_WIDTH));
    fireEvent.keyDown(handle, { key: 'Home' });
    expect(rail).toHaveAttribute('data-rail-width', String(MIN_CONTEXT_RAIL_WIDTH));

    // Double-click resets cleanly back to 264px.
    fireEvent.doubleClick(handle);
    expect(rail).toHaveAttribute('data-rail-width', '264');
    expect(window.localStorage.getItem(CONTEXT_RAIL_WIDTH_KEY)).toBe('264');

    // Remount restores persisted width from localStorage.
    fireEvent.keyDown(handle, { key: 'End' });
    expect(window.localStorage.getItem(CONTEXT_RAIL_WIDTH_KEY)).toBe('384');
    unmount();

    const { container: remounted } = render(
      <ChatContextRail
        api={api}
        project={makeProject()}
        instances={fixtureInstances}
        workers={[]}
        connected
      />,
    );
    expect(remounted.querySelector('.chat-context-rail')).toHaveAttribute('data-rail-width', '384');
    expect(remounted.querySelector('[style]')).toBeNull();
  });

  it('prefers onOpenWorker over onOpenTask so clicking a subagent opens its live conversation directly', async () => {
    const user = userEvent.setup();
    const onOpenWorker = vi.fn();
    const onOpenTask = vi.fn();
    const { api } = createMockApi({ gitStatus: async () => ({ is_git_repo: false }) });
    const liveWorker = makeWorker({
      task_id: 'task-live-conv',
      run_id: 'run-live-conv',
      instance_id: 'codex-one',
      current_goal: '核对实验结论与指标',
      goal: '核对实验结论与指标',
      status: 'running',
      turn_state: 'running',
      started: true,
    });

    const { container } = render(
      <ChatContextRail
        api={api}
        project={makeProject()}
        instances={fixtureInstances}
        workers={[liveWorker]}
        connected
        onOpenWorker={onOpenWorker}
        onOpenTask={onOpenTask}
      />,
    );

    expect(container.querySelector('[style]')).toBeNull();
    await user.click(screen.getByRole('button', { name: /^核对实验结论与指标/ }));
    expect(onOpenWorker).toHaveBeenCalledTimes(1);
    expect(onOpenWorker).toHaveBeenCalledWith(liveWorker);
    expect(onOpenTask).not.toHaveBeenCalled();
  });

  it('sorts needs_user workers first and keeps coordinator_only completions and questions calm without urgent badges', async () => {
    const user = userEvent.setup();
    const onOpenWorker = vi.fn();
    const { api } = createMockApi({ gitStatus: async () => ({ is_git_repo: false }) });

    const activeCoordinatorProject = makeProject({
      coordinator: { instance_id: 'codex-one', session_id: 'coord-session-1' },
      recovery: null,
      pending_questions: [
        {
          id: 'q-coord',
          task_id: 'task-coord-q',
          run_id: 'run-coord-q',
          question: '默认超参是否沿用基线？',
          answer: null,
        },
      ],
    });

    const workers: WorkerCard[] = [
      makeWorker({
        task_id: 'task-running',
        run_id: 'run-working',
        instance_id: 'codex-one',
        current_goal: '执行全量基准评测',
        goal: '执行全量基准评测',
        status: 'running',
        turn_state: 'running',
        started: true,
      }),
      makeWorker({
        task_id: 'task-coord-q',
        run_id: 'run-coord-q',
        instance_id: 'claude-one',
        current_goal: '确认基线超参（交主控答复）',
        goal: '确认基线超参（交主控答复）',
        status: 'running',
        pending_question: '默认超参是否沿用基线？',
      }),
      makeWorker({
        task_id: 'task-coord-review',
        run_id: 'run-coord-review',
        instance_id: 'codex-one',
        current_goal: '提交常规图表结果（主控验收）',
        goal: '提交常规图表结果（主控验收）',
        status: 'awaiting_review',
        submitted: true,
      }),
      makeWorker({
        task_id: 'task-user-review',
        run_id: 'run-user-review',
        instance_id: 'claude-one',
        current_goal: '最终发布结论需你亲自验收',
        goal: '最终发布结论需你亲自验收',
        status: 'awaiting_review',
        review_policy: 'user_required',
        submitted: true,
      }),
      makeWorker({
        task_id: 'task-user-approval',
        run_id: 'run-user-approval',
        instance_id: 'claude-one',
        current_goal: '授权写入实验配置',
        goal: '授权写入实验配置',
        status: 'awaiting_authorization',
        started: false,
      }),
      makeWorker({
        task_id: 'task-coord-done',
        run_id: 'run-coord-done',
        instance_id: 'codex-one',
        current_goal: '常规数据预处理已完成',
        goal: '常规数据预处理已完成',
        status: 'completed',
        exit: 'succeeded',
        submitted: true,
      }),
    ];

    const { container, rerender } = render(
      <ChatContextRail
        api={api}
        project={activeCoordinatorProject}
        instances={fixtureInstances}
        workers={workers}
        connected
        onOpenWorker={onOpenWorker}
      />,
    );

    const activeItems = [...container.querySelectorAll('.ccr-session-list[aria-label="当前任务"] > .ccr-session-item')];
    expect(activeItems.map(item => item.querySelector('.ccr-row-label')?.textContent)).toEqual([
      '授权写入实验配置',
      '最终发布结论需你亲自验收',
      '执行全量基准评测',
      '确认基线超参（交主控答复）',
      '提交常规图表结果（主控验收）',
    ]);

    // needs_user rows appear first with calm amber attention cues.
    expect(activeItems[0]).toHaveAttribute('data-attention-lane', 'needs_user');
    expect(activeItems[0]).toHaveAttribute('data-needs-user', 'true');
    expect(activeItems[0].querySelector('.ccr-avatar-wrap')).toHaveAttribute('data-status', 'waiting');
    expect(activeItems[0].querySelector('.ccr-meta-warn')).toHaveTextContent('待审批');

    expect(activeItems[1]).toHaveAttribute('data-attention-lane', 'needs_user');
    expect(activeItems[1]).toHaveAttribute('data-needs-user', 'true');
    expect(activeItems[1].querySelector('.ccr-meta-warn')).toHaveTextContent('待验收');

    // coordinator_only active rows stay quiet (no warning/danger badges or dots).
    expect(activeItems[3]).toHaveAttribute('data-attention-lane', 'coordinator_only');
    expect(activeItems[3]).not.toHaveAttribute('data-needs-user');
    expect(activeItems[3].querySelector('.ccr-avatar-wrap')).toHaveAttribute('data-status', 'coordinator');
    expect(activeItems[3].querySelector('.ccr-meta-warn')).toBeNull();
    expect(activeItems[3].querySelector('.ccr-meta-danger')).toBeNull();
    expect(activeItems[3].querySelector('.ccr-row-meta')).toHaveTextContent('等主控答复');

    expect(activeItems[4]).toHaveAttribute('data-attention-lane', 'coordinator_only');
    expect(activeItems[4]).not.toHaveAttribute('data-needs-user');
    expect(activeItems[4].querySelector('.ccr-meta-warn')).toBeNull();
    expect(activeItems[4].querySelector('.ccr-row-meta')).toHaveTextContent('等主控验收');

    // coordinator_only routine completion stays collapsed in previous without failed/urgent cues.
    const prevToggle = screen.getByRole('button', { name: /之前的任务/ });
    expect(prevToggle).not.toHaveTextContent('失败');
    await user.click(prevToggle);
    const doneRow = container.querySelector('.ccr-previous-list > .ccr-session-item')!;
    expect(doneRow).toHaveAttribute('data-attention-lane', 'coordinator_only');
    expect(doneRow).not.toHaveAttribute('data-needs-user');
    expect(doneRow.querySelector('.ccr-avatar-wrap')).toHaveAttribute('data-status', 'completed');
    expect(doneRow.querySelector('.ccr-meta-warn')).toBeNull();
    expect(doneRow.querySelector('.ccr-meta-danger')).toBeNull();

    // 1-click on a worker row opens WorkerDetail directly via onOpenWorker; secondary chevron expands inline summary.
    await user.click(screen.getByRole('button', { name: /^授权写入实验配置/ }));
    expect(onOpenWorker).toHaveBeenCalledTimes(1);
    expect(onOpenWorker).toHaveBeenCalledWith(workers[4]);

    await user.click(screen.getByRole('button', { name: '展开 授权写入实验配置 摘要' }));
    expect(screen.getByRole('button', { name: '查看详情' })).toBeVisible();

    // Without an active coordinator (e.g. coordinator in recovery), executor question & review promote to needs_user.
    rerender(
      <ChatContextRail
        api={api}
        project={makeProject({
          coordinator: { instance_id: 'codex-one', session_id: 'coord-session-1' },
          recovery: { session_id: 'coord-session-1', reason: '进程中断', available: true },
        })}
        instances={fixtureInstances}
        workers={workers}
        connected
        onOpenWorker={onOpenWorker}
      />,
    );
    const promotedItems = [...container.querySelectorAll('.ccr-session-list[aria-label="当前任务"] > .ccr-session-item')];
    expect(promotedItems.map(item => item.querySelector('.ccr-row-label')?.textContent)).toEqual([
      '授权写入实验配置',
      '确认基线超参（交主控答复）',
      '提交常规图表结果（主控验收）',
      '最终发布结论需你亲自验收',
      '执行全量基准评测',
    ]);
    expect(promotedItems[1]).toHaveAttribute('data-attention-lane', 'needs_user');
    expect(promotedItems[1]).toHaveAttribute('data-needs-user', 'true');
    expect(screen.getByText('4 项待你处理')).toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders a calm advisory write-scope overlap banner only when write_scope_warnings is non-empty and opens task detail on click', async () => {
    const user = userEvent.setup();
    const { api } = createMockApi();
    const onOpenTask = vi.fn();
    const workers: WorkerCard[] = [
      makeWorker({ task_id: 'task-a', goal: '整理清洗脚本', instance_id: 'claude-one', label: 'Claude' }),
      makeWorker({ task_id: 'task-b', goal: '补充评测指标', instance_id: 'codex-one', label: 'Codex' }),
    ];

    const { container, rerender } = render(
      <ChatContextRail
        api={api}
        project={makeProject({ write_scope_warnings: [] })}
        instances={fixtureInstances}
        workers={workers}
        connected
        onOpenTask={onOpenTask}
      />,
    );

    expect(screen.queryByRole('button', { name: /写入范围重叠/ })).toBeNull();

    rerender(
      <ChatContextRail
        api={api}
        project={makeProject({
          write_scope_warnings: [
            {
              normalized_scope: 'src/experiment/pipeline.py',
              overlap_kind: 'ExactFile',
              participants: [
                { task_id: 'task-a', run_id: 'run-a', instance_id: 'claude-one', label: 'Claude 助手' },
                { task_id: 'task-b', run_id: 'run-b', instance_id: 'codex-one', label: 'Codex 助手' },
              ],
              summary: '2 active runs overlap on src/experiment/pipeline.py (advisory only)',
            },
          ],
        })}
        instances={fixtureInstances}
        workers={workers}
        connected
        onOpenTask={onOpenTask}
      />,
    );

    await user.click(screen.getByRole('button', { name: /写入范围重叠/ }));
    const banner = screen.getByRole('list', { name: '写入范围重叠的路径' });
    expect(banner).toBeVisible();
    expect(banner).toHaveTextContent('src/experiment/pipeline.py');
    expect(banner).toHaveTextContent('同路径');
    const participantBtn = screen.getByRole('button', { name: 'Claude 助手' });
    expect(participantBtn).toHaveAttribute('title', expect.stringContaining('Claude 助手 · src/experiment/pipeline.py'));
    await user.click(participantBtn);
    expect(onOpenTask).toHaveBeenCalledWith('task-a', 'run-a');
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('opens an executor worker in 1 click from the team list while keeping member config behind its secondary toggle', async () => {
    const user = userEvent.setup();
    const onOpenWorker = vi.fn();
    const onChooseModel = vi.fn();
    const onOpenTeam = vi.fn();
    const { api } = createMockApi({ gitStatus: async () => ({ is_git_repo: false }) });

    const teamInstances = [
      {
        ...fixtureInstances[1],
        label: 'Claude Code',
        runtime_label: 'Claude Code',
        model: 'claude-sonnet-4-5',
        availability: 'available' as const,
      },
      {
        ...fixtureInstances[0],
        label: 'Codex CLI',
        runtime_label: 'Codex CLI',
        model: 'gpt-5.4',
        reasoning_effort: 'high',
        availability: 'available' as const,
      },
      {
        instance_id: 'pi-one',
        version: '1',
        label: 'Pi 助手',
        runtime: 'pi',
        runtime_label: 'Pi',
        model: null,
        configured_model: 'pi-fast',
        roles: ['executor' as const],
        availability: 'available' as const,
        detail: null,
      },
    ];

    const codexOldWorker = makeWorker({
      task_id: 'task-codex-old',
      run_id: 'run-codex-old',
      instance_id: 'codex-one',
      current_goal: '旧的评测任务',
      goal: '旧的评测任务',
      status: 'completed',
      exit: 'succeeded',
      stage: { stage: 'done', waiting_on: 'nobody', attempts: 1, last_activity_ms: 1000 },
    });
    const codexActiveWorker = makeWorker({
      task_id: 'task-codex-live',
      run_id: 'run-codex-live',
      instance_id: 'codex-one',
      current_goal: '实时重构核心引擎',
      goal: '实时重构核心引擎',
      status: 'running',
      turn_state: 'running',
      started: true,
    });
    const coordinatorExecWorker = makeWorker({
      task_id: 'task-claude-exec',
      run_id: 'run-claude-exec',
      instance_id: 'claude-one',
      current_goal: '主控兼任执行任务',
      goal: '主控兼任执行任务',
      status: 'completed',
      exit: 'succeeded',
      stage: { stage: 'done', waiting_on: 'nobody', attempts: 1, last_activity_ms: 2000 },
    });

    const { container } = render(
      <ChatContextRail
        api={api}
        project={makeProject({
          coordinator: { instance_id: 'claude-one', session_id: 'coord-sess' },
          executor_ids: ['codex-one', 'pi-one'],
        })}
        instances={teamInstances}
        workers={[codexOldWorker, codexActiveWorker, coordinatorExecWorker]}
        connected
        onOpenWorker={onOpenWorker}
        onChooseModel={onChooseModel}
        onOpenTeam={onOpenTeam}
      />,
    );

    // Executor with active worker shows live status dot in 团队 and opens in 1 click (prioritizing active over previous).
    const codexTeamBtn = screen.getByRole('button', { name: /^Codex CLI\s*执行者$/ });
    expect(codexTeamBtn.querySelector('.ccr-avatar-wrap')).toHaveAttribute('data-status', 'running');
    expect(codexTeamBtn.querySelector('.ccr-avatar-dot')).not.toBeNull();
    await user.click(codexTeamBtn);
    expect(onOpenWorker).toHaveBeenCalledTimes(1);
    expect(onOpenWorker).toHaveBeenCalledWith(codexActiveWorker);

    // Secondary toggle opens inline metadata (模型 / 思考 / 运行时 / 换模型 / 团队设置) without firing onOpenWorker.
    const codexInfoBtn = screen.getByRole('button', { name: 'Codex CLI 配置与模型' });
    expect(codexInfoBtn).toHaveAttribute('aria-expanded', 'false');
    await user.click(codexInfoBtn);
    expect(codexInfoBtn).toHaveAttribute('aria-expanded', 'true');
    expect(onOpenWorker).toHaveBeenCalledTimes(1);
    expect(screen.getByText('gpt-5.4')).toBeVisible();
    expect(screen.getByText('high')).toBeVisible();
    await user.click(screen.getByRole('button', { name: '换模型' }));
    expect(onChooseModel).toHaveBeenCalledWith('codex-one');

    // Executor with NO worker runs toggles inline metadata directly on row click.
    const piBtn = screen.getByRole('button', { name: /^Pi 助手\s*执行者$/ });
    expect(piBtn).toHaveAttribute('aria-expanded', 'false');
    await user.click(piBtn);
    expect(piBtn).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('pi-fast')).toBeVisible();
    expect(onOpenWorker).toHaveBeenCalledTimes(1);

    // Coordinator row toggles inline metadata and exposes a 查看执行会话 chip when it also has an executor run.
    const claudeBtn = screen.getByRole('button', { name: /^Claude Code\s*主控$/ });
    await user.click(claudeBtn);
    expect(claudeBtn).toHaveAttribute('aria-expanded', 'true');
    const viewExecBtn = screen.getByRole('button', { name: '查看执行会话' });
    await user.click(viewExecBtn);
    expect(onOpenWorker).toHaveBeenCalledTimes(2);
    expect(onOpenWorker).toHaveBeenLastCalledWith(coordinatorExecWorker);

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('defines CSP-safe CSS rules for every discrete width step and dark theme parity', () => {
    for (const step of CONTEXT_RAIL_WIDTH_STEPS) {
      expect(railStyles).toContain(`[data-rail-width='${step}']`);
    }
    expect(railStyles).toContain(":root[data-theme='dark'] .chat-context-rail");
    expect(railStyles).toContain('--ccr-card-border: var(--color-line)');
    expect(railStyles).toContain('--ccr-row-hover: var(--color-surface-hover)');
    expect(railStyles).toContain('--ccr-row-press: var(--color-surface-press)');
    expect(railStyles).toContain(".ccr-avatar-wrap[data-status='coordinator'] > .ccr-avatar-dot");
    expect(railStyles).toContain('prefers-reduced-motion: reduce');
  });

  it('adapts file manager action label and failure feedback for Windows, macOS, and Linux', async () => {
    const user = userEvent.setup();
    vi.spyOn(navigator, 'platform', 'get').mockReturnValue('');
    const ua = vi.spyOn(navigator, 'userAgent', 'get');

    for (const [agent, label] of [
      ['Mozilla/5.0 (Windows NT 10.0; Win64; x64)', '资源管理器'],
      ['Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)', '访达'],
      ['Mozilla/5.0 (X11; Linux x86_64)', '文件管理器'],
    ] as const) {
      ua.mockReturnValue(agent);
      const { api } = createMockApi({
        gitStatus: async () => ({ is_git_repo: false }),
        revealWorkspacePath: async () => ({ opened: false, path: '/workspace' }),
      });
      const { unmount } = render(
        <ChatContextRail
          api={api}
          project={makeProject({ project_id: `proj-${label}` })}
          instances={fixtureInstances}
          workers={[]}
          connected
        />,
      );
      const button = screen.getByRole('button', { name: label });
      expect(button).toHaveAttribute('title', label);
      await user.click(button);
      expect(await screen.findByRole('alert')).toHaveTextContent(`未能在${label}中打开工作区`);
      unmount();
    }
  });
});
