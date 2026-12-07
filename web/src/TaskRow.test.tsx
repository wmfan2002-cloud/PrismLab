import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import TaskRow from './TaskRow';
import { task } from './test/fixtures';
import { instances, worker } from './test/chatFixtures';

describe('compact task rows', () => {
  it('shows the exact current executor, open question and saved submission without treating them as completion', () => {
    const current = task({ id: worker.task_id, status: 'running', version: '6', run_count: 1, submission_count: 1 }); const select = vi.fn();
    render(<TaskRow task={current} instances={instances} selected={false} onSelect={select} worker={{ ...worker, task_version: '6', instance_id: instances[1].instance_id, pending_question: '是否补充一组基线？', summary: '已完成第一轮核对' }}/>);
    expect(screen.getByText(`执行者 · ${instances[1].label}`)).toBeVisible(); expect(screen.getByText('待答 · 是否补充一组基线？')).toBeVisible(); expect(screen.getByText('提交 · 已完成第一轮核对')).toBeVisible();
    const row = screen.getByRole('button'); expect(row).toHaveTextContent('执行中'); expect(row).not.toHaveTextContent('已完成 ·'); fireEvent.click(row); expect(select).toHaveBeenCalledOnce();
  });
  it('does not borrow a previous revision or another task’s executor, question, or summary', () => {
    const current = task({ id: worker.task_id, version: '8', status: 'pending_execution', coordinator_id: instances[0].instance_id });
    const old = { ...worker, task_version: '7', instance_id: instances[1].instance_id, pending_question: '旧问题', summary: '旧结果' };
    const view = render(<TaskRow task={current} instances={instances} selected onSelect={vi.fn()} worker={old}/>);
    expect(screen.getByText(`主控 · ${instances[0].label}`)).toBeVisible(); expect(screen.getByText('下一步 · 派发任务')).toBeVisible();
    expect(screen.queryByText(/旧问题|旧结果/)).not.toBeInTheDocument(); expect(screen.queryByText(`执行者 · ${instances[1].label}`)).not.toBeInTheDocument();
    view.rerender(<TaskRow task={current} instances={instances} selected onSelect={vi.fn()} worker={{ ...old, task_id: 'another', task_version: '8' }}/>);
    expect(screen.queryByText(/旧问题|旧结果/)).not.toBeInTheDocument(); expect(screen.getByRole('button')).toHaveAttribute('aria-controls', 'task-detail');
  });
  it('distinguishes the task state from a stopped native turn and uses truthful missing-owner labels', () => {
    const current = task({ id: worker.task_id, version: worker.task_version, status: 'running', run_count: 1 });
    const view = render(<TaskRow task={current} instances={instances} selected={false} onSelect={vi.fn()} worker={{ ...worker, control: 'active', status: 'running', submitted: false, turn_state: 'interrupted', pending_question: null }}/>);
    expect(screen.getByText('最近运行 · 已中断')).toBeVisible(); expect(screen.getByText('执行中')).toBeVisible();
    view.rerender(<TaskRow task={current} instances={instances} selected={false} onSelect={vi.fn()}/>); expect(screen.getByText('执行者信息未载入')).toBeVisible();
    view.rerender(<TaskRow task={task()} instances={instances} selected={false} onSelect={vi.fn()}/>); expect(screen.getByText('尚未派发')).toBeVisible();
  });
});
