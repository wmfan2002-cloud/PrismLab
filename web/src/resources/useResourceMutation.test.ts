import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { json } from '../test/fixtures';
import type { ResourceDelete, ResourceReceipt, ResourceWrite } from './types';
import { useResourceMutation } from './useResourceMutation';

const RESOURCE_ID = 'resource/papers';
const COMMAND_ID = 'save/original';

function writeBody(commandId = COMMAND_ID): ResourceWrite {
  return { command_id: commandId, expected_version: '9007199254740993', definition: {
    kind: 'mcp', name: 'papers', description: '论文检索', transport: 'stdio', command: 'node', url: null,
    args: { op: 'set', value: ['server.js', '--quiet'] }, env: { API_KEY: { op: 'set', value: 'original-private-value' } }, headers: {},
  } };
}

function receipt(remove = false, commandId = COMMAND_ID, resourceId = RESOURCE_ID): ResourceReceipt {
  return { command_id: commandId, resource: remove ? null : { resource_id: resourceId, version: '9007199254740994', name: 'papers', kind: 'mcp' }, deleted_id: remove ? resourceId : null };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(yes => { resolve = yes; });
  return { promise, resolve };
}

describe('resource command recovery', () => {
  it.each([false, true])('retries the immutable original body and command with the renewed API token (delete: %s)', async remove => {
    const originalTransport = vi.fn<typeof fetch>().mockRejectedValue(new TypeError('response lost'));
    const saved = receipt(remove); const replayTransport = vi.fn<typeof fetch>().mockResolvedValue(json(saved));
    const first = new ApiClient('expired-token', originalTransport); const renewed = new ApiClient('renewed-token', replayTransport);
    const body: ResourceWrite | ResourceDelete = remove ? { command_id: COMMAND_ID, expected_version: '9007199254740993' } : writeBody();
    const originalBody = JSON.stringify(body); const done = vi.fn();
    const { result, rerender } = renderHook(({ api }) => useResourceMutation(api), { initialProps: { api: first } });
    await act(async () => result.current.execute(RESOURCE_ID, body, remove, done));
    expect(result.current.uncertain).toBe(true); expect(result.current.locked).toBe(true);

    body.command_id = 'different-command'; body.expected_version = 'new-version';
    if ('definition' in body) {
      body.definition.name = 'changed-draft';
      if (body.definition.kind === 'mcp') {
        if (body.definition.args.op === 'set') body.definition.args.value[0] = 'changed-server.js';
        body.definition.env.API_KEY = { op: 'set', value: 'changed-private-value' };
      }
    }
    rerender({ api: renewed }); await act(async () => result.current.retry());

    const path = `/api/v1/agent-config/resources/resource%2Fpapers${remove ? '/delete' : ''}`;
    expect(originalTransport).toHaveBeenCalledOnce(); expect(replayTransport).toHaveBeenCalledOnce();
    expect(originalTransport.mock.calls[0]).toEqual([path, expect.objectContaining({ body: originalBody, headers: expect.objectContaining({ Authorization: 'Bearer expired-token' }) })]);
    expect(replayTransport.mock.calls[0]).toEqual([path, expect.objectContaining({ method: remove ? 'POST' : 'PUT', body: originalBody, headers: expect.objectContaining({ Authorization: 'Bearer renewed-token' }) })]);
    expect(done).toHaveBeenCalledExactlyOnceWith(saved); expect(result.current.locked).toBe(false); expect(result.current.uncertain).toBe(false);
    if (!remove) expect(saved.resource).not.toHaveProperty('definition');
  });

  it('reconciles through the renewed connection without resending or requiring a resource definition', async () => {
    const originalTransport = vi.fn<typeof fetch>().mockRejectedValue(new TypeError('response lost'));
    const saved = receipt(); const renewedTransport = vi.fn<typeof fetch>().mockResolvedValue(json(saved));
    const first = new ApiClient('expired-token', originalTransport); const renewed = new ApiClient('renewed-token', renewedTransport);
    const done = vi.fn(); const { result, rerender } = renderHook(({ api }) => useResourceMutation(api), { initialProps: { api: first } });
    await act(async () => result.current.execute(RESOURCE_ID, writeBody(), false, done));
    rerender({ api: renewed }); await act(async () => result.current.reconcile());
    expect(originalTransport).toHaveBeenCalledOnce(); expect(renewedTransport).toHaveBeenCalledOnce();
    expect(renewedTransport.mock.calls[0]).toEqual(['/api/v1/agent-config/resources/operations/save%2Foriginal', expect.objectContaining({ method: 'GET', headers: { Authorization: 'Bearer renewed-token' } })]);
    expect(done).toHaveBeenCalledExactlyOnceWith(saved); expect(result.current.locked).toBe(false);
  });

  it.each([
    { label: 'save command', remove: false, invalid: receipt(false, 'another-command') },
    { label: 'saved resource', remove: false, invalid: receipt(false, COMMAND_ID, 'another-resource') },
    { label: 'delete receipt for a save', remove: false, invalid: receipt(true) },
    { label: 'both operation types for a save', remove: false, invalid: { ...receipt(false), deleted_id: RESOURCE_ID } },
    { label: 'delete command', remove: true, invalid: receipt(true, 'another-command') },
    { label: 'deleted resource', remove: true, invalid: receipt(true, COMMAND_ID, 'another-resource') },
    { label: 'save receipt for a delete', remove: true, invalid: receipt(false) },
    { label: 'both operation types for a delete', remove: true, invalid: { ...receipt(true), resource: receipt(false).resource } },
  ])('keeps a mismatched $label receipt locked until the exact original operation is confirmed', async ({ remove, invalid }) => {
    const api = new ApiClient('token'); const valid = receipt(remove);
    const save = vi.spyOn(api, 'putResource').mockResolvedValue(invalid); const removeResource = vi.spyOn(api, 'deleteResource').mockResolvedValue(invalid);
    const read = vi.spyOn(api, 'resourceOperation').mockResolvedValueOnce(invalid).mockResolvedValueOnce(valid); const done = vi.fn(); const otherDone = vi.fn();
    const { result } = renderHook(() => useResourceMutation(api));
    await act(async () => result.current.execute(RESOURCE_ID, remove ? { command_id: COMMAND_ID, expected_version: '1' } : writeBody(), remove, done));
    expect(result.current.uncertain).toBe(true); expect(result.current.locked).toBe(true); expect(result.current.note).toContain('不一致'); expect(done).not.toHaveBeenCalled();
    act(() => { result.current.clear(); result.current.execute('another-resource', writeBody('new-command'), false, otherDone); });
    expect(save.mock.calls.length + removeResource.mock.calls.length).toBe(1);
    await act(async () => result.current.reconcile());
    expect(result.current.locked).toBe(true); expect(done).not.toHaveBeenCalled();
    await act(async () => result.current.reconcile());
    expect(read.mock.calls).toEqual([[COMMAND_ID], [COMMAND_ID]]); expect(done).toHaveBeenCalledExactlyOnceWith(valid); expect(otherDone).not.toHaveBeenCalled();
    expect(result.current.locked).toBe(false); expect(result.current.uncertain).toBe(false); expect(result.current.note).toBe('');
  });

  it.each([
    { label: 'busy', failure: new ApiError('busy', '资源库忙碌', 503) },
    { label: 'starting', failure: new ApiError('agent_config_starting', '服务初始化中', 503) },
    { label: 'unavailable', failure: new ApiError('agent_config_unavailable', '服务不可用', 503) },
    { label: 'not configured', failure: new ApiError('agent_config_not_configured', '服务未配置', 503) },
    { label: 'unauthorized', failure: new ApiError('unauthorized', '连接已过期', 401) },
    { label: 'forbidden', failure: new ApiError('forbidden', '当前连接没有权限', 403) },
    { label: 'invalid input', failure: new ApiError('invalid_input', '输入校验失败', 400) },
    { label: 'version conflict', failure: new ApiError('version_conflict', '资源版本改变', 409) },
    { label: 'other rejection', failure: new ApiError('other_rejection', '请求被拒绝', 422) },
    { label: 'server failure', failure: new ApiError('storage_failed', '保存状态无法核对', 500) },
    { label: 'another network failure', failure: new TypeError('offline') },
  ])('keeps the committed original command uncertain after a retry reports $label', async ({ failure }) => {
    const api = new ApiClient('token'); let committed: ResourceReceipt | null = null;
    const save = vi.spyOn(api, 'putResource').mockImplementationOnce(async () => { committed = receipt(); throw new ApiError('network_error', '已提交但回复丢失'); }).mockRejectedValueOnce(failure);
    const read = vi.spyOn(api, 'resourceOperation').mockImplementation(async commandId => {
      expect(commandId).toBe(COMMAND_ID); expect(committed).not.toBeNull(); return committed!;
    });
    const done = vi.fn(); const otherDone = vi.fn(); const body = writeBody(); const { result } = renderHook(() => useResourceMutation(api));
    await act(async () => result.current.execute(RESOURCE_ID, body, false, done));
    expect(result.current.uncertain).toBe(true);
    await act(async () => result.current.retry());
    expect(result.current.busy).toBe(false); expect(result.current.uncertain).toBe(true); expect(result.current.locked).toBe(true); expect(result.current.error).not.toBeNull();
    act(() => { result.current.clear(); result.current.execute('another-resource', writeBody('new-command'), false, otherDone); });
    expect(result.current.uncertain).toBe(true); expect(save.mock.calls).toEqual([[RESOURCE_ID, body], [RESOURCE_ID, body]]); expect(done).not.toHaveBeenCalled();
    await act(async () => result.current.reconcile());
    expect(read).toHaveBeenCalledExactlyOnceWith(COMMAND_ID); expect(done).toHaveBeenCalledExactlyOnceWith(committed); expect(otherDone).not.toHaveBeenCalled();
    expect(result.current.uncertain).toBe(false); expect(result.current.locked).toBe(false);
  });

  it('retains a committed delete after a definite retry rejection and reconciles the original delete', async () => {
    const api = new ApiClient('token'); const body: ResourceDelete = { command_id: COMMAND_ID, expected_version: '2' }; const saved = receipt(true);
    const remove = vi.spyOn(api, 'deleteResource').mockRejectedValueOnce(new ApiError('network_error', '删除回复丢失')).mockRejectedValueOnce(new ApiError('busy', '资源库忙碌', 503));
    const read = vi.spyOn(api, 'resourceOperation').mockResolvedValue(saved); const done = vi.fn(); const { result } = renderHook(() => useResourceMutation(api));
    await act(async () => result.current.execute(RESOURCE_ID, body, true, done));
    await act(async () => result.current.retry());
    expect(result.current.uncertain).toBe(true); expect(result.current.locked).toBe(true); expect(remove.mock.calls).toEqual([[RESOURCE_ID, body], [RESOURCE_ID, body]]);
    await act(async () => result.current.reconcile());
    expect(read).toHaveBeenCalledExactlyOnceWith(COMMAND_ID); expect(done).toHaveBeenCalledExactlyOnceWith(saved); expect(result.current.locked).toBe(false);
  });

  it.each([
    { code: 'busy', status: 503 }, { code: 'agent_config_starting', status: 503 }, { code: 'agent_config_unavailable', status: 503 },
    { code: 'agent_config_not_configured', status: 503 }, { code: 'unauthorized', status: 401 }, { code: 'version_conflict', status: 409 },
  ])('does not mark an initial $code rejection uncertain or retain a request to replay', async ({ code, status }) => {
    const api = new ApiClient('token'); const failure = new ApiError(code, '请求没有写入', status); const saved = receipt(false, 'new-command');
    const save = vi.spyOn(api, 'putResource').mockRejectedValueOnce(failure).mockResolvedValueOnce(saved); const read = vi.spyOn(api, 'resourceOperation'); const done = vi.fn();
    const { result } = renderHook(() => useResourceMutation(api));
    await act(async () => result.current.execute(RESOURCE_ID, writeBody(), false, done));
    expect(result.current.error).toBe(failure); expect(result.current.uncertain).toBe(false); expect(result.current.locked).toBe(false);
    await act(async () => { result.current.retry(); result.current.reconcile(); });
    expect(save).toHaveBeenCalledOnce(); expect(read).not.toHaveBeenCalled();
    act(() => result.current.clear()); expect(result.current.error).toBeNull();
    await act(async () => result.current.execute(RESOURCE_ID, writeBody('new-command'), false, done));
    expect(save).toHaveBeenCalledTimes(2); expect(done).toHaveBeenCalledExactlyOnceWith(saved);
  });

  it.each([{ code: 'not_found', status: 404 }, { code: 'unauthorized', status: 401 }, { code: 'storage_unavailable', status: 503 }])('keeps the original request available when reconciliation reports $code', async ({ code, status }) => {
    const api = new ApiClient('token'); const saved = receipt(); const body = writeBody();
    const save = vi.spyOn(api, 'putResource').mockRejectedValueOnce(new ApiError('storage_failed', '可能已写入', 500)).mockResolvedValueOnce(saved);
    const read = vi.spyOn(api, 'resourceOperation').mockRejectedValue(new ApiError(code, '记录暂不可读取', status)); const done = vi.fn(); const { result } = renderHook(() => useResourceMutation(api));
    await act(async () => result.current.execute(RESOURCE_ID, body, false, done));
    await act(async () => result.current.reconcile());
    expect(read).toHaveBeenCalledExactlyOnceWith(COMMAND_ID); expect(result.current.uncertain).toBe(true); expect(result.current.locked).toBe(true); expect(done).not.toHaveBeenCalled();
    expect(result.current.note).toContain(code === 'not_found' ? '未找到原请求记录' : '记录暂不可读取');
    await act(async () => result.current.retry());
    expect(save.mock.calls).toEqual([[RESOURCE_ID, body], [RESOURCE_ID, body]]); expect(done).toHaveBeenCalledExactlyOnceWith(saved); expect(result.current.locked).toBe(false);
  });

  it('blocks duplicate sends and clears while the original request is in flight', async () => {
    const api = new ApiClient('token'); const pending = deferred<ResourceReceipt>(); const save = vi.spyOn(api, 'putResource').mockReturnValue(pending.promise);
    const read = vi.spyOn(api, 'resourceOperation'); const done = vi.fn(); const otherDone = vi.fn(); const { result } = renderHook(() => useResourceMutation(api));
    act(() => result.current.execute(RESOURCE_ID, writeBody(), false, done));
    expect(result.current.busy).toBe(true); expect(result.current.locked).toBe(true); expect(result.current.uncertain).toBe(false);
    act(() => { result.current.retry(); result.current.reconcile(); result.current.clear(); result.current.execute('another-resource', writeBody('new-command'), false, otherDone); });
    expect(save).toHaveBeenCalledOnce(); expect(read).not.toHaveBeenCalled();
    const saved = receipt(); await act(async () => pending.resolve(saved));
    expect(done).toHaveBeenCalledExactlyOnceWith(saved); expect(otherDone).not.toHaveBeenCalled(); expect(result.current.busy).toBe(false); expect(result.current.locked).toBe(false);
    await act(async () => { result.current.retry(); result.current.reconcile(); });
    expect(save).toHaveBeenCalledOnce(); expect(read).not.toHaveBeenCalled();
  });
});
