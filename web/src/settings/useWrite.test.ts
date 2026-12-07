import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { AgentConfigApi, AgentConfigError } from './api';
import { channel } from '../test/agentConfigFixtures';
import { resultUnknown, useWrite } from './useWrite';

describe('channel command recovery', () => {
  it.each(['native_pending', 'native_aborted'] as const)('lets an interrupted Pi operation leave its dialog for explicit recovery (%s)', async kind => {
    const api = new AgentConfigApi('token'); const done = vi.fn(); const send = vi.fn().mockRejectedValue(new AgentConfigError('network_error', 'lost'));
    const { result } = renderHook(() => useWrite(api));
    await act(async () => result.current.run('pi-write', send, () => null, done));
    vi.spyOn(api, 'operation').mockResolvedValue(kind === 'native_pending' ? { kind, receipt: { command_id: 'pi-write', runtime: 'pi', applied_version: '1' } } : { kind, receipt: { command_id: 'pi-write' } });
    await act(async () => result.current.reconcile());
    expect(result.current.locked).toBe(false); expect(result.current.uncertain).toBe(false);
    expect(result.current.error?.code).toBe(kind); expect(done).not.toHaveBeenCalled(); expect(send).toHaveBeenCalledOnce();
  });
  it('retries the original command with renewed connection credentials, not the captured client', async () => {
    const first = new AgentConfigApi('expired'); const renewed = new AgentConfigApi('renewed');
    const original = vi.spyOn(first, 'deleteChannel').mockRejectedValue(new AgentConfigError('network_error', 'response lost'));
    const receipt = { command_id: 'delete-original', channel_id: channel().id, deleted_version: '1' };
    const replay = vi.spyOn(renewed, 'deleteChannel').mockResolvedValue(receipt); const done = vi.fn();
    const { result, rerender } = renderHook(({ api }) => useWrite(api), { initialProps: { api: first } });
    const body = { command_id: receipt.command_id, expected_version: '1' };
    await act(async () => result.current.run(body.command_id, client => client.deleteChannel(channel().id, body), operation => operation.kind === 'channel_delete' ? operation.receipt : null, done));
    expect(original).toHaveBeenCalledOnce(); expect(result.current.uncertain).toBe(true);
    rerender({ api: renewed }); await act(async () => result.current.retry());
    expect(replay).toHaveBeenCalledWith(channel().id, body); expect(original).toHaveBeenCalledOnce(); expect(done).toHaveBeenCalledWith(receipt); expect(result.current.locked).toBe(false);
  });
  it('reconciles an unknown result through the current client without resending', async () => {
    const first = new AgentConfigApi('expired'); const renewed = new AgentConfigApi('renewed'); const send = vi.fn().mockRejectedValue(new AgentConfigError('network_error', 'lost'));
    const receipt = { command_id: 'delete-original', channel_id: 'channel-a', deleted_version: '1' };
    const read = vi.spyOn(renewed, 'operation').mockResolvedValue({ kind: 'channel_delete', receipt }); const done = vi.fn();
    const { result, rerender } = renderHook(({ api }) => useWrite(api), { initialProps: { api: first } });
    await act(async () => result.current.run(receipt.command_id, send, operation => operation.kind === 'channel_delete' ? operation.receipt : null, done));
    rerender({ api: renewed }); await act(async () => result.current.reconcile());
    expect(read).toHaveBeenCalledWith(receipt.command_id); expect(send).toHaveBeenCalledOnce(); expect(done).toHaveBeenCalledWith(receipt);
  });
  it('distinguishes pre-handler failures from genuinely uncertain writes', () => {
    expect(resultUnknown(new AgentConfigError('busy', 'busy', 503))).toBe(false);
    expect(resultUnknown(new AgentConfigError('agent_config_unavailable', 'unavailable', 503))).toBe(false);
    expect(resultUnknown(new AgentConfigError('version_conflict', 'changed', 409))).toBe(false);
    expect(resultUnknown(new AgentConfigError('storage_failed', 'unknown', 500))).toBe(true);
    expect(resultUnknown(new AgentConfigError('network_error', 'lost'))).toBe(true);
  });
});
