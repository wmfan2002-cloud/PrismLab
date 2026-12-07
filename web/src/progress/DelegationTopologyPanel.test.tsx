import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { AgentInstance, Approval, WorkerCard, WriteScopeWarning } from '../chat/types';
import {
  DelegationTopologyPanel,
  type DelegationTopologyQuestion,
  type DelegationTopologyTask,
} from './DelegationTopologyPanel';

const instances: AgentInstance[] = [
  {
    instance_id: 'coord-1',
    version: '1',
    label: '主控规划者',
    runtime: 'claude',
    model: 'claude-sonnet',
    roles: ['coordinator', 'executor'],
    availability: 'available',
    detail: null,
  },
  {
    instance_id: 'exec-a',
    version: '1',
    label: '实验执行A',
    runtime: 'codex',
    model: 'gpt-5',
    roles: ['executor'],
    availability: 'available',
    detail: null,
  },
  {
    instance_id: 'exec-b',
    version: '1',
    label: '检索执行B',
    runtime: 'pi',
    model: 'gemini-pro',
    roles: ['executor'],
    availability: 'available',
    detail: null,
  },
];

function makeTask(overrides: Partial<DelegationTopologyTask> & Pick<WorkerCard, 'task_id' | 'current_goal'>): DelegationTopologyTask {
  return {
    run_id: `run-${overrides.task_id}`,
    instance_id: 'exec-a',
    label: '实验执行A',
    goal: overrides.current_goal,
    revision: 1,
    status: 'running',
    delivered: true,
    started: true,
    exit: null,
    submitted: false,
    summary: null,
    artifacts: [],
    checks: [],
    pending_question: null,
    current_revision: 1,
    task_version: '1',
    control: 'active',
    submission_id: null,
    submission_revision: null,
    remaining_work: [],
    ...overrides,
  };
}

