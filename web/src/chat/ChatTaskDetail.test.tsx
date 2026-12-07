import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances } from '../test/chatFixtures';
import { task } from '../test/fixtures';
import ChatTaskDetail from './ChatTaskDetail';

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

describe('ChatTaskDetail polling resilience', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible');
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it('pauses polling while disconnected, uses 3s while active, and relaxes to 10s for settled tasks', async () => {
    const api = new ApiClient('key');
    const child = new ApiClient('key');
    vi.spyOn(api, 'forProject').mockReturnValue(child);
    vi.spyOn(child, 'audit').mockResolvedValue({ items: [], next_after: null });
    const taskSpy = vi.spyOn(child, 'task')
      .mockResolvedValueOnce(task({ status: 'running', version: '1' }))
      .mockResolvedValueOnce(task({ status: 'completed', version: '2' }))
      .mockResolvedValue(task({ status: 'completed', version: '2' }));

    const baseProps = {
      api,
      projectId: 'p',
      target: { taskId: 'task-one' },
      instances,
      onClose: vi.fn(),
      onTask: vi.fn(),
      onRun: vi.fn(),
      onFailure: vi.fn(),
      onRefresh: vi.fn(async () => undefined),
    };

    const view = render(<ChatTaskDetail {...baseProps} connected={false} />);
    await advance(10_000);
    expect(taskSpy).not.toHaveBeenCalled();

    // Connected + active (`running`): fetches immediately, then polls at 3s.
    view.rerender(<ChatTaskDetail {...baseProps} connected />);
    await advance(0);
    expect(taskSpy).toHaveBeenCalledTimes(1);

    await advance(2_999);
    expect(taskSpy).toHaveBeenCalledTimes(1);
    await advance(1);
    expect(taskSpy).toHaveBeenCalledTimes(2);

    // 2nd response returned `completed` => next poll relaxes to 10s.
    await advance(9_999);
    expect(taskSpy).toHaveBeenCalledTimes(2);
    await advance(1);
    expect(taskSpy).toHaveBeenCalledTimes(3);
  });

  it('backs off exponentially on transient errors, stops polling on 401, and resumes on manual retry', async () => {
    const api = new ApiClient('key');
    const child = new ApiClient('key');
    vi.spyOn(api, 'forProject').mockReturnValue(child);
    vi.spyOn(child, 'audit').mockResolvedValue({ items: [], next_after: null });
    const onFailure = vi.fn();
    const taskSpy = vi.spyOn(child, 'task')
      .mockRejectedValueOnce(new ApiError('server_error', '服务忙', 503))
      .mockRejectedValueOnce(new ApiError('server_error', '服务忙', 503))
      .mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401))
      .mockResolvedValue(task({ status: 'running', version: '2' }));

    render(
      <ChatTaskDetail
        api={api}
        projectId="p"
        target={{ taskId: 'task-one' }}
        instances={instances}
        connected
        onClose={vi.fn()}
        onTask={vi.fn()}
        onRun={vi.fn()}
        onFailure={onFailure}
        onRefresh={vi.fn(async () => undefined)}
      />,
    );

    // Initial failure #1 -> 3s backoff.
    await advance(0);
    expect(taskSpy).toHaveBeenCalledTimes(1);
    await advance(2_999);
    expect(taskSpy).toHaveBeenCalledTimes(1);

    // Failure #2 -> 6s backoff.
    await advance(1);
    expect(taskSpy).toHaveBeenCalledTimes(2);
    await advance(5_999);
    expect(taskSpy).toHaveBeenCalledTimes(2);

    // Failure #3 -> 401 -> stops automatic background polling and ignores window focus.
    await advance(1);
    expect(taskSpy).toHaveBeenCalledTimes(3);
    await advance(60_000);
    fireEvent(window, new Event('focus'));
    await advance(0);
    expect(taskSpy).toHaveBeenCalledTimes(3);

    // Manual retry clears 401 pause and recovers.
    fireEvent.click(screen.getByRole('button', { name: '重新读取任务' }));
    await advance(0);
    expect(taskSpy).toHaveBeenCalledTimes(4);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
});
