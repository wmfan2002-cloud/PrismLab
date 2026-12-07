import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { activity, feedInstances, readProjects, readStore, searchTick } from '../../test/feedFixtures';
import type { ActivitySummary, TurnState } from '../feed/types';
import ActivityGroup, { groupStatus, groupTitle } from './ActivityGroup';
import { TranscriptProvider } from './context';

const reads = [readProjects, readStore, searchTick];
function view(activities: ActivitySummary[] = reads, turnState: TurnState | null = 'completed') {
  return render(<TranscriptProvider instances={feedInstances}><ActivityGroup groupKey="group:a" activities={activities} turnState={turnState}/></TranscriptProvider>);
}

describe('read/search group', () => {
  it('summarises adjacent reads and searches in one collapsed row that expands to each record', async () => {
    const user = userEvent.setup(); const { container } = view();
    const toggle = screen.getByRole('button', { name: /已读取 2 个文件，搜索 1 次\s*已完成/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false'); expect(container.querySelector('.activity-group-items')).not.toBeVisible();
    await user.tab(); await user.keyboard('{Enter}'); expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const items = document.getElementById(toggle.getAttribute('aria-controls')!)!;
    expect(within(items).getAllByRole('button')).toHaveLength(3); expect(within(items).getByText('fn tick')).toBeVisible();
    fireEvent.click(within(items).getByRole('button', { name: /搜索\s*fn tick/ })); expect(within(items).getByLabelText('工具输出')).toHaveTextContent('fn tick(&mut self)');
  });
  it('keeps an inspected singleton mounted as more reads arrive and respects a later manual collapse', () => {
    const first = { ...readProjects, output_preview: { text: 'Opened file contents', truncated: false, total_bytes: 20 } };
    const renderGroup = (items: ActivitySummary[]) => <TranscriptProvider instances={feedInstances}><ActivityGroup groupKey={`group:${readProjects.id}`} activities={items} turnState="running"/></TranscriptProvider>;
    const { rerender } = render(renderGroup([first]));
    const row = screen.getByRole('button', { name: /读取.*projects/ }); row.focus(); fireEvent.click(row);
    const output = screen.getByLabelText('工具输出');
    rerender(renderGroup([first, readStore]));
    expect(screen.getByLabelText('工具输出')).toBe(output); expect(row).toHaveFocus();
    const group = screen.getByRole('button', { name: /已读取 2 个文件/ }); expect(group).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(group); rerender(renderGroup([first, readStore, searchTick]));
    expect(group).toHaveAttribute('aria-expanded', 'false'); expect(output).not.toBeVisible();
    fireEvent.click(group); expect(output).toBeVisible(); expect(row).toHaveAttribute('aria-expanded', 'true');
  });
  it('titles a running group by its current item, only while the turn runs', () => {
    const current = { ...readStore, status: 'started' };
    expect(groupTitle([readProjects, current], 'running')).toBe('读取 crates/prismlab-collaboration/src/store.rs');
    expect(groupStatus([readProjects, current], 'running')).toEqual({ label: '运行中 · 共 2 项', tone: 'running' });
    expect(groupTitle([readProjects, current], 'accepted')).toBe('读取 2 个文件');
    expect(groupStatus([readProjects, current], 'accepted')).toEqual({ label: '1 项等待结果', tone: 'pending' });
  });
  it('counts pending rows as waiting, never as running or already read', () => {
    const waiting = [{ ...readProjects, status: 'pending' }, { ...readStore, status: 'pending' }];
    expect(groupStatus(waiting, 'running')).toEqual({ label: '2 项等待结果', tone: 'pending' });
    expect(groupTitle(waiting, 'running')).toBe('读取 2 个文件');
    const { container } = view(waiting, 'running');
    expect(container.querySelector('.activity-group')).toHaveClass('tone-pending');
    expect(container.querySelector('.activity-group')).not.toHaveClass('tone-running');
    expect(screen.queryByText(/运行中|已读取/)).not.toBeInTheDocument();
  });
  it('only calls a group already read when every Read has completed', () => {
    for (const status of ['pending', 'declined', 'failed', 'unresolved', 'output_only']) {
      expect(groupTitle([readProjects, { ...readStore, status }], null)).toBe('读取 2 个文件');
    }
    expect(groupTitle([readProjects, readStore], null)).toBe('已读取 2 个文件');
    const denied = [{ ...readProjects, status: 'declined' }, { ...readStore, status: 'declined' }];
    view(denied);
    expect(screen.getByRole('button', { name: /读取 2 个文件\s*2 项已拒绝/ })).toBeVisible();
    expect(screen.queryByText(/已读取|已批准/)).not.toBeInTheDocument();
  });
  it('names each non-success outcome instead of averaging them away', () => {
    const mixed = [activity({ id: 'a', status: 'failed' }), activity({ id: 'b', kind: 'search', status: 'unresolved' }), activity({ id: 'c', status: 'declined' }), activity({ id: 'd', status: 'mystery' }), activity({ id: 'e', status: 'output_only' })];
    expect(groupStatus(mixed, 'completed')).toEqual({ label: '1 项失败 · 1 项等待结果 · 1 项未收到结果 · 1 项已拒绝 · 1 项状态未知', tone: 'failed' });
    expect(groupStatus([activity({ status: 'unresolved' })], 'completed')).toEqual({ label: '1 项未收到结果', tone: 'muted' });
    expect(groupTitle([searchTick, { ...searchTick, id: 's2' }], null)).toBe('搜索 2 次');
    view(mixed); expect(screen.getByText(/1 项失败/).closest('.activity-group')).toHaveClass('tone-failed');
  });
  it('keeps failures visible while another grouped call is still running', () => {
    const mixed = [{ ...readProjects, status: 'failed' }, { ...readStore, status: 'started' }, { ...searchTick, status: 'declined' }];
    expect(groupStatus(mixed, 'running')).toEqual({ label: '1 项失败 · 运行中 · 共 3 项 · 1 项已拒绝', tone: 'failed' });
    view(mixed, 'running');
    expect(screen.getByRole('button', { name: /1 项失败.*运行中.*1 项已拒绝/ })).toHaveAttribute('aria-expanded', 'false');
  });
});
