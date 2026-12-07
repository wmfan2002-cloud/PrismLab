import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import CoordinatorHandoffReview from './CoordinatorHandoffReview';

describe('coordinator handoff review presentation', () => {
  it('keeps system task facts read-only and separates optional user notes from the authoritative summary', () => {
    const change = vi.fn(); render(<CoordinatorHandoffReview previousCoordinator="原主控" nextCoordinator="新主控" tasks={[{ id: 'task-unstarted', title: '核查材料来源', revision: 3, statusLabel: '待执行' }]} blockers={[]} summary="待交接任务仍采用原要求与完成标准。" note="已有补充" onNoteChange={change}/>);
    expect(screen.getByText('原主控')).toBeVisible(); expect(screen.getByText('新主控')).toBeVisible(); expect(screen.getByText('核查材料来源')).toBeVisible(); expect(screen.getByText('当前要求 r3 · 待执行')).toBeVisible();
    const summary = screen.getByText('系统生成的完整交接记录').closest('details')!; expect(summary).not.toHaveAttribute('open'); fireEvent.click(within(summary).getByText('系统生成的完整交接记录')); expect(within(summary).getByText('待交接任务仍采用原要求与完成标准。')).toBeVisible(); expect(within(summary).queryByRole('textbox')).not.toBeInTheDocument(); expect(screen.getAllByRole('textbox')).toHaveLength(1);
    fireEvent.change(screen.getByRole('textbox', { name: /交接补充/ }), { target: { value: '优先核查第一份公开材料' } }); expect(change).toHaveBeenCalledWith('优先核查第一份公开材料'); expect(summary).toHaveTextContent('待交接任务仍采用原要求与完成标准。'); fireEvent.click(screen.getByText('任务标识')); expect(screen.getByText('task-unstarted')).toBeVisible();
  });
  it('shows every blocking condition and does not turn blocked work into a transfer candidate', () => {
    render(<CoordinatorHandoffReview previousCoordinator="原主控" nextCoordinator="不设主控" tasks={[]} blockers={[{ message: '执行者仍在运行', detail: '核查材料 · 运行 r1' }, { message: '报告尚待验收' }, { message: '仍有未回答的问题' }]} summary="先完成进行中的工作，再更换主控。" note="" onNoteChange={vi.fn()} disabled/>);
    const blockers = screen.getByRole('region', { name: '交接阻断事项' }); expect(within(blockers).getAllByRole('listitem')).toHaveLength(3); expect(screen.getByText('核查材料 · 运行 r1')).toBeVisible(); expect(screen.queryByText(/将交接的未开始任务/)).not.toBeInTheDocument(); expect(screen.getByRole('textbox', { name: /交接补充/ })).toBeDisabled(); expect(screen.getByText(/不会自动启动 Agent/)).toBeVisible();
  });
});