describe('DelegationTopologyPanel', () => {
  it('sorts tasks across the 4 attention lanes matching attentionContract and shows 3-question summary', () => {
    const tasks: DelegationTopologyTask[] = [
      makeTask({
        task_id: 't-done',
        current_goal: '数据清洗已完成',
        status: 'completed',
        exit: 'succeeded',
      }),
      makeTask({
        task_id: 't-review',
        current_goal: '待用户验收报告',
        status: 'awaiting_review',
        review_policy: 'user_required',
        submitted: true,
        submission_revision: 1,
      }),
      makeTask({
        task_id: 't-working',
        current_goal: '跑通基线训练',
        status: 'running',
        turn_state: 'running',
      }),
      makeTask({
        task_id: 't-coord-wait',
        current_goal: '等待主控验收草稿',
        status: 'awaiting_review',
        instance_id: 'exec-b',
        label: '检索执行B',
        submitted: true,
        submission_revision: 1,
      }),
      makeTask({
        task_id: 't-question',
        current_goal: '确认超参数边界',
        status: 'awaiting_user',
      }),
      makeTask({
        task_id: 't-approval',
        current_goal: '写入配置待批准',
        status: 'awaiting_authorization',
        run_id: null,
        started: false,
        delivered: false,
      }),
      makeTask({
        task_id: 't-failed',
        current_goal: '异常中断实验',
        status: 'failed',
        exit: 'failed',
        turn_state: 'failed',
      }),
    ];

    const approvals: Approval[] = [
      {
        id: 'app-1',
        task_id: 't-approval',
        instance_id: 'exec-a',
        kind: 'dispatch',
        summary: '允许派发任务',
      },
    ];
    const questions: DelegationTopologyQuestion[] = [
      {
        id: 'q-1',
        task_id: 't-question',
        run_id: null,
        question: '学习率采用 1e-4 还是 3e-4？',
        answer: null,
      },
    ];

    const onOpenWorker = vi.fn();
    const onOpenApproval = vi.fn();
    const onOpenQuestion = vi.fn();

    const { container } = render(
      <DelegationTopologyPanel
        tasks={tasks}
        instances={instances}
        coordinatorId="coord-1"
        pendingApprovals={approvals}
        pendingQuestions={questions}
        onOpenWorker={onOpenWorker}
        onOpenApproval={onOpenApproval}
        onOpenQuestion={onOpenQuestion}
      />,
    );

    const summary = screen.getByRole('status');
    expect(summary).toHaveTextContent('3 项待你处理 · 2 项进行中 · 1 项阻塞');

    const needsYouLane = screen.getByRole('region', { name: '等待我处理' });
    const needsYouCards = Array.from(needsYouLane.querySelectorAll<HTMLElement>('.topology-card'))
      .map(el => el.dataset.taskId);
    // Strict attentionContract ranking inside 等待我处理: approval -> question -> review.
    expect(needsYouCards).toEqual(['t-approval', 't-question', 't-review']);

    const workingLane = screen.getByRole('region', { name: '进行中' });
    expect(within(workingLane).getByText('跑通基线训练')).toBeVisible();
    expect(within(workingLane).getByText('等待主控验收草稿')).toBeVisible();
    expect(within(workingLane).getByText('等主控验收')).toBeVisible();

    const blockedLane = screen.getByRole('region', { name: '阻塞 / 异常' });
    expect(within(blockedLane).getByText('异常中断实验')).toBeVisible();

    const doneLane = screen.getByRole('region', { name: '已完成' });
    expect(within(doneLane).getByText('数据清洗已完成')).toBeVisible();

    // Direct action callbacks
    fireEvent.click(within(needsYouLane).getByRole('button', { name: '处理派发任务' }));
    expect(onOpenApproval).toHaveBeenCalledWith('app-1');

    fireEvent.click(within(needsYouLane).getByRole('button', { name: '回答提问' }));
    expect(onOpenQuestion).toHaveBeenCalledWith('q-1');

    fireEvent.click(within(workingLane).getByRole('button', { name: /跑通基线训练/ }));
    expect(onOpenWorker).toHaveBeenCalledWith('t-working');

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders unmet dependency blocker chips and stops blocking once predecessor completes', () => {
    const t1 = makeTask({ task_id: 't-prep', current_goal: '整理基线数据集', status: 'running' });
    const t2 = makeTask({
      task_id: 't-eval',
      current_goal: '运行对比消融',
      status: 'pending_execution',
      depends_on: ['t-prep'],
      stage: {
        stage: 'waiting_dependency',
        waiting_on: 'dependency',
        attempts: 0,
        open_dependencies: ['t-prep'],
      },
    });

    const onOpenWorker = vi.fn();
    const { rerender } = render(
      <DelegationTopologyPanel
        tasks={[t1, t2]}
        instances={instances}
        coordinatorId="coord-1"
        onOpenWorker={onOpenWorker}
      />,
    );

    const blockedLane = screen.getByRole('region', { name: '阻塞 / 异常' });
    const blockerBtn = within(blockedLane).getByRole('button', { name: '阻塞于 整理基线数据集' });
    expect(blockerBtn).toBeVisible();
    fireEvent.click(blockerBtn);
    expect(onOpenWorker).toHaveBeenCalledWith('t-prep');

    // Once t-prep completes and open_dependencies clears, depends_on is satisfied too.
    rerender(
      <DelegationTopologyPanel
        tasks={[
          { ...t1, status: 'completed' },
          {
            ...t2,
            status: 'running',
            depends_on: ['t-prep'],
            stage: { stage: 'working', waiting_on: 'executor', attempts: 1, open_dependencies: [] },
          },
        ]}
        instances={instances}
        coordinatorId="coord-1"
        onOpenWorker={onOpenWorker}
      />,
    );

    expect(screen.queryByText(/阻塞于/)).not.toBeInTheDocument();
    const workingLane = screen.getByRole('region', { name: '进行中' });
    expect(within(workingLane).getByText('运行对比消融')).toBeVisible();
  });

  it('switches cleanly between status lanes and executor groups and displays write-scope overlap alerts', () => {
    const warnings: WriteScopeWarning[] = [
      {
        normalized_scope: 'src/experiments/train.py',
        overlap_kind: 'ExactFile',
        summary: '两个执行者同时声明编辑 train.py',
        participants: [
          { task_id: 't-a', run_id: 'r-a', instance_id: 'exec-a', label: '实验执行A' },
          { task_id: 't-u', run_id: null, instance_id: 'coord-1', label: '主控规划者' },
        ],
      },
    ];
    const tasks: DelegationTopologyTask[] = [
      makeTask({ task_id: 't-a', current_goal: '任务 A', instance_id: 'exec-a', label: '实验执行A' }),
      makeTask({ task_id: 't-u', current_goal: '待指派任务', instance_id: null, label: '', status: 'pending_execution', run_id: null, started: false }),
      makeTask({ task_id: 't-c', current_goal: '主控执行独立会话', instance_id: 'coord-1', label: '主控规划者' }),
    ];

    const onOpenWorker = vi.fn();
    render(
      <DelegationTopologyPanel
        tasks={tasks}
        instances={instances}
        coordinatorId="coord-1"
        writeScopeWarnings={warnings}
        onOpenWorker={onOpenWorker}
      />,
    );

    const warningBanner = screen.getByRole('status', { name: '共享工作区写入范围重叠提醒' });
    expect(warningBanner).toHaveTextContent('src/experiments/train.py');
    expect(warningBanner).toHaveTextContent('同路径');
    fireEvent.click(within(warningBanner).getByRole('button', { name: '实验执行A' }));
    expect(onOpenWorker).toHaveBeenCalledWith('t-a');

    // Switch to executor view
    fireEvent.click(screen.getByRole('button', { name: '按执行者分组' }));
    expect(screen.getByRole('region', { name: '实验执行A' })).toBeVisible();
    const coordGroup = screen.getByRole('region', { name: '主控规划者' });
    expect(within(coordGroup).getByText('主控执行独立会话')).toBeVisible();
    expect(within(coordGroup).getAllByRole('img', { name: /主控/ }).length).toBeGreaterThanOrEqual(1);

    const unassignedGroup = screen.getByRole('region', { name: '未分配' });
    expect(within(unassignedGroup).getByText('待指派任务')).toBeVisible();
    expect(screen.getByLabelText('暂未分派任务的团队成员')).toHaveTextContent('检索执行B');
  });

  it('collapses completed lane when empty or large and renders clean empty state', () => {
    const manyDone = Array.from({ length: 4 }, (_, index) =>
      makeTask({ task_id: `done-${index}`, current_goal: `完成项 ${index}`, status: 'completed' }),
    );
    const { rerender } = render(
      <DelegationTopologyPanel tasks={manyDone} instances={instances} />,
    );

    const toggle = screen.getByRole('button', { name: /已完成\s*4/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('完成项 0')).not.toBeInTheDocument();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('完成项 0')).toBeVisible();

    rerender(<DelegationTopologyPanel tasks={[]} instances={instances} />);
    expect(screen.getByRole('heading', { name: '暂无委派任务' })).toBeVisible();
  });
});
