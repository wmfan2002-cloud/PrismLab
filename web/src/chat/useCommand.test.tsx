import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../api';
import { useCommand, useLatest } from './useCommand';

describe('durable UI command attempts', () => {
  it('retains an ambiguous operation and refuses replacement until exact retry succeeds', async () => {
    const failure = vi.fn(); const success = vi.fn(); const original = vi.fn().mockRejectedValueOnce(new ApiError('network_error', 'offline')).mockResolvedValue({ version: '3' }); const replacement = vi.fn();
    const { result } = renderHook(() => useCommand(failure));
    act(() => { result.current.execute(original, success); }); await waitFor(() => expect(result.current.uncertain).toBe(true));
    act(() => { result.current.execute(replacement, success); result.current.clear(); }); expect(replacement).not.toHaveBeenCalled(); expect(result.current.error).toBeTruthy();
    await act(async () => { await result.current.retry(); }); expect(original).toHaveBeenCalledTimes(2); expect(success).toHaveBeenCalledWith({ version: '3' }); expect(result.current.locked).toBe(false);
  });
  it('retries the frozen body through the newly authenticated client after a 401', async () => {
    const first = { send: vi.fn().mockRejectedValue(new ApiError('network_error', 'offline')) }; const expired = { send: vi.fn().mockRejectedValue(new ApiError('authentication_required', 'expired', 401)) }; const latest = { send: vi.fn().mockResolvedValue('saved') };
    const { result, rerender } = renderHook(({ client }) => ({ command: useCommand(vi.fn()), client: useLatest(client) }), { initialProps: { client: first } });
    const body = { command_id: 'same-command', expected_version: '7', text: '原文' }; const done = vi.fn();
    act(() => result.current.command.execute(() => result.current.client.current.send(body), done)); await waitFor(() => expect(result.current.command.uncertain).toBe(true));
    rerender({ client: expired }); await act(async () => { await result.current.command.retry(); }); expect(result.current.command.uncertain).toBe(true);
    rerender({ client: latest }); await act(async () => { await result.current.command.retry(); }); expect(latest.send).toHaveBeenCalledWith(body); expect(expired.send).toHaveBeenCalledWith(body); expect(done).toHaveBeenCalledWith('saved');
  });
  it('does not duplicate an in-flight request and permits an explicit conflict review reset', async () => {
    let reject!: (value: Error) => void; const run = vi.fn().mockImplementation(() => new Promise((_resolve, failed) => { reject = failed; })); const next = vi.fn();
    const { result } = renderHook(() => useCommand(vi.fn())); act(() => { result.current.execute(run, vi.fn()); result.current.execute(next, vi.fn()); result.current.clear(); }); expect(run).toHaveBeenCalledTimes(1); expect(next).not.toHaveBeenCalled();
    await act(async () => { reject(new ApiError('version_conflict', 'changed', 409)); }); expect(result.current.conflict).toBe(true); expect(result.current.locked).toBe(false);
    act(() => result.current.clear()); expect(result.current.error).toBeNull(); await act(async () => result.current.retry()); expect(run).toHaveBeenCalledTimes(1);
  });
});
