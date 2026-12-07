import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useConfigurationReturn } from './useConfigurationReturn';

afterEach(() => vi.useRealTimers());
describe('configuration settings continuation', () => {
  it('preserves a workbench return when another form requests settings before it is finished', () => {
    vi.useFakeTimers(); const original = vi.fn(); const second = vi.fn(); const { result } = renderHook(() => useConfigurationReturn('one'));
    act(() => result.current.begin({ label: '派发助手', runtime: 'codex', surface: 'workbench', onReturn: original }));
    act(() => result.current.begin({ label: '另一个助手', runtime: 'claude', onReturn: second }));
    expect(second).toHaveBeenCalledWith(expect.stringContaining('已有的助手配置')); expect(result.current.continuation?.label).toBe('派发助手');
    expect(result.current.continuation?.surface).toBe('workbench'); act(() => result.current.resume()); expect(original).toHaveBeenCalledOnce();
  });
  it('returns once to the same form and cancels an outstanding navigation', () => {
    vi.useFakeTimers(); const onReturn = vi.fn(); const events: Event[] = [];
    const listener = (event: Event) => { events.push(event); event.preventDefault(); };
    window.addEventListener('prismlab:navigate', listener);
    try {
      const { result } = renderHook(() => useConfigurationReturn('project:conversation'));
      act(() => result.current.begin({ label: 'Research', runtime: 'codex', onReturn }));
      act(() => vi.advanceTimersByTime(0)); expect(events).toHaveLength(1);
      expect(result.current.continuation?.runtime).toBe('codex'); expect(onReturn).not.toHaveBeenCalled();
      act(() => result.current.resume()); expect(onReturn).toHaveBeenCalledOnce(); expect(onReturn).toHaveBeenCalledWith();
      act(() => result.current.resume()); expect(onReturn).toHaveBeenCalledOnce();
      act(() => result.current.begin({ label: 'Second', runtime: 'claude', onReturn }));
      act(() => result.current.resume()); act(() => vi.advanceTimersByTime(1000)); expect(events).toHaveLength(1);
    } finally { window.removeEventListener('prismlab:navigate', listener); }
  });
  it('restores the form with a useful error when another lock prevents navigation', () => {
    vi.useFakeTimers(); const onReturn = vi.fn(); const { result } = renderHook(() => useConfigurationReturn('one'));
    act(() => result.current.begin({ label: 'Research', runtime: 'codex', onReturn }));
    act(() => vi.advanceTimersByTime(1000));
    expect(result.current.continuation).toBeNull(); expect(onReturn).toHaveBeenCalledWith(expect.stringContaining('当前配置已保留'));
    act(() => vi.advanceTimersByTime(1000)); expect(onReturn).toHaveBeenCalledOnce();
  });
  it('does not redirect or reopen a form after its conversation changed or was unmounted', () => {
    vi.useFakeTimers(); const onReturn = vi.fn(); const listener = vi.fn(); window.addEventListener('prismlab:navigate', listener);
    try {
      const { result, rerender, unmount } = renderHook(({ scope }) => useConfigurationReturn(scope), { initialProps: { scope: 'one' } });
      act(() => result.current.begin({ label: 'Research', runtime: 'codex', onReturn }));
      rerender({ scope: 'two' }); act(() => vi.advanceTimersByTime(1000));
      expect(listener).not.toHaveBeenCalled(); expect(onReturn).not.toHaveBeenCalled(); expect(result.current.continuation).toBeNull();
      act(() => result.current.begin({ label: 'Other', runtime: 'claude', onReturn }));
      unmount(); act(() => vi.advanceTimersByTime(1000)); expect(listener).not.toHaveBeenCalled();
    } finally { window.removeEventListener('prismlab:navigate', listener); }
  });
});
