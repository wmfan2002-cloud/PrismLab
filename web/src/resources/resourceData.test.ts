import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import type { NativeSkillsReport, ToolEvidenceAttempt } from '../execution/toolEvidenceTypes';
import { error, json, task } from '../test/fixtures';
import { libraryResourceMatches, readNativeResources, resourceMatches, resourcesFromTasks, selectLibraryResource, selectObservedResource } from './resourceData';
import { RESOURCE_SECRET_MASK as MASK, type ResourceView } from './types';

function attempt(overrides: Partial<ToolEvidenceAttempt> = {}): ToolEvidenceAttempt {
  return { attempt_id: 'attempt-one', session_id: 'session-one', runtime: 'codex', runtime_version: '0.1-test', resumed: false,
    projection: { source: 'lab_launch', lab_bridge: 'configured', external_mcp: 'inherited', skills: 'inherited', observed_at_ms: 1 },
    mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [{ name: 'papers', status: 'ready', observed_at_ms: 10 }] },
    skills: null, lab_bridge_first_call: null, ...overrides };
}

function observedTask(id = 'task-one', attempts = [attempt()], runId = 'run-one'): TaskDetail {
  return task({ id, run_count: 1, runs: [{ id: runId, instance_id: 'researcher', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: null, review_closed: false, tool_evidence: { attempts } }] });
}

function skillReport(overrides: Partial<Extract<NativeSkillsReport, { status: 'reported' }>> = {}): NativeSkillsReport {
  return { source: 'pi_get_commands', coverage: 'command_catalog', status: 'reported', entries: [{ name: 'evidence-review', scope: 'project', origin: 'top-level' }], observed_at_ms: 20, truncated: false, ...overrides };
}

const libraryMcp: ResourceView = { resource_id: 'library-papers', version: '9007199254740993', updated_at_ms: 20,
  definition: { kind: 'mcp', name: '论文检索', description: '查询原始文献', transport: 'stdio', command: 'node', url: null, args: [MASK], env: { API_KEY: MASK }, headers: {} } };

