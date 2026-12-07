import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { applied, catalog, channel } from '../test/agentConfigFixtures';
import { AgentConfigApi, AgentConfigError } from './api';
import type { AppliedView, Catalog, ChannelView } from './types';
import { useAgentConfig } from './useAgentConfig';

function deferred<T>() {
  let resolve!: (value: T) => void; let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

function source() {
  const api = new AgentConfigApi('synthetic');
  const readCatalog = vi.spyOn(api, 'catalog').mockResolvedValue(catalog());
  vi.spyOn(api, 'presets').mockResolvedValue({ items: [] });
  const channels = vi.spyOn(api, 'channels').mockResolvedValue({ items: [channel()] });
  vi.spyOn(api, 'detections').mockResolvedValue({ state: 'not_scanned', items: [] });
  const readApplied = vi.spyOn(api, 'applied').mockImplementation(async runtime => applied(runtime));
  return { api, readCatalog, channels, readApplied };
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe('configuration read lifetime', () => {
  it('does not recreate an initialization retry after its page unmounts', async () => {
    const { api, readCatalog } = source(); const pending = deferred<Catalog>();
    readCatalog.mockReturnValueOnce(pending.promise);
    const { unmount } = renderHook(() => useAgentConfig(api, true));
    expect(readCatalog).toHaveBeenCalledTimes(1); unmount();
    await act(async () => { pending.reject(new AgentConfigError('agent_config_starting', '正在初始化', 503)); });
    expect(vi.getTimerCount()).toBe(0);
    await act(async () => { await vi.advanceTimersByTimeAsync(10000); });
    expect(readCatalog).toHaveBeenCalledTimes(1);
  });

  it('does not start dependent applied reads after a late base response on an unmounted page', async () => {
    const { api, readCatalog, readApplied } = source(); const pending = deferred<Catalog>();
    readCatalog.mockReturnValueOnce(pending.promise);
    const { unmount } = renderHook(() => useAgentConfig(api, true)); unmount();
    await act(async () => { pending.resolve(catalog()); });
    expect(readApplied).not.toHaveBeenCalled();
  });

  it('ignores the old initialization failure after stopping and resuming the same client', async () => {
    const { api, readCatalog } = source(); const pending = deferred<Catalog>();
    readCatalog.mockReturnValueOnce(pending.promise);
    const { result, rerender } = renderHook(({ active }) => useAgentConfig(api, active), { initialProps: { active: true } });
    rerender({ active: false }); rerender({ active: true });
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(result.current.state.kind).toBe('ready');
    await act(async () => { pending.reject(new AgentConfigError('agent_config_starting', '旧初始化结果', 503)); });
    expect(result.current.state.kind).toBe('ready'); expect(vi.getTimerCount()).toBe(0);
    expect(readCatalog).toHaveBeenCalledTimes(2);
  });

  it('keeps a newer successful reload when an older request reports initializing later', async () => {
    const { api, readCatalog } = source(); const pending = deferred<Catalog>();
    readCatalog.mockReturnValueOnce(pending.promise);
    const { result } = renderHook(() => useAgentConfig(api, true));
    await act(async () => { await result.current.reload(); });
    expect(result.current.state.kind).toBe('ready');
    await act(async () => { pending.reject(new AgentConfigError('agent_config_starting', '已过期的初始化结果', 503)); });
    expect(result.current.state.kind).toBe('ready'); expect(result.current.reading).toBe(false);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('ignores a superseded token response before making dependent reads', async () => {
    const first = source(); const second = source(); const pending = deferred<Catalog>();
    first.readCatalog.mockReturnValueOnce(pending.promise);
    const { result, rerender } = renderHook(({ api }) => useAgentConfig(api, true), { initialProps: { api: first.api } });
    rerender({ api: second.api }); await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(result.current.state.kind).toBe('ready');
    await act(async () => { pending.resolve(catalog()); });
    expect(first.readApplied).not.toHaveBeenCalled(); expect(second.readApplied).toHaveBeenCalledTimes(2);
  });

  it('clears an already scheduled retry when disabled and rejects saved reload callbacks after unmount', async () => {
    const { api, readCatalog } = source();
    readCatalog.mockRejectedValueOnce(new AgentConfigError('agent_config_starting', '正在初始化', 503));
    const { result, rerender, unmount } = renderHook(({ active }) => useAgentConfig(api, active), { initialProps: { active: true } });
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(result.current.state.kind).toBe('starting'); expect(vi.getTimerCount()).toBe(1);
    const { reload, refreshChannels, refreshApplied } = result.current;
    rerender({ active: false });
    expect(result.current.reading).toBe(false); expect(vi.getTimerCount()).toBe(0);
    unmount();
    await act(async () => { await reload(); await refreshChannels(); await refreshApplied('claude'); await vi.advanceTimersByTimeAsync(10000); });
    expect(readCatalog).toHaveBeenCalledTimes(1);
  });

  it('keeps the existing initialization retry and reports genuine failures while mounted', async () => {
    const { api, readCatalog } = source(); const failed = vi.fn();
    readCatalog.mockRejectedValueOnce(new AgentConfigError('agent_config_starting', '正在初始化', 503));
    const { result } = renderHook(() => useAgentConfig(api, true, failed));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(result.current.state.kind).toBe('starting');
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(result.current.state.kind).toBe('ready'); expect(failed).not.toHaveBeenCalled();
    const error = new AgentConfigError('network_error', '本地服务不可达'); readCatalog.mockRejectedValueOnce(error);
    await act(async () => { await result.current.reload(); });
    expect(result.current.state).toEqual({ kind: 'failed', error }); expect(failed).toHaveBeenCalledWith(error);
  });

  it('does not publish late channel or applied refresh failures after unmount', async () => {
    const { api, channels, readApplied } = source(); const failed = vi.fn();
    const { result, unmount } = renderHook(() => useAgentConfig(api, true, failed));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const channelRead = deferred<{ items: ChannelView[] }>(); const appliedRead = deferred<AppliedView>();
    channels.mockReturnValueOnce(channelRead.promise); readApplied.mockReturnValueOnce(appliedRead.promise);
    const channelDone = result.current.refreshChannels(); const appliedDone = result.current.refreshApplied('claude');
    unmount();
    await act(async () => {
      channelRead.reject(new AgentConfigError('network_error', '晚到渠道失败'));
      appliedRead.reject(new AgentConfigError('network_error', '晚到写入状态失败'));
      await Promise.all([channelDone, appliedDone]);
    });
    expect(failed).not.toHaveBeenCalled(); expect(vi.getTimerCount()).toBe(0);
  });

  it('keeps a committed channel when an older full reload finishes later', async () => {
    const b = source(); const { result } = renderHook(() => useAgentConfig(b.api, true));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const pending = deferred<AppliedView>(); b.readApplied.mockReturnValueOnce(pending.promise); let reading!: Promise<void>;
    act(() => { reading = result.current.reload(); }); await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const saved = channel({ version: '2', name: '新保存的渠道' }); act(() => result.current.acceptChannel({ command_id: 'save', channel: saved }));
    await act(async () => { pending.resolve(applied('claude')); await reading; });
    expect(result.current.data?.channels).toEqual([saved]);
  });

  it('does not resurrect a deleted channel from an overlapping refresh', async () => {
    const b = source(); const { result } = renderHook(() => useAgentConfig(b.api, true));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const pending = deferred<{ items: ChannelView[] }>(); b.channels.mockReturnValueOnce(pending.promise);
    const reading = result.current.refreshChannels(); act(() => result.current.acceptDelete({ command_id: 'delete', channel_id: 'channel-a', deleted_version: '1' }));
    await act(async () => { pending.resolve({ items: [channel()] }); await reading; });
    expect(result.current.data?.channels).toEqual([]);
  });

  it('reports a section refresh failure without dropping its saved data and clears it after recovery', async () => {
    const b = source(); const { result } = renderHook(() => useAgentConfig(b.api, true));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    b.channels.mockRejectedValueOnce(new AgentConfigError('busy', '读取正忙', 503));
    await act(async () => { await result.current.refreshChannels(); });
    expect(result.current.data?.channels).toHaveLength(1); expect(result.current.refreshErrors.channels?.message).toBe('读取正忙');
    await act(async () => { await result.current.refreshChannels(); }); expect(result.current.refreshErrors.channels).toBeUndefined();
  });
});
