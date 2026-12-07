import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import TaskDetailPanel from '../TaskDetailPanel';
import { task } from '../test/fixtures';
import { configuredRun } from '../test/customizationFixtures';
import { instances, worker } from '../test/chatFixtures';
import { ProjectHandoffHistory } from './CoordinatorHistory';
import { workerState } from './ProjectChat';
import type { HandoffRecord } from './types';

describe('handoff provenance and withdrawn dispatch facts', () => {
  it('labels a pending handoff to direct user management without changing the stored delivery status', () => {
    const record: HandoffRecord = { command_id: 'remove-coordinator', from_instance_id: 'claude-one', to_instance_id: null, task_ids: ['waiting'], summary: '交由用户直接管理', note: '', status: 'pending', turn_id: null };
    const view = render(<ProjectHandoffHistory instances={instances} handoffs={[record]}/>); fireEvent.click(screen.getByText('主控交接记录 · 1')); expect(screen.getByText('已保存 · 用户直接管理 · 1 项任务')).toBeVisible(); expect(screen.queryByText(/等待下次获准输入/)).not.toBeInTheDocument(); expect(record.status).toBe('pending'); expect(record.turn_id).toBeNull();
    view.rerender(<ProjectHandoffHistory instances={instances} handoffs={[{ ...record, to_instance_id: 'codex-one' }]}/>); expect(screen.getByText(/已保存 · 等待下次获准输入/)).toBeVisible(); view.rerender(<ProjectHandoffHistory instances={instances} handoffs={[{ ...record, status: 'superseded' }]}/>); expect(screen.getByText(/已由后续交接承接/)).toBeVisible(); expect(screen.queryByText(/已保存 · 用户直接管理/)).not.toBeInTheDocument();
  });
  it('keeps Task ownership history distinct from the original Run coordinator and real native exit', () => {
    const run = configuredRun({ coordinator_id: 'old', started: false, delivered: false, withdrawal: { command_id: 'handoff', reason: '交接前撤回原派发。' } }); const current = task({ coordinator_id: 'next', runs: [run], coordinator_history: [{ command_id: 'handoff', from_instance_id: 'old', to_instance_id: 'next', reason: '用户确认主控交接' }] });
    render(<TaskDetailPanel api={new ApiClient('key')} task={current} connected onClose={vi.fn()} onAction={vi.fn()} onFailure={vi.fn()} onTaskSaved={vi.fn()}/>);
    fireEvent.click(screen.getByText('完整要求 · r1'));
    fireEvent.click(screen.getByText('主控归属记录'));
    expect(screen.getByText('助手名称未记录 → 助手名称未记录')).toBeVisible();
    expect(screen.getByText('用户确认主控交接')).toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '运行' }));
    expect(screen.getByText('派发时项目助手').nextElementSibling).toHaveTextContent('助手名称未记录');
    expect(screen.getByText('old')).not.toBeVisible();
    fireEvent.click(screen.getByText('修订与运行标识'));
    expect(screen.getByText('项目助手 ID').nextElementSibling).toHaveTextContent(/^old$/);
    expect(screen.getByText('old')).toBeVisible();
    expect(screen.queryByText('next')).not.toBeInTheDocument();
    expect(screen.getByText(/派发已撤回（未开工）/)).toBeVisible();
    expect(screen.getByText('原生退出').nextElementSibling).toHaveTextContent('未确认退出');
    expect(screen.queryByRole('button', { name: '追加本次运行轮次额度' })).not.toBeInTheDocument();
    expect(screen.queryByText(/新输入等待预算授权/)).not.toBeInTheDocument();
    expect(workerState({ ...worker, status: 'withdrawn', started: false, withdrawal: run.withdrawal }).label).toBe('派发已撤回 · 未开工');
  });
  it('shows saved delivery stages accurately and preserves superseded summaries and user notes', () => {
    render(<ProjectHandoffHistory instances={instances} handoffs={(['pending', 'delivered', 'processed', 'superseded'] as const).map((status, index) => ({ command_id: `change-${index}`, from_instance_id: index === 0 ? null : 'claude-one', to_instance_id: 'codex-one', task_ids: ['waiting'], summary: `系统摘要${index}`, note: `用户补充${index}`, status, turn_id: null }))}/>); fireEvent.click(screen.getByText('主控交接记录 · 4')); expect(screen.getByText(/已保存 · 等待下次获准输入/)).toBeVisible(); expect(screen.getByText(/摘要已送达/)).toBeVisible(); expect(screen.getByText(/摘要所在轮次已结束/)).toBeVisible(); expect(screen.getByText(/已由后续交接承接/)).toBeVisible(); fireEvent.click(screen.getAllByText('交接摘要与补充')[0]); expect(screen.getByText('系统摘要3')).toBeVisible(); expect(screen.getByText('用户补充：用户补充3')).toBeVisible();
  });
});