describe('native resource observations', () => {
  it('keeps same-named resources distinct across tasks, runs and resumed launch attempts', () => {
    const first = observedTask();
    first.runs.push({ ...first.runs[0], id: 'run-two', tool_evidence: { attempts: [attempt({ attempt_id: 'attempt-two', resumed: true, mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [{ name: 'papers', status: 'failed', observed_at_ms: 30 }] } })] } });
    const second = observedTask('task-two');
    const report = resourcesFromTasks([first, second]);
    expect(report.taskCount).toBe(2); expect(report.notices).toEqual([]);
    expect(report.items.map(item => [item.id, item.taskId, item.runId, item.attemptId, item.state])).toEqual([
      ['task-one/run-two/attempt-two/mcp/papers', 'task-one', 'run-two', 'attempt-two', 'failed'],
      ['task-one/run-one/attempt-one/mcp/papers', 'task-one', 'run-one', 'attempt-one', 'ready'],
      ['task-two/run-one/attempt-one/mcp/papers', 'task-two', 'run-one', 'attempt-one', 'ready'],
    ]);
    expect(report.items[1]).toMatchObject({ runtime: 'codex', runtimeVersion: '0.1-test', taskTitle: first.current_revision.requirements.goal, configured: 'inherited', description: '原生启动报告', scope: null, partial: true });
    expect(first.runs[0].tool_evidence!.attempts[0].mcp!.servers[0].status).toBe('ready');
  });

  it('retains reported MCP states and unknown times without interpreting readiness as complete inventory', () => {
    const servers = (['starting', 'ready', 'failed', 'cancelled'] as const).map((status, index) => ({ name: status, status, observed_at_ms: index === 0 ? null : index }));
    const report = resourcesFromTasks([observedTask('states', [attempt({ projection: null, mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers } })])]);
    expect(report.items.map(item => [item.state, item.observedAt, item.configured, item.partial])).toEqual([
      ['cancelled', 3, 'unknown', true], ['failed', 2, 'unknown', true], ['ready', 1, 'unknown', true], ['starting', null, 'unknown', true],
    ]);
  });

  it('reports native skill listings with their scope and completeness, never as loaded or callable', () => {
    const inherited = attempt({ runtime: 'pi', mcp: null, skills: skillReport({ truncated: true }) });
    const disabled = attempt({ ...inherited, attempt_id: 'attempt-disabled', projection: { ...inherited.projection!, skills: 'disabled' }, skills: skillReport({ observed_at_ms: 25, entries: [{ name: 'temporary-skill', scope: 'temporary', origin: 'package' }] }) });
    const unknown = attempt({ ...inherited, attempt_id: 'attempt-unknown', projection: null, skills: skillReport({ observed_at_ms: null, entries: [{ name: 'unknown-scope', scope: null, origin: null }] }) });
    const report = resourcesFromTasks([observedTask('skills', [inherited, disabled, unknown])]);
    expect(report.items.map(item => [item.name, item.state, item.configured, item.scope, item.partial])).toEqual([
      ['temporary-skill', 'listed', 'disabled', 'temporary', false], ['evidence-review', 'listed', 'inherited', 'project', true], ['unknown-scope', 'listed', 'unknown', null, false],
    ]);
    for (const item of report.items) {
      expect(item.description).toBe('原生命令目录');
      expect(item).not.toHaveProperty('loaded'); expect(item).not.toHaveProperty('callable');
    }
  });

  it.each([
    ['request_failed', '查询失败'], ['invalid_response', '原生回复无效'], ['timeout', '查询超时'], ['transport_unavailable', '运行时连接不可用'], ['process_exited', '进程已退出'],
  ] as const)('keeps a failed Skills report visible without inventing an empty inventory: %s', (reason, label) => {
    const value = observedTask('failed', [attempt({ runtime: 'pi', mcp: null, skills: { source: 'pi_get_commands', coverage: 'command_catalog', status: 'failed', observed_at_ms: null, reason } })]);
    expect(resourcesFromTasks([value])).toEqual({ items: [], notices: [`${value.current_revision.requirements.goal} · pi：Skills ${label}。`], taskCount: 1 });
  });

  it('does not invent resources from configuration projection, bridge use, or absent observations', () => {
    const noReport = attempt({ mcp: null, skills: null, lab_bridge_first_call: { tool: 'lab_submit', turn_id: 'turn-one', observed_at_ms: 2 } });
    const oldRun = observedTask('old'); delete oldRun.runs[0].tool_evidence;
    expect(resourcesFromTasks([task(), oldRun, observedTask('projected', [noReport])])).toEqual({ items: [], notices: [], taskCount: 3 });
    expect(resourcesFromTasks([])).toEqual({ items: [], notices: [], taskCount: 0 });
  });
});

