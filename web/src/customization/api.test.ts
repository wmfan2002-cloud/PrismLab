import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { definition } from '../test/customizationFixtures';
import { json } from '../test/fixtures';

describe('template/plan HTTP contracts', () => {
  it('keeps templates global and encodes all Project, version and task identities without automatic authorization', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json({})); const api = new ApiClient('key', transport); const value = definition();
    await api.templates(); await api.template('t/?', '18446744073709551615'); await api.createTemplate({ command_id: 'new', template_id: 't', definition: value, copied_from: null }); await api.updateTemplate('t/?', { command_id: 'edit', expected_version: '3', definition: value }); await api.copyTemplate('t/?', { command_id: 'copy', expected_version: '3', new_template_id: 'copy-id', name: '副本' });
    await api.plans('p/?'); await api.plan('p/?', 'plan/?'); await api.createPlan('p/?', { command_id: 'p-new', plan_id: 'plan', template_ref: null, definition: value, role_bindings: { research: 'current-instance' } }); await api.updatePlan('p/?', 'plan/?', { command_id: 'p-edit', expected_version: '5', definition: value, role_bindings: {} }); await api.materializePlan('p/?', 'plan/?', { command_id: 'materialize', expected_version: '6' });
    await api.forProject('p/?').executionPreview('task/?', 'instance/?', 2); await api.forProject('p/?').grantRunBudget('task/?', 'run/?', { command_id: 'grant', expected_version: '7', expected_limit: 3, new_limit: 8, reason: '用户追加' });
    expect(transport.mock.calls.map(([path]) => path)).toEqual(['/api/v1/templates', '/api/v1/templates/t%2F%3F?version=18446744073709551615', '/api/v1/templates', '/api/v1/templates/t%2F%3F', '/api/v1/templates/t%2F%3F/copy', '/api/v1/projects/p%2F%3F/plans', '/api/v1/projects/p%2F%3F/plans/plan%2F%3F', '/api/v1/projects/p%2F%3F/plans', '/api/v1/projects/p%2F%3F/plans/plan%2F%3F', '/api/v1/projects/p%2F%3F/plans/plan%2F%3F/materialize', '/api/v1/projects/p%2F%3F/task-records/task%2F%3F/execution-preview?instance_id=instance%2F%3F&revision=2', '/api/v1/projects/p%2F%3F/task-records/task%2F%3F/runs/run%2F%3F/budget']);
    expect(transport.mock.calls[3][1]?.method).toBe('PUT'); expect(transport.mock.calls[8][1]?.method).toBe('PUT'); for (const [, init] of transport.mock.calls) expect(init?.headers).toMatchObject({ Authorization: 'Bearer key' });
  });
});
