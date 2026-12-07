import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { json, requirements } from '../test/fixtures';
import { project } from '../test/chatFixtures';
import { coordinatorPreview } from '../test/projectEntryFixtures';

describe('explicit Project API boundaries', () => {
  it('separates creation, reconciliation and read-only handoff preview while preserving the entire reviewed object', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json(project())); const api = new ApiClient('token', transport); const preview = coordinatorPreview();
    await api.createProject({ command_id: 'create', parent: 'D:\\work', directory_name: 'new', name: 'new' }); await api.reconcileProjectCreation('original/?', { command_id: 'reconcile', expected_workspace: 'D:\\work\\new', confirm_existing: true });
    await api.previewCoordinator('project/?', { instance_id: 'next', executor_ids: [], mode: 'fine' }); await api.selectCoordinator('project/?', { command_id: 'handoff', expected_version: preview.version, instance_id: 'next', executor_ids: [], mode: 'fine', handoff: { expected_preview: preview, note: '补充' } });
    expect(transport.mock.calls.map(([path]) => path)).toEqual(['/api/v1/projects/create', '/api/v1/projects/create/original%2F%3F/reconcile', '/api/v1/projects/project%2F%3F/coordinator/preview', '/api/v1/projects/project%2F%3F/coordinator']); expect(transport.mock.calls.every(([, init]) => init?.method === 'POST')).toBe(true); expect(JSON.parse(String(transport.mock.calls[3][1]?.body)).handoff).toEqual({ expected_preview: preview, note: '补充' });
  });
  it('encodes Project and child identities for every scoped route without changing legacy routes', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json(project())); const api = new ApiClient('token', transport); const id = 'project/?中文';
    await api.projects(); await api.registerProject({ command_id: 'r', workspace: 'D:\\test', name: 'test' }); await api.openProject(id, { command_id: 'o' }); await api.project(id); await api.instances(id);
    await api.saveInstance(id, 'instance/?', { command_id: 'i', expected_version: '0', label: '实例', runtime: 'claude', model: null });
    await api.selectCoordinator(id, { command_id: 'c', expected_version: '1', instance_id: 'instance/?', executor_ids: ['executor'], mode: 'fine' });
    await api.authorize(id, { command_id: 'a', expected_version: '2', allow_native_config: false, allow_model_calls: false, max_turns: 2 });
    await api.messages(id, '9'); await api.sendMessage(id, { command_id: 'm', expected_version: '3', text: '消息' }); await api.controlProject(id, { command_id: 's', expected_version: '4', action: 'stop' });
    await api.workers(id); await api.workerMessages(id, 'task/?', '10'); await api.answer(id, 'q/?', { command_id: 'q', text: '答复' }); await api.decide(id, 'a/?', { command_id: 'd', decision: 'deny' });
    await api.nativeProfile(id, 'instance/?'); await api.previewNativeProfile(id, 'instance/?', { runtime: 'claude', source: { kind: 'private_login' } });
    await api.saveNativeProfile(id, 'instance/?', { command_id: 'profile', expected_version: '1', selection: { runtime: 'claude', source: { kind: 'private_login' } }, consent: { copy_configuration: false, copy_file_credentials: false } });
    await api.recoverProject(id, { command_id: 'recover', expected_version: '5', session_id: 'lab-session', confirm_process_stopped: true, acknowledge_uncertain_effects: true });
    const scoped = api.forProject(id); expect(await scoped.workspace()).toMatchObject({ project_id: 'project-research', workspace: 'D:\\research' });
    await scoped.tasks('after/?'); await scoped.task('task/?'); await scoped.audit('task/?', '10'); await scoped.sessions('session/?');
    await scoped.create({ command_id: 'create', task_id: 'task/?', requirements }); await scoped.command('task/?', { command_id: 'cmd', expected_version: '9', action: { type: 'resume' } });
    const calls = transport.mock.calls.map(([path]) => String(path)); const base = '/api/v1/projects/project%2F%3F%E4%B8%AD%E6%96%87';
    expect(calls).toContain(`${base}/instances/instance%2F%3F`); expect(transport.mock.calls[5][1]?.method).toBe('PUT');
    expect(calls).toContain(`${base}/questions/q%2F%3F/answer`); expect(calls).toContain(`${base}/approvals/a%2F%3F`);
    expect(calls).toContain(`${base}/task-records/task%2F%3F/commands`); expect(calls).toContain(`${base}/tasks/task%2F%3F/messages?limit=50&after=10`);
    expect(calls).toContain(`${base}/sessions?limit=50&after=session%2F%3F`); expect(calls.some(path => path.startsWith('/api/v1/tasks'))).toBe(false);
    expect(calls).toContain(`${base}/instances/instance%2F%3F/profile/preview`); expect(transport.mock.calls.find(([path, init]) => String(path).endsWith('/profile') && init?.method === 'PUT')?.[1]?.body).toContain('"copy_file_credentials":false');
    const recovery = transport.mock.calls.find(([path]) => String(path).endsWith('/recovery'))!; expect(recovery[0]).toBe(`${base}/recovery`); expect(recovery[1]?.method).toBe('POST'); expect(JSON.parse(String(recovery[1]?.body))).toEqual({ command_id: 'recover', expected_version: '5', session_id: 'lab-session', confirm_process_stopped: true, acknowledge_uncertain_effects: true });
  });
  it('carries exact task revisions, run scopes and session recovery identities on the new write routes', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json(project())); const api = new ApiClient('key', transport); const scoped = api.forProject('p/?');
    await scoped.dispatchTask('task/?', { command_id: 'dispatch', expected_version: '3', revision: 2, instance_id: 'worker', reason: '继续' });
    await scoped.deliverRevision('task/?', { command_id: 'deliver', expected_version: '4', revision: 3, run_id: 'run-2', reason: '新要求沿原运行继续' });
    await scoped.reviewTask('task/?', { command_id: 'review', expected_version: '4', revision: 2, submission_id: 's', outcome: 'needs_evidence', rationale: '缺少依据', assessments: [] });
    await api.sendWorkerMessage('p/?', 'task/?', { command_id: 'message', run_id: 'run-2', text: '补充信息' });
    await api.controlProject('p/?', { command_id: 'stop', expected_version: '5', action: 'stop', scope: { kind: 'run', task_id: 'task/?', run_id: 'run-2' } });
    await api.recoverSession('p/?', { command_id: 'recover', expected_version: '6', session_id: 'session-2', action: 'confirm_ended', process_stopped: true, effects_checked: true, reason: '核对结束' });
    expect(transport.mock.calls.map(([path]) => path)).toEqual(['/api/v1/projects/p%2F%3F/task-records/task%2F%3F/dispatch', '/api/v1/projects/p%2F%3F/task-records/task%2F%3F/revision-delivery', '/api/v1/projects/p%2F%3F/task-records/task%2F%3F/review', '/api/v1/projects/p%2F%3F/tasks/task%2F%3F/messages', '/api/v1/projects/p%2F%3F/control', '/api/v1/projects/p%2F%3F/session-recovery']);
    expect(transport.mock.calls.every(([, init]) => init?.method === 'POST')).toBe(true); expect(JSON.parse(String(transport.mock.calls[4][1]?.body)).scope).toEqual({ kind: 'run', task_id: 'task/?', run_id: 'run-2' });
    expect(JSON.parse(String(transport.mock.calls[1][1]?.body))).toEqual({ command_id: 'deliver', expected_version: '4', revision: 3, run_id: 'run-2', reason: '新要求沿原运行继续' });
  });
  it('reads the Agent catalog once per service and confirms a catalog executable per instance', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json(project())); const api = new ApiClient('key', transport);
    await api.agentRuntimes(); await api.instanceLaunch('p/?', 'lead/?'); await api.saveInstanceLaunch('p/?', 'lead/?', { command_id: 'confirm', expected_version: '2', executable: 'C:\\Agents\\opencode.exe' });
    expect(transport.mock.calls.map(([path, init]) => [path, init?.method])).toEqual([['/api/v1/agent-runtimes', 'GET'], ['/api/v1/projects/p%2F%3F/instances/lead%2F%3F/launch', 'GET'], ['/api/v1/projects/p%2F%3F/instances/lead%2F%3F/launch', 'PUT']]);
    expect(JSON.parse(String(transport.mock.calls[2][1]?.body))).toEqual({ command_id: 'confirm', expected_version: '2', executable: 'C:\\Agents\\opencode.exe' });
  });
  it('reads installation metadata from the service catalog without applying conversation scope or writing', async () => {
    const value = { schema_version: 1, agents: [], diagnostics: [] }; const transport = vi.fn<typeof fetch>().mockResolvedValue(json(value));
    const api = new ApiClient('key', transport).forConversation('research', 'team-one'); expect(await api.agentCatalog()).toEqual(value);
    expect(transport).toHaveBeenCalledWith('/api/v1/agent-config/catalog', expect.objectContaining({ method: 'GET', headers: { Authorization: 'Bearer key' }, cache: 'no-store', credentials: 'omit' }));
    expect(transport.mock.calls[0][1]?.body).toBeUndefined();
  });
});
