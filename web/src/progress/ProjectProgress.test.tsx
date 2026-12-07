import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, project, worker } from '../test/chatFixtures';
import { task } from '../test/fixtures';
import { fileMaterial, material } from '../test/materialFixtures';
import { plan } from '../test/customizationFixtures';
import type { Message, ProjectSnapshot } from '../chat/types';
import ProjectProgress from './ProjectProgress';
import { groupProjectMaterials, projectQuestions, tasksNeedingAction } from './presentation';

function setup(snapshot = project(), taskItems = [task()], materialItems = [material(), fileMaterial()], workers = [worker]) {
  const api = new ApiClient('test');
  const tasks = vi.fn().mockResolvedValue({ items: taskItems, next_after: null });
  const readTask = vi.fn().mockResolvedValue(task());
  vi.spyOn(api, 'forProject').mockReturnValue({ tasks, task: readTask } as unknown as ApiClient);
  vi.spyOn(api, 'materials').mockResolvedValue({ items: materialItems, total: materialItems.length, next_after: null });
  const plans = vi.spyOn(api, 'plans').mockResolvedValue({ items: [] });
  const props = { api, project: snapshot, instances, workers, connected: true, onClose: vi.fn(), onFailure: vi.fn(), onTask: vi.fn(), onRun: vi.fn(), onMaterial: vi.fn(), onQuestion: vi.fn(), onApproval: vi.fn(), onRecovery: vi.fn(), onHandoff: vi.fn(), onAuthorization: vi.fn() };
  return { props, tasks, plans, readTask };
}

