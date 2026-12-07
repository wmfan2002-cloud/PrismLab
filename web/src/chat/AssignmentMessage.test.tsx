import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { structuredMessages } from '../test/structuredMessages';
import { instances } from '../test/chatFixtures';
import AssignmentMessage, { assignmentMessage } from './AssignmentMessage';
import MessageView from './MessageView';

const record = structuredMessages[0];
describe('task assignment message', () => {
  it('keeps the goal visible and reveals all original requirements and fine rules on demand', () => {
    const value = assignmentMessage(record)!;
    value.requirements.fine_rules = { mode: 'task_approved', edit_roots: ['src'], test_commands: [{ directory: '.', command: 'npm test' }] };
    render(<AssignmentMessage assignment={value}/>);
    const trigger = screen.getByRole('button', { name: `任务派发 · r1：派给 执行者，${value.requirements.goal}` });
    expect(trigger).toBeVisible();
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByText(value.requirements.goal)).toBeVisible();
    expect(screen.queryByText(value.requirements.work_scope)).not.toBeInTheDocument();
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText(value.requirements.work_scope)).toBeVisible(); expect(screen.getByText('npm test')).toBeVisible();
    expect(screen.getByText(value.requirements.acceptance_criteria[0])).toBeVisible();
    expect(screen.queryByText('执行中')).not.toBeInTheDocument();
  });
  it('keeps the original copy content and exact metadata task navigation without repeating the long goal in the link', () => {
    const open = vi.fn(); render(<MessageView message={record} instances={instances} taskLabel="旧任务标签" onOpenTask={open}/>);
    const line = screen.getByRole('article', { name: '任务派发 · r1：派给 审查实例，【合成 QA】核对任务提交与结果回流' });
    expect(within(line).getByText('审查实例')).toBeVisible();
    expect(within(line).getByText('【合成 QA】核对任务提交与结果回流')).toBeVisible();
    expect(screen.queryByText('旧任务标签')).not.toBeInTheDocument();
    fireEvent.click(within(line).getByRole('button', { name: '任务派发 · r1：派给 审查实例，【合成 QA】核对任务提交与结果回流' }));
    expect(open).toHaveBeenCalledOnce();
    const toggle = within(line).getByRole('button', { name: '任务要求' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle);
    expect(within(line).getByRole('button', { name: '收起要求' })).toHaveAttribute('aria-expanded', 'true');
    expect(within(line).getByText(JSON.parse(record.text).requirements.work_scope)).toBeVisible();
    expect(open).toHaveBeenCalledOnce();
    expect(record.display_text).toContain('验收：');
  });
  it.each([
    { author: 'user' as const }, { kind: 'tool' as const }, { display_text: null }, { task_id: 'another' }, { run_id: 'another' },
    { text: '{' }, { text: '[]' }, { text: 'null' },
    ...[{ revision: 0 }, { future: true }, { requirements: { goal: 'incomplete' } }].map(value => ({ text: JSON.stringify({ ...JSON.parse(record.text), ...value }) })),
    ...[{ mode: 'future' }, { mode: 'all_ask', future: true }, { mode: 'task_approved', edit_roots: [], test_commands: [1] }].map(fine_rules => ({ text: JSON.stringify({ ...JSON.parse(record.text), requirements: { ...JSON.parse(record.text).requirements, fine_rules } }) })),
  ])('does not reinterpret an unrecognized or mismatched assignment: %j', change => {
    expect(assignmentMessage({ ...record, ...change })).toBeNull();
  });
});
