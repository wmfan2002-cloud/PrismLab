import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { json, requirements } from '../test/fixtures';

describe('immutable conversation API scope', () => {
  it('keeps existing Project URLs unchanged and scopes task clients without dropping the conversation', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json({ items: [] }));
    const base = new ApiClient('key', transport);
    await base.forProject('p/1').tasks();
    const scoped = base.forConversation('p/1', 'team/β');
    await scoped.forProject('p/1').tasks();
    await scoped.create({ command_id: 'command', task_id: 'same-task', requirements });
    expect(transport.mock.calls.map(([path]) => path)).toEqual([
      '/api/v1/projects/p%2F1/task-records?limit=50',
      '/api/v1/projects/p%2F1/conversations/team%2F%CE%B2/task-records?limit=50',
      '/api/v1/projects/p%2F1/conversations/team%2F%CE%B2/task-records',
    ]);
  });
  it('uses separate routes for identical IDs in two teams, including control, material bytes and feed streams', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async input => String(input).endsWith('/stream')
      ? new Response('event: ready\ndata: {}\n\n', { headers: { 'Content-Type': 'text/event-stream' } })
      : json({ items: [] }));
    const base = new ApiClient('key', transport);
    for (const id of ['alpha', 'beta']) {
      const api = base.forConversation('p', id);
      await api.project('p'); await api.instances('p'); await api.task('same-task');
      await api.controlProject('p', { command_id: 'same-command', expected_version: '1', action: 'pause', scope: { kind: 'project' } });
      await api.materialContent('p', 'same-material', '2');
      await api.feed('p', { scope: 'main' });
      await api.feedStream('p', { lastEventId: null, signal: new AbortController().signal });
    }
    const paths = transport.mock.calls.map(([path]) => String(path));
    expect(paths.slice(0, 7).every(path => path.startsWith('/api/v1/projects/p/conversations/alpha'))).toBe(true);
    expect(paths.slice(7).every(path => path.startsWith('/api/v1/projects/p/conversations/beta'))).toBe(true);
    expect(paths.some(path => path.endsWith('/materials/same-material/content?version=2'))).toBe(true);
    expect(transport.mock.calls.every(([, init]) => (init?.headers as Record<string, string>).Authorization === 'Bearer key')).toBe(true);
  });
  it('does not scope global services, the Project conversation directory or published material content', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json({ items: [] }));
    const api = new ApiClient('key', transport).forConversation('p', 'alpha');
    await api.projects(); await api.service(); await api.templates(); await api.agentRuntimes();
    await api.conversations('p'); await api.createConversation('p', { command_id: 'new', name: '补充实验' });
    await api.openConversation('p', 'beta', { command_id: 'open' });
    await api.publishedMaterials('p'); await api.publishedMaterialContent('p', 'pub'); await api.teamOverview('p');
    expect(transport.mock.calls.map(([path]) => path)).toEqual([
      '/api/v1/projects', '/api/v1/service', '/api/v1/templates', '/api/v1/agent-runtimes',
      '/api/v1/projects/p/conversations', '/api/v1/projects/p/conversations', '/api/v1/projects/p/conversations/beta/open',
      '/api/v1/projects/p/published-materials', '/api/v1/projects/p/published-materials/pub/content', '/api/v1/projects/p/team-overview',
    ]);
  });
  it('rejects a mismatched Project before transport, without silently falling back to its default team', async () => {
    const transport = vi.fn<typeof fetch>();
    const api = new ApiClient('key', transport).forConversation('p', 'alpha');
    expect(() => api.forProject('other')).toThrow('不属于当前对话');
    await expect(api.sendMessage('other', { command_id: 'x', expected_version: '1', text: 'message' })).rejects.toMatchObject({ code: 'conversation_scope_mismatch' });
    await expect(api.materialContent('other', 'm', '1')).rejects.toMatchObject({ code: 'conversation_scope_mismatch' });
    await expect(api.feedStream('other', { lastEventId: null, signal: new AbortController().signal })).rejects.toMatchObject({ code: 'conversation_scope_mismatch' });
    await expect(api.teamOverview('other')).rejects.toMatchObject({ code: 'conversation_scope_mismatch' });
    expect(transport).not.toHaveBeenCalled();
  });
  it('publishes the selected version and imports it into only the destination team', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json({}));
    const root = new ApiClient('key', transport);
    await root.forConversation('p', 'source').publishMaterial('p', 'report', { command_id: 'publish', version: '2' });
    await root.forConversation('p', 'target').importMaterial('p', { command_id: 'import', publication_id: 'pub', material_id: 'input' });
    expect(transport.mock.calls.map(([path]) => path)).toEqual([
      '/api/v1/projects/p/conversations/source/materials/report/publish',
      '/api/v1/projects/p/conversations/target/material-imports',
    ]);
    expect(JSON.parse(String(transport.mock.calls[0][1]?.body))).toEqual({ command_id: 'publish', version: '2' });
  });
});
