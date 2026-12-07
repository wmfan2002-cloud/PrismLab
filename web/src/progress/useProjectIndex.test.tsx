import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { task } from '../test/fixtures';
import { material } from '../test/materialFixtures';
import { plan } from '../test/customizationFixtures';
import { useProjectIndex } from './useProjectIndex';

afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });
function source() {
  const api = new ApiClient('test');
  const tasks = vi.fn().mockResolvedValue({ items: [], next_after: null });
  vi.spyOn(api, 'forProject').mockReturnValue({ tasks } as unknown as ApiClient);
  const materials = vi.spyOn(api, 'materials').mockResolvedValue({ items: [], total: 0, next_after: null });
  const plans = vi.spyOn(api, 'plans').mockResolvedValue({ items: [] });
  return { api, tasks, materials, plans };
}
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { resolve, promise }; }

describe('complete project indices', () => {
  it('reads recorded plans independently of material records and preserves them through failure or an older reply', async () => {
    const { api, plans } = source(); const failure = vi.fn();
    plans.mockResolvedValue({ items: [plan({ version: '90071992547409931' })] });
    const { result, rerender } = renderHook(({ enabled }) => useProjectIndex(api, 'research', enabled, failure), { initialProps: { enabled: true } });
    await waitFor(() => expect(result.current.plans.complete).toBe(true));
    expect(result.current.materials.items).toHaveLength(0); expect(result.current.plans.items).toHaveLength(1);
    plans.mockRejectedValueOnce(new ApiError('network_error', '计划读取中断'));
    await act(async () => result.current.refresh());
    expect(result.current.plans.error).toBe('计划读取中断'); expect(result.current.plans.items[0].version).toBe('90071992547409931');
    plans.mockResolvedValue({ items: [plan({ version: '2' })] }); await act(async () => result.current.refresh());
    expect(result.current.plans.error).toBe(''); expect(result.current.plans.items[0].version).toBe('90071992547409931');
    rerender({ enabled: false }); const count = plans.mock.calls.length;
    await act(async () => window.dispatchEvent(new Event('focus'))); expect(plans).toHaveBeenCalledTimes(count);
  });
  it('follows opaque cursors across 51 tasks and 201 materials, then refreshes from the first cursor', async () => {
    const { api, tasks, materials } = source(); const failure = vi.fn();
    tasks.mockImplementation(async (after?: string) => ({ items: after ? [task({ id: 'task-last', status: 'awaiting_review' })] : Array.from({ length: 50 }, (_, i) => task({ id: `task-${i}` })), next_after: after ? null : 'opaque tasks / +' }));
    materials.mockImplementation(async (_project: string, after?: string) => ({ items: after ? [material({ material_id: 'last', category: '目标' })] : Array.from({ length: 200 }, (_, i) => material({ material_id: `material-${i}` })), total: 201, next_after: after ? null : 'opaque materials / +' }));
    const { result } = renderHook(() => useProjectIndex(api, 'research', true, failure));
    await waitFor(() => expect(result.current.materials.complete).toBe(true));
    expect(result.current.tasks.items).toHaveLength(51); expect(result.current.materials.items).toHaveLength(201);
    expect(tasks).toHaveBeenNthCalledWith(2, 'opaque tasks / +'); expect(materials).toHaveBeenNthCalledWith(2, 'research', 'opaque materials / +');
    tasks.mockResolvedValue({ items: [task({ id: 'new-first' })], next_after: null });
    await act(async () => { await result.current.refresh(); });
    expect(tasks).toHaveBeenNthCalledWith(3, undefined); expect(result.current.tasks.items.map(item => item.id)).toEqual(['new-first']);
  });
  it('retains the complete last success when a later page fails and never downgrades large versions', async () => {
    const { api, tasks, materials } = source(); const failure = vi.fn();
    const high = '90071992547409931';
    tasks.mockResolvedValue({ items: [task({ version: high })], next_after: null });
    materials.mockResolvedValue({ items: [material({ version: high })], total: 1, next_after: null });
    const { result } = renderHook(() => useProjectIndex(api, 'research', true, failure));
    await waitFor(() => expect(result.current.tasks.complete).toBe(true));
    tasks.mockResolvedValueOnce({ items: [task({ id: 'partial' })], next_after: 'next' }).mockRejectedValueOnce(new ApiError('offline', '第二页失败'));
    materials.mockResolvedValue({ items: [material({ version: '2' })], total: 1, next_after: null });
    await act(async () => { await result.current.refresh(); });
    expect(result.current.tasks.items[0].version).toBe(high); expect(result.current.tasks.error).toBe('第二页失败'); expect(result.current.tasks.complete).toBe(true);
    expect(result.current.materials.items[0].version).toBe(high); expect(failure).toHaveBeenCalledOnce();
    tasks.mockResolvedValue({ items: [task({ version: '2' })], next_after: null });
    await act(async () => { await result.current.refresh(); });
    expect(result.current.tasks.items).toHaveLength(1); expect(result.current.tasks.error).toBe(''); expect(result.current.tasks.items[0].version).toBe(high);
  });
  it('marks a first partial traversal incomplete and detects a nonadvancing cursor', async () => {
    const { api, tasks } = source(); const failure = vi.fn();
    tasks.mockResolvedValue({ items: [task()], next_after: 'same' });
    const { result } = renderHook(() => useProjectIndex(api, 'research', true, failure));
    await waitFor(() => expect(result.current.tasks.error).toContain('分页游标未推进'));
    expect(result.current.tasks.complete).toBe(false); expect(result.current.tasks.items).toHaveLength(1); expect(tasks).toHaveBeenCalledTimes(2);
  });
  it('discards old client/project replies and does not load while closed', async () => {
    const first = source(); const next = source(); const pending = deferred<{ items: ReturnType<typeof task>[]; next_after: null }>();
    first.tasks.mockReturnValue(pending.promise);
    next.tasks.mockResolvedValue({ items: [task({ id: 'new-project' })], next_after: null });
    const failure = vi.fn();
    const { result, rerender } = renderHook(({ api, id, enabled }) => useProjectIndex(api, id, enabled, failure), { initialProps: { api: first.api, id: 'old', enabled: false } });
    expect(first.tasks).not.toHaveBeenCalled();
    rerender({ api: first.api, id: 'old', enabled: true });
    rerender({ api: next.api, id: 'new', enabled: true });
    await waitFor(() => expect(result.current.tasks.complete).toBe(true));
    await act(async () => pending.resolve({ items: [task({ id: 'stale' })], next_after: null }));
    expect(result.current.tasks.items.map(item => item.id)).toEqual(['new-project']);
    rerender({ api: next.api, id: 'new', enabled: false });
    const count = next.tasks.mock.calls.length; await act(async () => { window.dispatchEvent(new Event('focus')); await result.current.refresh(); });
    expect(next.tasks).toHaveBeenCalledTimes(count);
  });
  it('refreshes on visible focus, prevents overlap, and reports authentication errors', async () => {
    const { api, tasks } = source(); const failure = vi.fn(); const pending = deferred<{ items: ReturnType<typeof task>[]; next_after: null }>();
    tasks.mockReturnValueOnce(pending.promise);
    const { result } = renderHook(() => useProjectIndex(api, 'research', true, failure));
    await act(async () => { await result.current.refresh(); window.dispatchEvent(new Event('focus')); });
    expect(tasks).toHaveBeenCalledOnce();
    await act(async () => pending.resolve({ items: [], next_after: null }));
    tasks.mockRejectedValueOnce(new ApiError('unauthorized', '请重新连接', 401));
    await act(async () => window.dispatchEvent(new Event('focus')));
    expect(result.current.tasks.error).toBe('请重新连接'); expect(failure).toHaveBeenCalledOnce();
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    await act(async () => { window.dispatchEvent(new Event('focus')); await result.current.refresh(); });
    expect(tasks).toHaveBeenCalledTimes(2);
  });
});
