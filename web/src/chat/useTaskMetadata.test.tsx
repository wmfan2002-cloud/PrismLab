import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import { task } from '../test/fixtures';
import { useTaskMetadata } from './useTaskMetadata';
function setup() { const api = new ApiClient('test'); const read = vi.fn<() => Promise<TaskDetail>>(); vi.spyOn(api, 'forProject').mockReturnValue({ task: read } as unknown as ApiClient); return { api, read }; }
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
describe('bounded task name metadata', () => {
  it('does not reuse a task name from another team with the same Project and task ID', async () => {
    const a = new ApiClient('test').forConversation('research', 'a'); const b = new ApiClient('test').forConversation('research', 'b');
    vi.spyOn(a, 'task').mockResolvedValue(task({ current_revision: { number: 1, reason: null, requirements: { ...task().current_revision.requirements, goal: 'A 的任务' } } }));
    const firstRead = vi.fn(async () => task({ current_revision: { number: 1, reason: null, requirements: { ...task().current_revision.requirements, goal: 'A 的任务' } } }));
    const pending = deferred<TaskDetail>();
    vi.spyOn(a, 'forProject').mockReturnValue({ task: firstRead } as unknown as ApiClient);
    vi.spyOn(b, 'forProject').mockReturnValue({ task: () => pending.promise } as unknown as ApiClient);
    const hook = renderHook(({ api }) => useTaskMetadata(api, 'research', 'task-one', true), { initialProps: { api: a } });
    await waitFor(() => expect(hook.result.current.task?.current_revision.requirements.goal).toBe('A 的任务'));
    hook.rerender({ api: b }); expect(hook.result.current.task).toBeUndefined();
    await act(async () => pending.resolve(task()));
    expect(hook.result.current.task?.current_revision.requirements.goal).not.toBe('A 的任务');
  });
  it('reuses supplied task facts without fetching or adding a requirement for disconnected callers', () => {
    const b = setup(); const value = task(); const view = renderHook(() => useTaskMetadata(b.api, 'research', value.id, false, value));
    expect(view.result.current.task).toBe(value); expect(b.read).not.toHaveBeenCalled();
  });
  it('does not fetch before an exact task is selected or while disconnected', () => {
    const b = setup(); renderHook(() => useTaskMetadata(b.api, 'research', undefined, true)); renderHook(() => useTaskMetadata(b.api, 'research', 'task-one', false)); expect(b.read).not.toHaveBeenCalled();
  });
  it('loads exact IDs, ignores late results for another task, and never substitutes similarly named tasks', async () => {
    const b = setup(); const first = deferred<TaskDetail>(); const second = deferred<TaskDetail>(); b.read.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const view = renderHook(({ id }) => useTaskMetadata(b.api, 'research', id, true), { initialProps: { id: 'first' } });
    view.rerender({ id: 'second' }); await act(async () => second.resolve(task({ id: 'second' }))); await act(async () => first.resolve(task({ id: 'first' })));
    expect(view.result.current.task?.id).toBe('second'); expect(b.read).toHaveBeenNthCalledWith(1, 'first'); expect(b.read).toHaveBeenNthCalledWith(2, 'second');
  });
  it('reports a lookup error and retries only when requested', async () => {
    const b = setup(); b.read.mockRejectedValueOnce(new ApiError('missing', '名称暂不可用')).mockResolvedValueOnce(task());
    const view = renderHook(() => useTaskMetadata(b.api, 'research', 'task-one', true)); await waitFor(() => expect(view.result.current.error).toBe('名称暂不可用'));
    expect(view.result.current.task).toBeUndefined(); act(() => view.result.current.retry()); await waitFor(() => expect(view.result.current.task?.id).toBe('task-one')); expect(view.result.current.error).toBeNull(); expect(b.read).toHaveBeenCalledTimes(2);
  });
  it.each([{ id: 'wrong' }, { project_id: 'another-project' }])('rejects mismatched response ownership %j', async overrides => {
    const b = setup(); b.read.mockResolvedValue(task(overrides)); const view = renderHook(() => useTaskMetadata(b.api, 'research', 'task-one', true));
    await waitFor(() => expect(view.result.current.error).toBe('返回的任务名称不属于所选任务。')); expect(view.result.current.task).toBeUndefined();
  });
  it('compares version strings beyond safe integer precision and does not reuse stale supplied metadata', async () => {
    const b = setup(); const old = task({ version: '9007199254740992' }); const next = task({ version: '9007199254740993' }); b.read.mockResolvedValue(next);
    const view = renderHook(() => useTaskMetadata(b.api, 'research', old.id, true, old, next.version)); await waitFor(() => expect(view.result.current.task).toBe(next)); expect(b.read).toHaveBeenCalledTimes(1);
  });
  it('keeps a stale lookup retryable rather than displaying the wrong revision', async () => {
    const b = setup(); b.read.mockResolvedValue(task({ version: '9007199254740992' })); const view = renderHook(() => useTaskMetadata(b.api, 'research', 'task-one', true, undefined, '9007199254740993'));
    await waitFor(() => expect(view.result.current.error).toBe('任务名称记录尚未更新，请重试。')); expect(view.result.current.task).toBeUndefined();
  });
});
