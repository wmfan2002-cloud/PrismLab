import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { AgentInstance, Message } from '../chat/types';
import { CommsAuditFeed } from './CommsAuditFeed';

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
    label: '分析实例 A',
    runtime: 'codex',
    model: 'gpt-5',
    roles: ['executor'],
    availability: 'available',
    detail: null,
  },
  {
    instance_id: 'exec-b',
    version: '1',
    label: '检索实例 B',
    runtime: 'opencode',
    model: 'deepseek',
    roles: ['executor'],
    availability: 'available',
    detail: null,
  },
];

const longText = `${'跨实例通讯正文字段需要支持折叠预览，确保长内容不会撑破审计流列表。'.repeat(6)}末尾关键结论`;

const messages: Message[] = [
  {
    id: 'm-dispatch',
    sequence: '1',
    author: 'coordinator',
    instance_id: 'coord-1',
    recipient: 'exec-a',
    task_id: 'task-1',
    run_id: 'run-1',
    kind: 'text',
    text: JSON.stringify({
      task: 'task-1',
      run: 'run-1',
      revision: 1,
      requirements: {
        goal: '验证消融曲线',
        work_scope: 'src/eval',
        deliverables: ['eval.md'],
        acceptance_criteria: ['通过测试'],
      },
    }),
    display_text: '请验证消融曲线并记录指标差异。',
    delivery: 'processed',
    delivery_applicable: true,
    turn_id: 't-1',
  },
  {
    id: 'm-question',
    sequence: '2',
    author: 'executor',
    instance_id: 'exec-b',
    recipient: 'coord-1',
    task_id: 'task-2',
    run_id: 'run-2',
    kind: 'question',
    text: JSON.stringify({ question: '是否保留对照组 3 的异常样本？' }),
    display_text: '提问：是否保留对照组 3 的异常样本？',
    delivery: 'queued',
    delivery_applicable: true,
    turn_id: null,
  },
  {
    id: 'm-submission',
    sequence: '3',
    author: 'executor',
    instance_id: 'exec-a',
    recipient: null,
    task_id: 'task-1',
    run_id: 'run-1',
    kind: 'submission',
    text: '{}',
    display_text: longText,
    delivery: 'accepted',
    delivery_applicable: false,
    turn_id: null,
  },
  {
    id: 'm-status-fail',
    sequence: '4',
    author: 'lab',
    instance_id: 'exec-b',
    recipient: 'coord-1',
    task_id: 'task-2',
    run_id: 'run-2',
    kind: 'status',
    text: '反馈通知投递失败',
    display_text: '主控回复写入执行者通道失败，等待重试。',
    delivery: 'failed',
    delivery_applicable: true,
    turn_id: null,
  },
];

describe('CommsAuditFeed', () => {
  it('displays <Sender> -> <Recipient> flow, delivery badges, task links, and bounded collapsible preview', () => {
    const onOpenTask = vi.fn();
    const { container } = render(
      <CommsAuditFeed
        messages={messages}
        instances={instances}
        coordinatorId="coord-1"
        taskTitles={{ 'task-1': '验证消融曲线', 'task-2': '对照组样本排查' }}
        onOpenTask={onOpenTask}
      />,
    );

    const list = screen.getByRole('list', { name: '通讯审计列表' });
    const rows = within(list).getAllByRole('listitem');
    expect(rows).toHaveLength(4);

    // Row 0: coordinator -> exec-a, processed => 已送达
    expect(rows[0]).toHaveTextContent('主控规划者');
    expect(rows[0]).toHaveTextContent('分析实例 A');
    expect(rows[0]).toHaveTextContent('派发任务');
    expect(rows[0]).toHaveTextContent('已送达');

    // Row 1: exec-b -> coord-1, queued => 排队中
    expect(rows[1]).toHaveTextContent('检索实例 B');
    expect(rows[1]).toHaveTextContent('提问');
    expect(rows[1]).toHaveTextContent('排队中');

    // Row 2: long submission defaults clamped and toggles open cleanly
    const preview = rows[2].querySelector('.comms-audit-preview');
    expect(preview).toHaveClass('is-clamped');
    const toggleBtn = within(rows[2]).getByRole('button', { name: '展开全文' });
    expect(toggleBtn).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggleBtn);
    expect(preview).toHaveClass('is-expanded');
    expect(within(rows[2]).getByRole('button', { name: '收起正文' })).toHaveAttribute('aria-expanded', 'true');

    // Row 3: Lab -> coord-1 failed status
    expect(rows[3]).toHaveTextContent('Lab · 检索实例 B');
    expect(rows[3]).toHaveTextContent('失败');

    // Task link click opens exact task + run
    fireEvent.click(within(rows[0]).getByRole('button', { name: '查看任务：验证消融曲线' }));
    expect(onOpenTask).toHaveBeenCalledWith('task-1', 'run-1');

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('supports filtering by member pills, kind pills, and search query with reset fallback', () => {
    render(
      <CommsAuditFeed
        messages={messages}
        instances={instances}
        coordinatorId="coord-1"
        taskTitles={{ 'task-1': '验证消融曲线', 'task-2': '对照组样本排查' }}
      />,
    );

    const memberGroup = screen.getByRole('group', { name: '按成员筛选' });
    fireEvent.click(within(memberGroup).getByRole('button', { name: '检索实例 B' }));
    expect(within(screen.getByRole('list', { name: '通讯审计列表' })).getAllByRole('listitem')).toHaveLength(2);

    fireEvent.click(within(memberGroup).getByRole('button', { name: 'Lab' }));
    const labRows = within(screen.getByRole('list', { name: '通讯审计列表' })).getAllByRole('listitem');
    expect(labRows).toHaveLength(1);
    expect(labRows[0]).toHaveTextContent('主控回复写入执行者通道失败');

    fireEvent.click(within(memberGroup).getByRole('button', { name: '全部成员' }));

    const kindGroup = screen.getByRole('group', { name: '按消息类型筛选' });
    fireEvent.click(within(kindGroup).getByRole('button', { name: '提问与答复' }));
    const questionRows = within(screen.getByRole('list', { name: '通讯审计列表' })).getAllByRole('listitem');
    expect(questionRows).toHaveLength(1);
    expect(questionRows[0]).toHaveTextContent('是否保留对照组 3 的异常样本');

    // Combine with non-matching search -> filtered empty state -> reset
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索通讯记录' }), {
      target: { value: '不存在关键词' },
    });
    expect(screen.getByRole('heading', { name: '没有匹配的通讯记录' })).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '重置筛选' }));
    expect(within(screen.getByRole('list', { name: '通讯审计列表' })).getAllByRole('listitem')).toHaveLength(4);
  });

  it('renders calm empty state when there are no messages', () => {
    render(<CommsAuditFeed messages={[]} instances={instances} />);
    expect(screen.getByRole('heading', { name: '暂无跨 Agent 通讯记录' })).toBeVisible();
  });
});
