import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { instances as baseInstances, project, worker as baseWorker } from '../test/chatFixtures';
import { activity, feedDiff, feedInstances, fileChange, T0 } from '../test/feedFixtures';
import { waitsForCoordinator } from '../progress/presentation';
import CollaborationSummary from './CollaborationSummary';
import { runKey, type FeedState } from './feed/feedStore';
import type { TurnItem } from './feed/feedStore';
import { TranscriptProvider } from './transcript/context';
import TurnChangedFilesCard from './transcript/TurnChangedFilesCard';
import type { AgentInstance, WorkerCard } from './types';

const multiInstances: AgentInstance[] = [
  ...baseInstances,
  { instance_id: 'gemini-one', version: '1', label: '检索实例', runtime: 'gemini', model: null, roles: ['coordinator', 'executor'], availability: 'available', detail: null },
  { instance_id: 'omp-one', version: '1', label: '实验实例', runtime: 'omp', model: null, roles: ['coordinator', 'executor'], availability: 'available', detail: null },
];

function runningWorker(overrides: Partial<WorkerCard> = {}): WorkerCard {
  return {
    ...baseWorker,
    turn_state: 'running',
    status: 'running',
    ...overrides,
  };
}

function runningFeedEntry(card: WorkerCard, activeSinceMs: number | null): FeedState['runs'] {
  if (!card.run_id) return {};
  return {
    [runKey(card.task_id, card.run_id)]: {
      task_id: card.task_id,
      run_id: card.run_id,
      instance_id: card.instance_id ?? 'codex-one',
      turn_state: 'running',
      latest_activity: null,
      active_since_ms: activeSinceMs,
      seen_rev: '1',
    },
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe('CollaborationSummary compact subagent capsule', () => {
  it('stays completely hidden in compact mode when idle/empty or all workers are settled', () => {
    const onWork = vi.fn();
    const onAttention = vi.fn();

    const empty = render(
      <CollaborationSummary
        compact
        project={project({ status: 'idle' })}
        workers={[]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={onAttention}
      />,
    );
    expect(empty.container).toBeEmptyDOMElement();
    empty.unmount();

    const settledWorker: WorkerCard = {
      ...baseWorker,
      status: 'completed',
      exit: 'succeeded',
      turn_state: 'completed',
      submitted: true,
      submission_id: 'sub-1',
      submission_revision: 1,
      current_revision: 1,
    };
    const settled = render(
      <CollaborationSummary
        compact
        project={project({ status: 'idle' })}
        workers={[settledWorker]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={onAttention}
      />,
    );
    expect(settled.container).toBeEmptyDOMElement();
  });

  it('renders avatar, live pulse, real elapsed duration, and opens the active worker directly in compact mode', () => {
    vi.useFakeTimers();
    vi.setSystemTime(T0 + 25_000);

    const w1 = runningWorker({ task_id: 'task-1', run_id: 'run-1', instance_id: 'claude-one', label: '审查实例', current_goal: '核对检索指标' });
    const onWork = vi.fn();
    const onAttention = vi.fn();

    const { container } = render(
      <CollaborationSummary
        compact
        project={project({ status: 'running' })}
        workers={[w1]}
        runs={runningFeedEntry(w1, T0)}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={onAttention}
      />,
    );

    const section = screen.getByRole('region', { name: '协作进展' });
    expect(section).toHaveAttribute('data-compact', 'true');
    expect(section).toHaveAttribute('data-running', 'true');
    expect(container.querySelectorAll('.summary-formation-avatar')).toHaveLength(1);
    expect(container.querySelector('.summary-formation-avatar')).toHaveAttribute('data-runtime', 'claude');
    expect(container.querySelector('.pulse-live-dot')).not.toBeNull();
    expect(container.querySelector('.summary-formation-overflow')).toBeNull();
    expect(section).toHaveTextContent('审查实例 执行中');
    expect(section).toHaveTextContent('25s');

    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(section).toHaveTextContent('30s');

    fireEvent.click(container.querySelector('.collaboration-summary-main')!);
    expect(onWork).toHaveBeenCalledWith(w1);
    expect(container.querySelector('[style]')).toBeNull();
    expect(container.querySelector('style')).toBeNull();
  });

  it('omits elapsed duration when active_since_ms is unavailable instead of fabricating a timer', () => {
    const w1 = runningWorker({ task_id: 'task-1', run_id: 'run-1', instance_id: 'codex-one' });
    const { container } = render(
      <CollaborationSummary
        compact
        project={project({ status: 'running' })}
        workers={[w1]}
        runs={runningFeedEntry(w1, null)}
        instances={multiInstances}
        connected
        onWork={vi.fn()}
        onAttention={vi.fn()}
      />,
    );
    expect(container.querySelector('.collaboration-summary-elapsed')).toBeNull();
  });

  it('renders up to 3 stacked avatars plus +N overflow badge for >3 active subagents and routes primary click to lead worker', () => {
    const workers: WorkerCard[] = [
      runningWorker({ task_id: 't-1', run_id: 'r-1', instance_id: 'claude-one', label: '审查实例', current_goal: 'Share button' }),
      runningWorker({ task_id: 't-2', run_id: 'r-2', instance_id: 'codex-one', label: '分析实例', current_goal: 'Share API' }),
      runningWorker({ task_id: 't-3', run_id: 'r-3', instance_id: 'gemini-one', label: '检索实例', current_goal: 'Share tests' }),
      runningWorker({ task_id: 't-4', run_id: 'r-4', instance_id: 'omp-one', label: '实验实例', current_goal: 'Share docs' }),
      runningWorker({ task_id: 't-5', run_id: 'r-5', instance_id: 'codex-one', label: '分析实例', current_goal: 'Share QA' }),
    ];
    const onWork = vi.fn();
    const { container } = render(
      <CollaborationSummary
        compact
        project={project({ status: 'running' })}
        workers={workers}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={vi.fn()}
      />,
    );

    const avatars = [...container.querySelectorAll('.summary-formation-avatar')];
    expect(avatars).toHaveLength(3);
    expect(avatars.map(node => node.getAttribute('data-runtime'))).toEqual(['claude', 'codex', 'gemini']);
    expect(container.querySelector('.summary-formation-overflow')).toHaveTextContent('+2');
    expect(screen.getByRole('region', { name: '协作进展' })).toHaveTextContent('5 个执行者运行中');

    fireEvent.click(container.querySelector('.collaboration-summary-main')!);
    expect(onWork).toHaveBeenCalledWith(workers[0]);
  });

  it('shows interactive compact result and attention pills alongside stacked avatars when awaiting review or needing user action', () => {
    const running = runningWorker({ task_id: 't-run', run_id: 'r-run', instance_id: 'codex-one', label: '分析实例', current_goal: '执行回归测试' });
    const submitted: WorkerCard = {
      ...baseWorker,
      task_id: 't-sub',
      run_id: 'r-sub',
      instance_id: 'claude-one',
      label: '审查实例',
      current_goal: '提交审稿报告',
      status: 'awaiting_review',
      turn_state: 'completed',
      exit: 'succeeded',
      submitted: true,
      submission_id: 'sub-9',
      submission_revision: 1,
      current_revision: 1,
    };
    const onWork = vi.fn();
    const onAttention = vi.fn();
    const { container } = render(
      <CollaborationSummary
        compact
        project={project({
          status: 'running',
          pending_approvals: [{ id: 'ap-1', task_id: 't-run', instance_id: 'codex-one', kind: 'Bash', summary: '运行验证脚本' }],
        })}
        workers={[running, submitted]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={onAttention}
      />,
    );

    expect(container.querySelectorAll('.summary-formation-avatar').length).toBeGreaterThan(0);

    const resultPill = screen.getByRole('button', { name: '查看 1 项结果' });
    fireEvent.click(resultPill);
    expect(onWork).toHaveBeenCalledWith(submitted);

    const attentionPill = screen.getByRole('button', { name: '处理 1 项协作待办' });
    expect(attentionPill).toHaveTextContent('1 项待处理');
    fireEvent.click(attentionPill);
    expect(onAttention).toHaveBeenCalledTimes(1);

    // Must not collide with ChatLayout's header pending shortcut label ("查看待处理事项").
    expect(screen.queryByRole('button', { name: '查看待处理事项' })).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('does not inflate user attention badges or compact result pills with coordinator_only completions and questions when an active coordinator exists', () => {
    const activeCoordinatorProject = project({
      status: 'running',
      coordinator: { instance_id: 'codex-one', session_id: 'coord-live-1' },
      recovery: null,
      pending_questions: [
        {
          id: 'q-exec-1',
          task_id: 't-coord-q',
          run_id: 'r-coord-q',
          question: '使用哪份训练集切分？',
          answer: null,
        },
      ],
    });
    const running = runningWorker({
      task_id: 't-run-live',
      run_id: 'r-run-live',
      instance_id: 'gemini-one',
      label: '检索实例',
      current_goal: '检索相关基线论文',
    });
    const coordinatorDone: WorkerCard = {
      ...baseWorker,
      task_id: 't-coord-done',
      run_id: 'r-coord-done',
      instance_id: 'codex-one',
      label: '分析实例',
      current_goal: '常规日志归档已完成',
      status: 'completed',
      turn_state: 'completed',
      exit: 'succeeded',
      submitted: true,
      submission_id: 'sub-done',
      submission_revision: 1,
      current_revision: 1,
    };
    const coordinatorReview: WorkerCard = {
      ...baseWorker,
      task_id: 't-coord-review',
      run_id: 'r-coord-review',
      instance_id: 'claude-one',
      label: '审查实例',
      current_goal: '常规单测报告交主控验收',
      status: 'awaiting_review',
      turn_state: 'completed',
      exit: 'succeeded',
      submitted: true,
      submission_id: 'sub-review',
      submission_revision: 1,
      current_revision: 1,
    };
    const coordinatorQuestion: WorkerCard = {
      ...baseWorker,
      task_id: 't-coord-q',
      run_id: 'r-coord-q',
      instance_id: 'omp-one',
      label: '实验实例',
      current_goal: '等待主控确认切分方式',
      status: 'running',
      pending_question: '使用哪份训练集切分？',
    };

    const { container, rerender } = render(
      <CollaborationSummary
        compact
        project={activeCoordinatorProject}
        workers={[coordinatorDone, coordinatorReview, coordinatorQuestion, running]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={vi.fn()}
        onAttention={vi.fn()}
      />,
    );

    const section = screen.getByRole('region', { name: '协作进展' });
    expect(section).not.toHaveAttribute('data-attention');
    expect(container.querySelector('.collaboration-summary-attention')).toBeNull();
    expect(container.querySelector('.collaboration-summary-result')).toBeNull();
    expect(container.querySelectorAll('.summary-formation-avatar')).toHaveLength(1);
    expect(container.querySelector('.summary-formation-avatar')).toHaveAttribute('data-runtime', 'gemini');
    expect(container.querySelector('[style]')).toBeNull();

    // Routine coordinator_only completions alone stay completely hidden in compact mode.
    rerender(
      <CollaborationSummary
        compact
        project={project({
          status: 'idle',
          coordinator: { instance_id: 'codex-one', session_id: 'coord-live-1' },
          recovery: null,
        })}
        workers={[coordinatorDone]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={vi.fn()}
        onAttention={vi.fn()}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it('surfaces needs_user workers first in visible avatars and counts only true needsUser items', () => {
    const onWork = vi.fn();
    const onAttention = vi.fn();
    const runA = runningWorker({ task_id: 't-run-a', run_id: 'r-a', instance_id: 'codex-one', label: '分析实例', current_goal: '跑实验 A' });
    const runB = runningWorker({ task_id: 't-run-b', run_id: 'r-b', instance_id: 'gemini-one', label: '检索实例', current_goal: '跑实验 B' });
    const runC = runningWorker({ task_id: 't-run-c', run_id: 'r-c', instance_id: 'omp-one', label: '实验实例', current_goal: '跑实验 C' });
    const coordDone: WorkerCard = {
      ...baseWorker,
      task_id: 't-done-coord',
      run_id: 'r-done-coord',
      instance_id: 'codex-one',
      label: '分析实例',
      current_goal: '常规清理已完成',
      status: 'completed',
      turn_state: 'completed',
      exit: 'succeeded',
      submitted: true,
      submission_id: 'sub-clean',
      submission_revision: 1,
      current_revision: 1,
    };
    const needsApproval: WorkerCard = {
      ...baseWorker,
      task_id: 't-approval',
      run_id: 'r-approval',
      instance_id: 'claude-one',
      label: '审查实例',
      current_goal: '批准删除临时数据目录',
      status: 'awaiting_authorization',
      started: false,
    };

    const { container } = render(
      <CollaborationSummary
        compact
        project={project({
          status: 'running',
          coordinator: { instance_id: 'codex-one', session_id: 'coord-live-1' },
          recovery: null,
          pending_approvals: [
            { id: 'ap-del', task_id: 't-approval', instance_id: 'claude-one', kind: 'Bash', summary: '删除临时数据目录' },
          ],
        })}
        workers={[coordDone, runA, runB, runC, needsApproval]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={onAttention}
      />,
    );

    const section = screen.getByRole('region', { name: '协作进展' });
    expect(section).toHaveAttribute('data-attention', 'true');

    // needs_user worker (claude) surfaces first ahead of the 3 running workers, with +1 overflow.
    const avatars = [...container.querySelectorAll('.summary-formation-avatar')];
    expect(avatars).toHaveLength(3);
    expect(avatars.map(node => node.getAttribute('data-runtime'))).toEqual(['claude', 'codex', 'gemini']);
    expect(container.querySelector('.summary-formation-overflow')).toHaveTextContent('+1');

    // User-action pill counts ONLY the 1 true needs_user approval, ignoring coordinator_only completion.
    const attentionPill = screen.getByRole('button', { name: '处理 1 项协作待办' });
    expect(attentionPill).toHaveTextContent('1 项待处理');

    // Clicking the main capsule routes directly to the prioritized needs_user worker.
    fireEvent.click(container.querySelector('.collaboration-summary-main')!);
    expect(onWork).toHaveBeenCalledWith(needsApproval);

    fireEvent.click(attentionPill);
    expect(onAttention).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[style]')).toBeNull();
    expect(container.querySelector('style')).toBeNull();
  });

  it('uses the shared coordinator-wait rule and surfaces unbound or user-owned questions as attention', () => {
    const coordinatorProject = project({
      status: 'running',
      coordinator: { instance_id: 'codex-one', session_id: 'coord-live-1' },
      recovery: null,
    });
    expect(waitsForCoordinator(coordinatorProject, { task_id: 'task-one', run_id: undefined })).toBe(false);
    expect(waitsForCoordinator(coordinatorProject, {
      task_id: 'task-one',
      run_id: 'run-one',
      stage: { waiting_on: 'user' },
    })).toBe(false);
    expect(waitsForCoordinator(coordinatorProject, {
      task_id: 'task-one',
      run_id: 'run-one',
      stage: { waiting_on: 'coordinator' },
    })).toBe(true);
    expect(waitsForCoordinator(project({
      ...coordinatorProject,
      recovery: { session_id: 'coord-live-1', reason: '进程中断', available: true },
    }), { task_id: 'task-one', run_id: 'run-one' })).toBe(false);

    const { container } = render(
      <CollaborationSummary
        compact
        project={project({
          ...coordinatorProject,
          pending_questions: [{ id: 'q-unbound', task_id: 'task-missing-run', question: '采用哪种切分？', answer: null }],
        })}
        workers={[]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={vi.fn()}
        onAttention={vi.fn()}
      />,
    );
    expect(screen.getByRole('button', { name: '处理 1 项协作待办' })).toHaveTextContent('1 项待处理');
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('counts needs_review stages as coordinator work even before status becomes awaiting_review', () => {
    const running = runningWorker({ task_id: 'task-live', run_id: 'run-live', current_goal: '继续跑实验' });
    const reviewWorker: WorkerCard = {
      ...baseWorker,
      task_id: 'task-review-stage',
      run_id: 'run-review-stage',
      current_goal: '分析实验结果',
      status: 'running',
      turn_state: 'completed',
      submitted: true,
      stage: { stage: 'needs_review', waiting_on: 'coordinator', attempts: 1 },
    };
    const onWork = vi.fn();
    const { container } = render(
      <CollaborationSummary
        project={project({
          status: 'running',
          coordinator: { instance_id: 'codex-one', session_id: 'coord-live-1' },
          recovery: null,
        })}
        workers={[running, reviewWorker]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={vi.fn()}
      />,
    );

    const waitingPill = screen.getByRole('button', { name: /等主控 · 1 项/ });
    fireEvent.click(waitingPill);
    expect(onWork).toHaveBeenCalledWith(reviewWorker);
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('routes a coordinator-wait shortcut with no worker inbox item to general work, not user attention', () => {
    const onWork = vi.fn();
    const onAttention = vi.fn();
    const running = runningWorker({ task_id: 'task-live', run_id: 'run-live' });
    const { container } = render(
      <CollaborationSummary
        project={project({
          status: 'running',
          coordinator: { instance_id: 'codex-one', session_id: 'coord-live-1' },
          recovery: null,
          pending_questions: [{ id: 'q-unlisted', task_id: 'task-unlisted', run_id: 'run-unlisted', question: '等待主控答复', answer: null }],
        })}
        workers={[running]}
        runs={{}}
        instances={multiInstances}
        connected
        onWork={onWork}
        onAttention={onAttention}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /等主控 · 1 项/ }));
    expect(onWork.mock.calls.at(-1)).toHaveLength(0);
    expect(onAttention).not.toHaveBeenCalled();
    expect(container.querySelector('[style]')).toBeNull();
  });
});

describe('TurnChangedFilesCard CodexHost-style summary and diff review', () => {
  it('renders nothing when the turn has no file_change activities', () => {
    const { container } = render(
      <TranscriptProvider instances={feedInstances}>
        <TurnChangedFilesCard turnId="turn-empty" items={[{ kind: 'activity', activity: activity() }]}/>
      </TranscriptProvider>,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it('renders a multi-file summary card with right-aligned review cue, expands aligned file rows, opens files, and loads inline diff', async () => {
    const onOpenFile = vi.fn();
    const loadDetail = vi.fn(async () => feedDiff);
    const items: TurnItem[] = [{ kind: 'activity', activity: fileChange }];

    const { container } = render(
      <TranscriptProvider instances={feedInstances} loaders={{ detail: loadDetail }} onOpenFile={onOpenFile}>
        <TurnChangedFilesCard turnId="turn-multi" items={items}/>
      </TranscriptProvider>,
    );

    const card = screen.getByRole('region', { name: '本轮已修改 2 个文件' });
    const header = within(card).getByRole('button', { name: /已修改 2 个文件/ });
    expect(header).toHaveAttribute('aria-expanded', 'false');
    expect(header).toHaveTextContent('+12');
    expect(header).toHaveTextContent('−3');
    expect(header).toHaveTextContent('审查');

    fireEvent.click(header);
    expect(header).toHaveAttribute('aria-expanded', 'true');
    expect(header).toHaveTextContent('收起');

    const rows = within(card).getAllByRole('listitem');
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent('修改');
    expect(rows[0]).toHaveTextContent('feed.rs');
    expect(rows[0]).toHaveTextContent('crates/prismlab-web/src');
    expect(rows[0]).toHaveTextContent('+12');
    expect(rows[0]).toHaveTextContent('−3');

    expect(rows[1]).toHaveTextContent('.env');
    expect(rows[1]).toHaveTextContent('已隐藏');

    fireEvent.click(within(rows[0]).getByRole('button', { name: /feed\.rs/ }));
    expect(onOpenFile).toHaveBeenCalledWith({ path: 'crates/prismlab-web/src/feed.rs' });

    const diffToggle = within(rows[0]).getByRole('button', { name: '差异' });
    expect(diffToggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(diffToggle);
    expect(diffToggle).toHaveAttribute('aria-expanded', 'true');
    expect(diffToggle).toHaveTextContent('收起差异');

    await waitFor(() => expect(loadDetail).toHaveBeenCalledWith(fileChange.id, 'd1'));
    await waitFor(() => {
      const diffView = container.querySelector('.diff-view');
      expect(diffView).not.toBeNull();
      expect(diffView).toHaveTextContent('limit == 0 || limit > 500');
    });
    expect(container.querySelector('[style]')).toBeNull();
    expect(container.querySelector('style')).toBeNull();
  });

  it('renders a single-file card with the same crisp review cue, inline diff expansion, and workspace open action', async () => {
    const onOpenFile = vi.fn();
    const loadDetail = vi.fn(async () => feedDiff);
    const singleChange = activity({
      id: 'act:turn-s1:patch',
      kind: 'file_change',
      tool_name: 'apply_patch',
      summary: 'crates/prismlab-web/src/feed.rs',
      files: [{ path: 'crates/prismlab-web/src/feed.rs', hidden: false, change: 'modified', additions: 12, deletions: 3, detail_id: 'd1' }],
    });

    const { container } = render(
      <TranscriptProvider instances={feedInstances} loaders={{ detail: loadDetail }} onOpenFile={onOpenFile}>
        <TurnChangedFilesCard turnId="turn-single" items={[{ kind: 'activity', activity: singleChange }]}/>
      </TranscriptProvider>,
    );

    const card = screen.getByRole('region', { name: '本轮修改的文件' });
    expect(card).toHaveClass('is-single');
    expect(card).toHaveTextContent('feed.rs');
    expect(card).toHaveTextContent('crates/prismlab-web/src');
    expect(card).toHaveTextContent('+12');
    expect(card).toHaveTextContent('−3');

    fireEvent.click(within(card).getByRole('button', { name: /feed\.rs/ }));
    expect(onOpenFile).toHaveBeenCalledWith({ path: 'crates/prismlab-web/src/feed.rs' });

    const reviewBtn = within(card).getByRole('button', { name: '审查' });
    expect(reviewBtn).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(reviewBtn);
    expect(reviewBtn).toHaveAttribute('aria-expanded', 'true');
    expect(reviewBtn).toHaveTextContent('收起');

    await waitFor(() => expect(loadDetail).toHaveBeenCalledWith(singleChange.id, 'd1'));
    await waitFor(() => {
      const diffView = container.querySelector('.diff-view');
      expect(diffView).not.toBeNull();
      expect(diffView).toHaveTextContent('limit == 0 || limit > 500');
    });
    expect(container.querySelector('[style]')).toBeNull();
  });
});