describe('project facts and progress', () => {
  it('shows the recorded plan without requiring a duplicate material and returns from its details to the same row', async () => {
    const b = setup(project(), [], [], []); b.plans.mockResolvedValue({ items: [plan()] });
    render(<ProjectProgress {...b.props}/>);
    const row = await screen.findByRole('button', { name: '查看计划：证据比较' }); row.focus(); fireEvent.click(row);
    expect(screen.getByRole('dialog', { name: '工作计划' })).toBeVisible(); expect(screen.queryByRole('dialog', { name: '项目进展' })).not.toBeInTheDocument();
    expect(b.props.onClose).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '返回进展' }));
    await waitFor(() => expect(row).toHaveFocus()); expect(screen.getByRole('dialog', { name: '项目进展' })).toBeVisible();
    expect(screen.queryByText('还没有目标与计划记录')).not.toBeInTheDocument(); expect(screen.queryByText(/还没有已记录的工作计划/)).not.toBeInTheDocument();
  });
  it('names a plan approval and routes both the progress action and draft detail to that exact request', async () => {
    const approval = { id: 'plan-request', instance_id: 'codex-one', task_id: null, kind: 'plan', summary: '原确认说明', proposed_plan: plan() };
    const b = setup(project({ pending_approvals: [approval] }), [], [], []); b.plans.mockResolvedValue({ items: [plan()] });
    render(<ProjectProgress {...b.props}/>);
    const actions = within(screen.getByRole('region', { name: '需要处理' }));
    fireEvent.click(actions.getByRole('button', { name: '待确认工作计划 证据比较' })); expect(b.props.onApproval).toHaveBeenLastCalledWith('plan-request');
    fireEvent.click(await screen.findByRole('button', { name: '查看计划：证据比较' }));
    fireEvent.click(screen.getByRole('button', { name: '核对并确认计划' })); expect(b.props.onApproval).toHaveBeenCalledTimes(2);
  });
  it('opens the actual task from a generated plan and refreshes plans with the progress page', async () => {
    const b = setup(); b.plans.mockResolvedValue({ items: [plan({ state: 'materialized', tasks: [{ step_id: 'collect', task_id: 'planned-task' }] })] });
    b.readTask.mockResolvedValue(task({ id: 'planned-task', project_id: b.props.project.project_id }));
    render(<ProjectProgress {...b.props}/>); await screen.findByRole('button', { name: '查看计划：证据比较' });
    await waitFor(() => expect(screen.getByRole('button', { name: '刷新进展' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '刷新进展' })); await waitFor(() => expect(b.plans).toHaveBeenCalledTimes(2));
    fireEvent.click(screen.getByRole('button', { name: '查看计划：证据比较' }));
    await waitFor(() => expect(b.readTask).toHaveBeenCalledWith('planned-task'));
    fireEvent.click(screen.getByRole('button', { name: /^打开任务 · / })); expect(b.props.onTask).toHaveBeenCalledWith('planned-task'); expect(b.props.onClose).toHaveBeenCalledOnce();
  });
  it('groups explicit goal categories and orders by time rather than ID or title', () => {
    const values = [material({ material_id: 'z', category: 'goal', created_at_ms: '1' }), material({ material_id: 'a', category: '目标', created_at_ms: '3' }), material({ material_id: 'b', category: '自定', title: '这是一个目标', created_at_ms: '5' }), material({ material_id: 'c', category: 'decision', created_at_ms: '3' })];
    const result = groupProjectMaterials(values);
    expect(result.goals.map(item => item.material_id)).toEqual(['a', 'c', 'z']); expect(result.evidence.map(item => item.material_id)).toEqual(['b']);
    expect(tasksNeedingAction([task({ status: 'completed' }), task({ status: 'awaiting_review' }), task({ status: 'needs_attention' })])).toHaveLength(2);
  });
  it('keeps current task r2, old run/submission r1 and failed native exit as separate facts', async () => {
    const { props } = setup(project(), [task({ status: 'completed', current_revision: { number: 2, requirements: { ...task().current_revision.requirements, goal: '当前目标 r2' }, reason: '调整' } })], [material()], [{ ...worker, status: 'completed', exit: 'failed', revision: 1, current_revision: 2, submitted: true, submission_revision: 1, artifacts: [], material_count: 2 }]);
    render(<ProjectProgress {...props}/>);
    expect(await screen.findByText('当前目标 r2')).toBeVisible();
    const section = screen.getByRole('region', { name: '当前工作' });
    expect(within(section).getByText('当前要求 r2')).toBeVisible(); expect(within(section).getByText(/运行 r1 · 提交 r1/)).toBeVisible(); expect(within(section).getByText(/原生失败退出/)).toBeVisible();
    expect(screen.queryByText(/没有成果|无成果|未列出产物/)).not.toBeInTheDocument();
    fireEvent.click(within(section).getByRole('button', { name: /查看这次运行/ })); expect(props.onRun).toHaveBeenCalledWith('task-one', 'run-one'); expect(props.onClose).toHaveBeenCalledOnce();
  });
  it('opens an exact material version and the exact origin, while originless records remain readable', async () => {
    const { props } = setup(); render(<ProjectProgress {...props}/>);
    fireEvent.click(await screen.findByRole('button', { name: /研究问题与验证计划/ })); expect(props.onMaterial).toHaveBeenCalledWith({ material_id: 'material-plan', version: '1' });
    fireEvent.click(screen.getByRole('button', { name: /来源运行 · r1/ })); expect(props.onRun).toHaveBeenCalledWith('task-one', 'run-one');
    fireEvent.click(screen.getByRole('button', { name: /任务管理/ })); expect(props.onTask).toHaveBeenCalledWith();
  });
  it('counts questions by their real state and delegates every decision to its original action', async () => {
    const native = { response_delivery: 'not_queued' } as ProjectSnapshot['question_history'][number]['native'];
    const snapshot = project({ pending_questions: [{ id: 'q1', task_id: 'task-one', question: '选择证据', answer: null }, { id: 'closed', task_id: null, question: '已撤回', answer: null, closed_reason: '撤回' }], question_history: [{ id: 'q2', task_id: 'task-one', question: '答复未投递', answer: '答案', native } as ProjectSnapshot['question_history'][number]], pending_approvals: [{ id: 'approval', task_id: 'task-one', instance_id: 'codex-one', kind: 'dispatch', summary: '原拒绝未送达', recorded_decision: 'deny' }], recovery: { session_id: 's0', reason: '主控待恢复', available: true }, recovery_items: [{ session_id: 's1', instance_id: 'codex-one', role: 'executor', task_id: 'task-one', run_id: 'run-one', revision: 1, can_resume: false, can_end: true, can_start_new: false, reason: '执行者待恢复' }], handoff_pending: true, handoff_recovery: {} as ProjectSnapshot['handoff_recovery'] });
    expect(projectQuestions(snapshot).unanswered).toHaveLength(1); expect(projectQuestions(snapshot).delivery).toHaveLength(1);
    const { props } = setup(snapshot); render(<ProjectProgress {...props}/>); await within(screen.getByRole('region', { name: '当前工作' })).findByText(task().current_revision.requirements.goal);
    const section = within(screen.getByRole('region', { name: '需要处理' }));
    expect(section.queryByRole('button', { name: /任务待批准/ })).not.toBeInTheDocument();
    fireEvent.click(section.getByRole('button', { name: /待答问题/ })); expect(props.onQuestion).toHaveBeenCalledWith('q1');
    fireEvent.click(section.getByRole('button', { name: /答复投递待处理/ })); expect(props.onQuestion).toHaveBeenCalledWith('q2');
    fireEvent.click(section.getByRole('button', { name: /拒绝通知待重试/ })); expect(props.onApproval).toHaveBeenCalledWith('approval');
    fireEvent.click(section.getByRole('button', { name: /主控原生会话待恢复/ })); expect(props.onRecovery).toHaveBeenCalledWith();
    fireEvent.click(section.getByRole('button', { name: /执行者运行待核对/ })); expect(props.onRecovery).toHaveBeenCalledWith(snapshot.recovery_items[0]);
    fireEvent.click(section.getByRole('button', { name: /主控交接待恢复/ })); expect(props.onHandoff).toHaveBeenCalledOnce();
    fireEvent.click(section.getByRole('button', { name: /用量设置/ })); expect(props.onAuthorization).toHaveBeenCalledOnce();
  });
  it('distinguishes recovery targets with the same reason and passes each original item unchanged', async () => {
    const common = { reason: '连接中断，原会话需要核对', can_resume: false, can_end: true, can_start_new: false };
    const coordinator = { ...common, session_id: 'main-session', instance_id: 'codex-one', role: 'coordinator' as const, task_id: null, run_id: null, revision: null };
    const executor = { ...common, session_id: 'worker-session', instance_id: 'claude-one', role: 'executor' as const, task_id: 'task-with-a-long-stable-identifier', run_id: 'run-with-a-long-stable-identifier', revision: 2 };
    const { props } = setup(project({ recovery_items: [coordinator, executor] })); render(<ProjectProgress {...props}/>);
    await within(screen.getByRole('region', { name: '当前工作' })).findByText(task().current_revision.requirements.goal);
    const section = within(screen.getByRole('region', { name: '需要处理' }));
    const main = section.getByRole('button', { name: /主控原生会话待核对 分析实例 连接中断/ });
    const worker = section.getByRole('button', { name: /执行者运行待核对 审查实例 连接中断/ });
    expect(main).not.toHaveTextContent('任务 '); expect(main).not.toHaveTextContent('运行 ');
    expect(worker).toHaveTextContent('任务名称未记录'); expect(worker).toHaveTextContent('待核对的运行 · 要求 r2'); expect(worker).not.toHaveTextContent(executor.task_id); expect(worker).not.toHaveTextContent(executor.run_id);
    fireEvent.click(main); expect(props.onRecovery.mock.calls[0][0]).toBe(coordinator);
    fireEvent.click(worker); expect(props.onRecovery.mock.calls[1][0]).toBe(executor);
    expect(props.onClose).toHaveBeenCalledTimes(2);
  });
  it('shows one recovery entry when the coordinator summary and item refer to the same session', async () => {
    const item = { session_id: 'same-session', instance_id: 'codex-one', role: 'coordinator' as const, task_id: null, run_id: null, revision: null, reason: '需要核对', can_resume: true, can_end: true, can_start_new: false };
    const { props } = setup(project({ recovery: { session_id: 'same-session', reason: '需要核对', available: true }, recovery_items: [item] })); render(<ProjectProgress {...props}/>);
    await within(screen.getByRole('region', { name: '当前工作' })).findByText(task().current_revision.requirements.goal);
    expect(screen.queryByRole('button', { name: /主控原生会话待恢复/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /主控原生会话待核对/ })); expect(props.onRecovery.mock.calls[0][0]).toBe(item);
  });
  it('keeps recovery reachable without optional context or a loaded instance label', async () => {
    const item = { session_id: 'sparse-session', instance_id: 'unknown-long-instance-identifier', role: 'executor' as const, task_id: null, run_id: null, revision: null, reason: '需要核对', can_resume: false, can_end: true, can_start_new: false };
    const { props } = setup(project({ recovery_items: [item] })); render(<ProjectProgress {...props}/>);
    await within(screen.getByRole('region', { name: '当前工作' })).findByText(task().current_revision.requirements.goal);
    const button = screen.getByRole('button', { name: /执行者运行待核对 助手名称未记录 需要核对/ });
    expect(button).not.toHaveTextContent(/null|undefined/); expect(button).toBeEnabled();
    fireEvent.click(button); expect(props.onRecovery.mock.calls[0][0]).toBe(item);
  });
  it('preserves withdrawn as a Run fact and puts awaiting review/attention in needs action', async () => {
    const { props } = setup(project(), [task({ status: 'pending_execution' }), task({ id: 'review', status: 'awaiting_review' }), task({ id: 'attention', status: 'needs_attention' })], [], [{ ...worker, status: 'withdrawn', started: false, withdrawal: { command_id: 'w', reason: '撤回' } }]);
    render(<ProjectProgress {...props}/>); expect(await screen.findByText(/派发已撤回 · 未开工/)).toBeVisible();
    const section = within(screen.getByRole('region', { name: '需要处理' })); expect(section.getByRole('button', { name: /待验收/ })).toBeVisible(); expect(section.getByRole('button', { name: /任务待核对/ })).toBeVisible();
  });
  it('keeps old no-coordinator projects valid, with no writes while paused and clear empty states', async () => {
    const { props } = setup(project({ status: 'paused', authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 } }), [], [], []);
    render(<ProjectProgress {...props}/>); expect(await screen.findByText('还没有任务')).toBeVisible(); expect(screen.getByText(/查看进展不会恢复执行/)).toBeVisible();
    expect(screen.getByText(/暂无需要你处理的事项/)).toBeVisible(); expect(props.onAuthorization).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '记录目标或决定' })); expect(props.onMaterial).toHaveBeenCalledWith();
  });
  it('keeps new unscheduled work accessible without filling the decision list with duplicate approval-looking cards', async () => {
    const values = Array.from({ length: 7 }, (_, i) => task({ id: `planned-${i}`, status: 'awaiting_authorization', current_revision: { ...task().current_revision, requirements: { ...task().current_revision.requirements, goal: `工作 ${i}` } } }));
    const b = setup(project(), values, [], []); render(<ProjectProgress {...b.props}/>);
    const pending = within(screen.getByRole('region', { name: '需要处理' }));
    const more = await pending.findByText('待安排的任务 · 7');
    pending.getAllByRole('button', { name: /查看待派发任务/ }).forEach(button => expect(button).not.toBeVisible());
    fireEvent.click(more); expect(pending.getAllByRole('button', { name: /查看待派发任务/ })).toHaveLength(7);
    fireEvent.click(pending.getByRole('button', { name: '查看待派发任务 工作 6' })); expect(b.props.onTask).toHaveBeenCalledWith('planned-6');
  });
  it('does not invent no pending work on incomplete reads and keeps stale/disconnected facts labeled', async () => {
    const { props, tasks } = setup(); tasks.mockRejectedValue(new ApiError('offline', '读取失败'));
    const { rerender } = render(<ProjectProgress {...props}/>);
    expect(await screen.findByText('任务索引尚未完整读取，请刷新。')).toBeVisible(); expect(screen.queryByText(/暂无需要你处理的事项/)).not.toBeInTheDocument();
    rerender(<ProjectProgress {...props} connected={false}/>); expect(screen.getByText(/连接中断，已载入内容保留/)).toBeVisible(); expect(screen.getByRole('button', { name: '刷新进展' })).toBeDisabled();
  });
  it('folds long lists only after the complete index is available, keeping all records reachable', async () => {
    const records = Array.from({ length: 6 }, (_, i) => material({ material_id: `m-${i}`, title: `目标 ${i}` }));
    const { props } = setup(project(), [], records, []); render(<ProjectProgress {...props}/>);
    await screen.findByRole('button', { name: /目标 0/ });
    fireEvent.click(screen.getByText('查看其余 1 项目标与计划')); expect(screen.getByRole('button', { name: /目标 5/ })).toBeVisible();
  });

  it('switches to 委派拓扑 view with authoritative snapshot, task, and scope warning facts and wires navigation callbacks', async () => {
    const snapshot = project({
      coordinator: { instance_id: 'codex-one', session_id: 's-coord' },
      pending_approvals: [
        { id: 'apr-topo', task_id: 'task-one', instance_id: 'claude-one', kind: 'dispatch', summary: '批准执行测试' },
      ],
      pending_questions: [
        { id: 'q-topo', task_id: 'task-q', question: '使用哪组超参数？', answer: null },
      ],
      write_scope_warnings: [
        {
          normalized_scope: 'src/shared.ts',
          overlap_kind: 'ExactFile',
          participants: [{ task_id: 'task-one', run_id: 'run-one', instance_id: 'claude-one', label: '审查实例' }],
          summary: '多个任务均写入 src/shared.ts',
        },
      ],
    });
    const questionWorker = {
      ...worker,
      task_id: 'task-q',
      run_id: 'run-q',
      instance_id: 'claude-one',
      label: '审查实例',
      current_goal: '调参实验',
      goal: '调参实验',
      pending_question: '使用哪组超参数？',
      stage: { stage: 'needs_user' as const, reason: 'user_question', waiting_on: 'user' as const, attempts: 1 },
    };
    const { props } = setup(snapshot, [task()], [material()], [worker, questionWorker]);
    const { container } = render(<ProjectProgress {...props} />);

    expect(screen.getByRole('button', { name: '进展概览' })).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(screen.getByRole('button', { name: '委派拓扑' }));

    expect(screen.getByRole('button', { name: '委派拓扑' })).toHaveAttribute('aria-pressed', 'true');
    const topology = await screen.findByRole('region', { name: '委派拓扑' });
    expect(within(topology).getByText('src/shared.ts')).toBeVisible();
    expect(within(topology).getByText('调参实验')).toBeVisible();
    expect(container.innerHTML).not.toMatch(/style=|<style/i);

    fireEvent.click(within(topology).getByRole('button', { name: /^处理/ }));
    expect(props.onApproval).toHaveBeenCalledWith('apr-topo');
    expect(props.onClose).toHaveBeenCalledTimes(1);

    fireEvent.click(within(topology).getByRole('button', { name: /回答提问|代答提问/ }));
    expect(props.onQuestion).toHaveBeenCalledWith('q-topo');
    expect(props.onClose).toHaveBeenCalledTimes(2);

    fireEvent.click(within(topology).getByRole('button', { name: /调参实验/ }));
    expect(props.onTask).toHaveBeenCalledWith('task-q');
    expect(props.onClose).toHaveBeenCalledTimes(3);
  });

  it('loads 通讯审计 lazily from api.messages and routes task links via onRun/onTask', async () => {
    const page1: Message[] = [
      {
        id: 'msg-dispatch',
        sequence: '1',
        author: 'coordinator',
        instance_id: 'codex-one',
        recipient: 'claude-one',
        task_id: 'task-one',
        run_id: 'run-one',
        kind: 'text',
        text: '请完成单元测试与回归核对',
        delivery: 'processed',
        delivery_applicable: true,
        turn_id: 'turn-1',
      },
    ];
    const snapshot = project({ coordinator: { instance_id: 'codex-one', session_id: 's-coord' } });
    const { props } = setup(snapshot, [task({ id: 'task-one' })], [], [worker]);
    const messagesSpy = vi
      .spyOn(props.api, 'messages')
      .mockResolvedValueOnce({ items: page1, next_after: null });

    const { container } = render(<ProjectProgress {...props} />);
    expect(messagesSpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: '通讯审计' }));

    await waitFor(() => expect(messagesSpy).toHaveBeenCalledWith(snapshot.project_id, null));
    const comms = screen.getByRole('region', { name: '通讯审计' });
    expect(within(comms).getByText('请完成单元测试与回归核对')).toBeVisible();
    expect(container.innerHTML).not.toMatch(/style=|<style/i);

    fireEvent.click(within(comms).getByRole('button', { name: /^查看任务：/ }));
    expect(props.onRun).toHaveBeenCalledWith('task-one', 'run-one');
    expect(props.onClose).toHaveBeenCalledOnce();
  });
});