describe('native resource reads', () => {
  it('consumes every page and detail inside the supplied conversation with the existing authentication', async () => {
    const first = observedTask('first/?'); const second = observedTask('second');
    const transport = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ items: [first], next_after: 'page/?二' })).mockResolvedValueOnce(json({ items: [second], next_after: null })).mockResolvedValueOnce(json(first)).mockResolvedValueOnce(json(second));
    const api = new ApiClient('read-token', transport).forConversation('research/?', 'team/?');
    const report = await readNativeResources(api);
    expect(report.taskCount).toBe(2); expect(report.items.map(item => item.taskId)).toEqual(['first/?', 'second']);
    const root = '/api/v1/projects/research%2F%3F/conversations/team%2F%3F/task-records';
    expect(transport.mock.calls.map(([path]) => path)).toEqual([`${root}?limit=50`, `${root}?limit=50&after=page%2F%3F%E4%BA%8C`, `${root}/first%2F%3F`, `${root}/second`]);
    for (const [, init] of transport.mock.calls) expect(init).toMatchObject({ method: 'GET', cache: 'no-store', credentials: 'omit', headers: { Authorization: 'Bearer read-token' } });
  });

  it('reads at most four details at once and starts the next batch after all prior results settle', async () => {
    const api = new ApiClient('token'); const records = Array.from({ length: 6 }, (_, index) => observedTask(`task-${index}`));
    vi.spyOn(api, 'tasks').mockResolvedValue({ items: records, next_after: null });
    const releases = new Map<string, (value: TaskDetail) => void>();
    const details = vi.spyOn(api, 'task').mockImplementation(id => new Promise(resolve => { releases.set(id, resolve); }));
    const pending = readNativeResources(api);
    await vi.waitFor(() => expect(details).toHaveBeenCalledTimes(4));
    for (const value of records.slice(0, 3)) releases.get(value.id)!(value);
    await Promise.resolve(); expect(details).toHaveBeenCalledTimes(4);
    releases.get(records[3].id)!(records[3]);
    await vi.waitFor(() => expect(details).toHaveBeenCalledTimes(6));
    for (const value of records.slice(4)) releases.get(value.id)!(value);
    expect((await pending).taskCount).toBe(6);
  });

  it('returns successful task observations with an explicit partial-read notice', async () => {
    const api = new ApiClient('token'); const good = observedTask('good'); const failed = observedTask('failed'); const offline = observedTask('offline');
    vi.spyOn(api, 'tasks').mockResolvedValue({ items: [good, failed, offline], next_after: null });
    vi.spyOn(api, 'task').mockResolvedValueOnce(good).mockRejectedValueOnce(new ApiError('not_found', '已移除', 404)).mockRejectedValueOnce(new TypeError('offline'));
    const report = await readNativeResources(api);
    expect(report.taskCount).toBe(1); expect(report.items.map(item => item.taskId)).toEqual(['good']);
    expect(report.notices).toEqual(['2 项任务的工具记录未能读取，当前显示已取得的记录。']);
  });

  it.each([401, 403])('propagates detail authentication failure %s and does not read another batch', async status => {
    const api = new ApiClient('token'); const records = Array.from({ length: 5 }, (_, index) => task({ id: `task-${index}` }));
    const failure = new ApiError('unauthorized', '请重新连接', status);
    vi.spyOn(api, 'tasks').mockResolvedValue({ items: records, next_after: null });
    const details = vi.spyOn(api, 'task').mockResolvedValue(records[0]).mockRejectedValueOnce(failure);
    await expect(readNativeResources(api)).rejects.toBe(failure);
    expect(details).toHaveBeenCalledTimes(4);
  });

  it.each([401, 403, 503])('propagates page failures instead of presenting incomplete pagination as a complete report: %s', async status => {
    const transport = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ items: [task()], next_after: 'second-page' })).mockResolvedValueOnce(error('page_unavailable', status));
    await expect(readNativeResources(new ApiClient('token', transport))).rejects.toMatchObject({ status, code: 'page_unavailable' });
    expect(transport).toHaveBeenCalledTimes(2);
  });

  it('rejects repeated pagination cursors before reading any task details', async () => {
    const api = new ApiClient('token');
    const pages = vi.spyOn(api, 'tasks').mockResolvedValue({ items: [task()], next_after: 'same-cursor' });
    const details = vi.spyOn(api, 'task');
    await expect(readNativeResources(api)).rejects.toThrow('invalid task pagination');
    expect(pages).toHaveBeenCalledTimes(2); expect(details).not.toHaveBeenCalled();
  });

  it('stops before the next page or detail batch when the requesting view is cancelled', async () => {
    const api = new ApiClient('token'); const pages = vi.spyOn(api, 'tasks').mockResolvedValue({ items: [task()], next_after: 'second-page' }); const details = vi.spyOn(api, 'task');
    await expect(readNativeResources(api, () => true)).resolves.toEqual({ items: [], notices: [], taskCount: 0 });
    expect(pages).not.toHaveBeenCalled();
    const duringPagination = vi.fn<() => boolean>().mockReturnValueOnce(false).mockReturnValue(true);
    await expect(readNativeResources(api, duringPagination)).resolves.toEqual({ items: [], notices: [], taskCount: 0 });
    expect(pages).toHaveBeenCalledTimes(1); expect(details).not.toHaveBeenCalled();
    pages.mockResolvedValue({ items: [task()], next_after: null });
    const beforeDetails = vi.fn<() => boolean>().mockReturnValueOnce(false).mockReturnValue(true);
    await expect(readNativeResources(api, beforeDetails)).resolves.toEqual({ items: [], notices: [], taskCount: 0 });
    expect(details).not.toHaveBeenCalled();
  });
});

