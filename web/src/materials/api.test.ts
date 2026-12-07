import { Blob as NodeBlob } from 'node:buffer';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import type { MaterialCreate, MaterialUpdate } from './types';

// Response must produce the text/arrayBuffer-capable Blob used by browsers, rather than jsdom's partial Blob.
beforeEach(() => vi.stubGlobal('Blob', NodeBlob));
afterEach(() => vi.unstubAllGlobals());

const value: MaterialCreate = { command_id: 'save-1', material_id: 'material-one', title: '研究计划', category: '计划', tags: ['检索'], content: { kind: 'markdown', text: '# 问题' }, change_note: '建立起点', origin: null, inputs: [] };

describe('project material API client', () => {
  it('uses encoded project/material/version paths and preserves exact mutation bodies', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => new Response('{}', { headers: { 'Content-Type': 'application/json' } }));
    const api = new ApiClient('private-key', transport);
    const update: MaterialUpdate = { ...value, expected_version: '4' };
    await api.materials('p/?'); await api.material('p/?', 'm/?'); await api.material('p/?', 'm/?', '9007199254740993'); await api.materialVersions('p/?', 'm/?');
    await api.createMaterial('p/?', value); await api.updateMaterial('p/?', 'm/?', update);
    await api.taskMaterials('p/?', 't/?'); const inputs = { command_id: 'inputs-1', expected_task_version: '8', expected_version: '2', inputs: [{ material_id: 'm-one', version: '4' }] }; await api.setTaskMaterials('p/?', 't/?', inputs);
    expect(transport.mock.calls.map(call => call[0])).toEqual([
      '/api/v1/projects/p%2F%3F/materials', '/api/v1/projects/p%2F%3F/materials/m%2F%3F',
      '/api/v1/projects/p%2F%3F/materials/m%2F%3F?version=9007199254740993', '/api/v1/projects/p%2F%3F/materials/m%2F%3F/versions',
      '/api/v1/projects/p%2F%3F/materials', '/api/v1/projects/p%2F%3F/materials/m%2F%3F',
      '/api/v1/projects/p%2F%3F/tasks/t%2F%3F/materials', '/api/v1/projects/p%2F%3F/tasks/t%2F%3F/materials',
    ]);
    expect(transport.mock.calls[4][1]).toMatchObject({ method: 'POST', body: JSON.stringify(value) });
    expect(transport.mock.calls[5][1]).toMatchObject({ method: 'PUT', body: JSON.stringify(update) });
    expect(transport.mock.calls[7][1]).toMatchObject({ method: 'PUT', body: JSON.stringify(inputs) });
    for (const call of transport.mock.calls) expect(call[1]).toMatchObject({ headers: expect.objectContaining({ Authorization: 'Bearer private-key' }), cache: 'no-store', credentials: 'omit' });
  });

  it('reads binary snapshot bytes with bearer headers, including on a project-scoped client', async () => {
    const bytes = new Uint8Array([137, 80, 78, 71, 13, 10]);
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => new Response(bytes, { headers: { 'Content-Type': 'image/png' } }));
    const api = new ApiClient('secret', transport).forProject('scoped');
    const content = await api.materialContent('p/?', 'm/?', '2');
    expect(Array.from(new Uint8Array(await content.arrayBuffer()))).toEqual(Array.from(bytes));
    expect(transport).toHaveBeenCalledWith('/api/v1/projects/p%2F%3F/materials/m%2F%3F/content?version=2', expect.objectContaining({ method: 'GET', headers: { Authorization: 'Bearer secret' }, credentials: 'omit', cache: 'no-store' }));
    expect(transport.mock.calls[0][0]).not.toContain('secret');
  });

  it('queries exact Runs and follows independent history cursors without putting credentials in URLs', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => new Response('{}', { headers: { 'Content-Type': 'application/json' } }));
    const api = new ApiClient('private-key', transport);
    await api.taskMaterials('p/?', 'task/?', 'old / run', 2);
    await api.runMaterials('p/?', 'task/?', 'run/?');
    await api.runMaterials('p/?', 'task/?', 'run/?', { input_before: 8, input_limit: 2, outputs_after: 'opaque+/=', outputs_limit: 3 });
    expect(transport.mock.calls.map(call => call[0])).toEqual([
      '/api/v1/projects/p%2F%3F/tasks/task%2F%3F/materials?after=old+%2F+run&limit=2',
      '/api/v1/projects/p%2F%3F/tasks/task%2F%3F/runs/run%2F%3F/materials',
      '/api/v1/projects/p%2F%3F/tasks/task%2F%3F/runs/run%2F%3F/materials?input_before=8&input_limit=2&outputs_after=opaque%2B%2F%3D&outputs_limit=3',
    ]);
    for (const [url, init] of transport.mock.calls) { expect(url).not.toContain('private-key'); expect(init?.headers).toMatchObject({ Authorization: 'Bearer private-key' }); }
  });

  it('retains server failure categories and handles non-JSON content refusals', async () => {
    const transport = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: { code: 'material_content_unavailable', message: '外部引用没有快照内容。' } }), { status: 409 }))
      .mockResolvedValueOnce(new Response('not found', { status: 404 }))
      .mockRejectedValueOnce(new Error('offline'));
    const api = new ApiClient('key', transport);
    await expect(api.materialContent('p', 'm', '1')).rejects.toMatchObject({ code: 'material_content_unavailable', status: 409, message: '外部引用没有快照内容。' });
    await expect(api.materialContent('p', 'm', '1')).rejects.toMatchObject({ code: 'request_failed', status: 404 });
    await expect(api.materialContent('p', 'm', '1')).rejects.toBeInstanceOf(ApiError);
  });

  it('cancels an abandoned binary request through the caller signal', async () => {
    const controller = new AbortController();
    const transport = vi.fn<typeof fetch>().mockImplementation(async (_input, init) => {
      expect(init?.signal).toBe(controller.signal);
      throw new DOMException('Aborted', 'AbortError');
    });
    controller.abort();
    await expect(new ApiClient('key', transport).materialContent('p', 'm', '1', controller.signal)).rejects.toMatchObject({ code: 'network_error' });
  });
});
