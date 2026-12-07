import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { task } from '../test/fixtures';
import TaskIdentity from './TaskIdentity';
import TechnicalDetails from './TechnicalDetails';
describe('task reference presentation', () => {
  it('puts full identifiers only in deliberately expanded technical details', () => {
    const value = task({ id: 'task-opaque' }); render(<TaskIdentity api={new ApiClient('test')} projectId="research" taskId={value.id} runId="run-opaque" task={value} connected={false}/>);
    expect(screen.getByText(value.current_revision.requirements.goal)).toBeVisible(); expect(screen.getByText('task-opaque')).not.toBeVisible(); expect(screen.getByText('run-opaque')).not.toBeVisible();
    fireEvent.click(screen.getByText('技术详情')); expect(screen.getByText('task-opaque')).toBeVisible(); expect(screen.getByText('run-opaque')).toBeVisible();
  });
  it('does not display the other task passed by a stale caller', () => {
    render(<TaskIdentity api={new ApiClient('test')} projectId="research" taskId="requested" task={task({ id: 'other' })} connected={false}/>);
    expect(screen.getByText('任务名称未记录')).toBeVisible(); expect(screen.queryByText(task().current_revision.requirements.goal)).not.toBeInTheDocument();
  });
  it('combines source identifiers with task identifiers in one disclosure without replacing task identity', () => {
    render(<TaskIdentity api={new ApiClient('test')} projectId="research" taskId="task-one" task={task()} connected={false} additionalDetails={{ '问题 ID': 'question-one', '任务 ID': 'not-the-task' }}/>);
    expect(screen.getAllByText('技术详情')).toHaveLength(1); fireEvent.click(screen.getByText('技术详情'));
    expect(screen.getByText('question-one')).toBeVisible(); expect(screen.getByText('task-one')).toBeVisible(); expect(screen.queryByText('not-the-task')).not.toBeInTheDocument();
  });
  it('offers a retry for missing names without removing the exact original reference', async () => {
    const api = new ApiClient('test'); const read = vi.fn().mockRejectedValueOnce(new ApiError('missing', 'missing')).mockResolvedValueOnce(task()); vi.spyOn(api, 'forProject').mockReturnValue({ task: read } as unknown as ApiClient);
    render(<TaskIdentity api={api} projectId="research" taskId="task-one" connected/>); fireEvent.click(await screen.findByRole('button', { name: '重试读取名称' }));
    expect(await screen.findByText(task().current_revision.requirements.goal)).toBeVisible(); expect(read).toHaveBeenLastCalledWith('task-one');
  });
  it('omits empty technical values', () => { const view = render(<TechnicalDetails values={{ task: null, run: undefined, session: '' }}/>); expect(view.container).toBeEmptyDOMElement(); });
});
