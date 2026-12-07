import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { Run } from './api';
import RunRevisionFacts from './RunRevisionFacts';

const run: Run = { id: 'run-one', instance_id: 'worker', dispatched_revision: 1, authorized_revisions: [1, 2, 3], delivered_revisions: [1, 2], adopted_revisions: [1], delivered: true, started: true, exit: null, review_closed: false };

describe('independent Run revision facts', () => {
  it('keeps withdrawal visible while disclosing the exact run and independent revision receipts on demand', () => {
    render(<RunRevisionFacts run={{ ...run, withdrawal: { command_id: 'withdraw-before-start', reason: '启动前撤回。' } }} collapsed/>);
    expect(screen.getByText(/派发已撤回（未开工）/)).toBeVisible();
    expect(screen.getByText('run-one')).not.toBeVisible();
    fireEvent.click(screen.getByText('修订与运行标识'));
    expect(screen.getByText('run-one')).toBeVisible();
    expect(screen.getByText('已授权修订').nextElementSibling).toHaveTextContent('r1、r2、r3');
    expect(screen.getByText('原生输入确认').nextElementSibling).toHaveTextContent('r1、r2');
    expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent(/^r1$/);
  });
  it('keeps identifiers by default and lets a containing view consolidate them without losing revision facts', () => {
    const identified = { ...run, coordinator_id: 'original-coordinator' };
    const { rerender } = render(<RunRevisionFacts run={identified}/>); expect(screen.getByText('original-coordinator')).not.toBeVisible(); expect(screen.getByText('技术详情')).toBeVisible();
    rerender(<RunRevisionFacts run={identified} showIdentifiers={false}/>); expect(screen.queryByText('技术详情')).not.toBeInTheDocument(); expect(screen.queryByText('original-coordinator')).not.toBeInTheDocument();
    expect(screen.getByText('派发时项目助手').nextElementSibling).toHaveTextContent('助手名称未记录'); expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent(/^r1$/);
  });
  it('does not turn authorization or native input confirmation into actual adoption', () => {
    render(<RunRevisionFacts run={run}/>);
    expect(screen.getByText('已授权修订').nextElementSibling).toHaveTextContent('r1、r2、r3');
    expect(screen.getByText('原生输入确认').nextElementSibling).toHaveTextContent('r1、r2');
    expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent(/^r1$/);
  });
  it('distinguishes an empty receipt list from fields absent in the legacy API', () => {
    render(<RunRevisionFacts run={{ ...run, authorized_revisions: undefined, delivered_revisions: undefined, adopted_revisions: [] }}/>);
    expect(screen.getAllByText('未提供记录')).toHaveLength(2); expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent('尚未登记');
  });
});
