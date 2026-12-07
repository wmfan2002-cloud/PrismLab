import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { activity, feedInstances } from '../../test/feedFixtures';
import ActivityRow from './ActivityRow';
import ApprovalBadge from './ApprovalBadge';
import { TranscriptProvider } from './context';

describe('approval badge', () => {
  it('only invokes the open-dialog callback and has no allow or deny control', () => {
    const open = vi.fn(); render(<ApprovalBadge approvalId="approval-1" onOpenApproval={open}/>);
    expect(screen.getByText('等待你批准')).toBeVisible();
    expect(screen.getAllByRole('button')).toHaveLength(1);
    expect(screen.queryByRole('button', { name: /允许|批准|拒绝|放行/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看并决定' })); expect(open).toHaveBeenCalledWith('approval-1'); expect(open).toHaveBeenCalledTimes(1);
  });
  it('points to the sidebar list when there is no linked approval or no handler', () => {
    const { rerender } = render(<ApprovalBadge approvalId={null} onOpenApproval={vi.fn()}/>);
    expect(screen.queryByRole('button')).not.toBeInTheDocument(); expect(screen.getByText('请在右栏的待批准事项中查看')).toBeVisible();
    rerender(<ApprovalBadge approvalId="approval-1" showLabel={false}/>);
    expect(screen.queryByRole('button')).not.toBeInTheDocument(); expect(screen.queryByText('等待你批准')).not.toBeInTheDocument();
  });
  it('appears on a tool row only while the approval is undecided', () => {
    const open = vi.fn();
    const row = (status: string) => <TranscriptProvider instances={feedInstances} onOpenApproval={open}><ActivityRow activity={activity({ status, approval_id: 'approval-1' })} turnState="running"/></TranscriptProvider>;
    const { rerender } = render(row('awaiting_approval')); expect(screen.getByRole('button', { name: '查看并决定' })).toBeVisible();
    for (const status of ['declined', 'completed', 'failed']) { rerender(row(status)); expect(screen.queryByRole('button', { name: '查看并决定' })).not.toBeInTheDocument(); }
    rerender(<TranscriptProvider instances={feedInstances}><ActivityRow activity={activity({ status: 'awaiting_approval', approval_id: null })} turnState="running"/></TranscriptProvider>);
    expect(screen.getByText('请在右栏的待批准事项中查看')).toBeVisible(); expect(open).not.toHaveBeenCalled();
  });
});
