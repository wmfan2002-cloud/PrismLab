import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import TaskExecution from '../TaskExecution';
import { project, instances } from '../test/chatFixtures';
import { selectAgent } from '../test/agentSelect';
import { governedTask, preview } from './testSupport';

describe('authorization access inside governed dispatch', () => {
  it.each(['paused_or_cancelled', 'authorization_required', 'budget_exhausted', 'reported_budget_exhausted', 'budget_usage_unknown'])('preserves dispatch input across %s review and requires a fresh preview', async code => {
    const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api); vi.spyOn(api, 'instances').mockResolvedValue({ items: instances });
    const read = vi.spyOn(api, 'dispatchRulePreview').mockResolvedValue(preview({ status: 'common_blocked', candidates: [], selection: null, blockers: [{ code, message: '当前派发条件尚未满足' }] }));
    vi.spyOn(api, 'project').mockResolvedValue(project({ project_id: 'p', conversation_id: 'team-one', status: 'paused', available_actions: ['authorize', 'resume'] })); vi.spyOn(api, 'task').mockResolvedValue(governedTask());
    const authorize = vi.spyOn(api, 'authorize'); const control = vi.spyOn(api, 'controlProject'); const dispatch = vi.spyOn(api, 'dispatchByRule');
    render(<TaskExecution api={api} projectId="p" task={governedTask()} connected onSaved={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: '派发当前修订' })); fireEvent.click(screen.getByLabelText('本次指定助手')); await waitFor(() => selectAgent('本次协作助手', 'codex-one'));
    fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '本次核对与分工说明' } }); await screen.findByRole('region', { name: '本次派发预览' });
    await waitFor(() => expect(read).toHaveBeenLastCalledWith('task-one', { revision: 1, instance_id: 'codex-one' }));
    const readsBeforeAccess = read.mock.calls.length;
    fireEvent.click(screen.getByRole('button', { name: '授权与推进状态' })); await waitFor(() => expect(screen.getByRole('button', { name: '调整授权与额度' })).toBeEnabled()); expect(screen.getAllByRole('dialog')).toHaveLength(1);
    let resolveFresh!: (value: ReturnType<typeof preview>) => void;
    read.mockImplementationOnce(() => new Promise(done => { resolveFresh = done; }));
    fireEvent.click(screen.getByRole('button', { name: '返回派发' })); expect(screen.getByLabelText('派发说明')).toHaveValue('本次核对与分工说明'); expect(screen.getByRole('combobox', { name: '本次协作助手' })).toHaveAttribute('data-value', 'codex-one');
    expect(screen.queryByRole('region', { name: '本次派发预览' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    expect(read).toHaveBeenCalledTimes(readsBeforeAccess + 1); expect(read).toHaveBeenLastCalledWith('task-one', { revision: 1, instance_id: 'codex-one' });
    await act(async () => resolveFresh(preview()));
    await screen.findByRole('region', { name: '本次派发预览' }); await waitFor(() => expect(screen.getByRole('button', { name: '重新核对' })).toHaveFocus());
    expect(within(screen.getByRole('dialog')).getByRole('button', { name: '批准本次选择并派发' })).toBeEnabled(); expect(dispatch).not.toHaveBeenCalled(); expect(authorize).not.toHaveBeenCalled(); expect(control).not.toHaveBeenCalled();
  });
});