describe('resource selection and search', () => {
  it('searches every readable field while excluding MCP private fields', () => {
    const prompt: ResourceView = { resource_id: 'review', version: '1', updated_at_ms: 1, definition: { kind: 'prompt', name: 'Review', description: '文献用途', body: `${'说明'.repeat(200)}保留原始引文` } };
    expect(libraryResourceMatches(prompt, 'review 文献 原始引文')).toBe(true);
    expect(libraryResourceMatches(libraryMcp, '论文 node')).toBe(true);
    expect(libraryResourceMatches(libraryMcp, 'API_KEY')).toBe(false);
    expect(libraryResourceMatches(libraryMcp, MASK)).toBe(false);
    const httpMcp: ResourceView = { ...libraryMcp, definition: { ...libraryMcp.definition, kind: 'mcp', name: 'remote', description: '文献', command: null, url: 'https://docs.example/mcp', transport: 'http', args: [], env: {}, headers: {} } };
    expect(libraryResourceMatches(httpMcp, 'remote docs.example')).toBe(true);
  });
  it('copies the exact prompt body into a draft without adding a tool reference', () => {
    const prompt: ResourceView = { resource_id: 'review', version: '2', updated_at_ms: 1, definition: { kind: 'prompt', name: '审查证据', description: '', body: '  保留引文\n\n列出局限。\n' } };
    expect(selectLibraryResource(prompt)).toEqual({ kind: 'prompt', id: 'review', title: '审查证据', text: '  保留引文\n\n列出局限。\n' });
  });

  it('references the exact saved MCP version without exporting private configuration or claiming it is loaded', () => {
    const selection = selectLibraryResource(libraryMcp);
    expect(selection).toMatchObject({ kind: 'mcp', id: 'library-papers', title: '论文检索', reference: { source: 'library', kind: 'mcp', name: '论文检索', resource_id: 'library-papers', version: '9007199254740993' } });
    expect(selection).not.toHaveProperty('text');
    expect(JSON.stringify(selection)).not.toContain(MASK); expect(JSON.stringify(selection)).not.toContain('API_KEY');
  });

  it.each(['mcp', 'skill'] as const)('keeps the original %s attempt in a proposal without adding generated draft text', kind => {
    const observed = resourcesFromTasks([observedTask('original-task', [attempt({ runtime: 'pi', skills: skillReport() })], 'original-run')]).items.find(item => item.kind === kind)!;
    const selection = selectObservedResource(observed, 'research', 'conversation-one');
    expect(selection.reference).toEqual({ source: 'native_observation', kind, name: observed.name, project_id: 'research', conversation_id: 'conversation-one', task_id: 'original-task', run_id: 'original-run', attempt_id: 'attempt-one', runtime: 'pi' });
    expect(selection).not.toHaveProperty('text');
    expect(selectObservedResource(observed, 'research').reference?.conversation_id).toBeUndefined();
  });

  it('matches every search term across name and description, ignoring case and surrounding whitespace', () => {
    expect(resourceMatches('Paper Search', '查询原始文献', ' SEARCH  文献 ')).toBe(true);
    expect(resourceMatches('Paper Search', '查询原始文献', 'SEARCH 图像')).toBe(false);
    expect(resourceMatches('Paper Search', '', ' \n ')).toBe(true);
  });
});
