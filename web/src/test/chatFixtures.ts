import { vi } from 'vitest';
import type { AgentInstance, CatalogLaunchView, Message, ProjectSnapshot, RuntimeCatalog, RuntimeOption, WorkerCard } from '../chat/types';
import type { ActivitySummary, FeedMessage, FeedResponse, RunActivity, TurnView } from '../chat/feed/types';
import { error, json, task } from './fixtures';

export function project(overrides: Partial<ProjectSnapshot> = {}): ProjectSnapshot {
  return { project_id: 'project-research', name: '研究项目', workspace: 'D:\\research', open: true, status: 'idle', version: '1', coordinator: null, executor_ids: [], mode: 'fine', authorization: { native_config: false, model_calls: false, max_turns: 0, used_turns: 0 }, available_actions: ['select_coordinator', 'authorize'], recovery: null, coordinator_lock_reason: null, pending_questions: [], pending_approvals: [], stoppable_scopes: [], recovery_items: [], question_history: [], ...overrides };
}
export const instances: AgentInstance[] = [
  { instance_id: 'codex-one', version: '1', label: '分析实例', runtime: 'codex', model: null, roles: ['coordinator', 'executor'], availability: 'requires_authorization', detail: '等待配置授权' },
  { instance_id: 'claude-one', version: '1', label: '审查实例', runtime: 'claude', model: null, roles: ['coordinator', 'executor'], availability: 'requires_authorization', detail: '等待配置授权' },
];
function capability(key: string, label: string, status: 'supported' | 'unsupported' | 'unknown', versions: string[] = [], version_verified: boolean | null = null, verified = false) { return { key, label, status, verified, versions, version_verified }; }
/** Catalog listing shape of GET /api/v1/agent-runtimes: two dedicated runtimes, detected ACP and pi-rpc Agents, one blocked. */
export function runtimeOption(overrides: Partial<RuntimeOption> & Pick<RuntimeOption, 'runtime' | 'display_name'>): RuntimeOption {
  return { custom: false, driver: 'acp', integration_status: 'experimental',
    launch: { state: 'launchable', verified: false, code: null, reason: '可由通用 ACP 驱动启动；未实测，待 R4 真实验证。' },
    detection: { status: 'found', count: 1, version: null, version_source: null, code: null, reason: null },
    modes: { automatic: true, fine: false, summary_only: false, reason: 'ACP Agent 首版只支持自动模式。执行前审批覆盖未实测，精细模式阻断，不降级为自动执行。' },
    roles: ['coordinator', 'executor'], model_arguments: false, exact_resume: true,
    capabilities: [capability('coordinator', '主控', 'unknown'), capability('exact_resume', '精确恢复', 'supported', ['1.19.3'], false, true), capability('pre_execution_approval', '执行前审批', 'unknown')],
    notices: [], ...overrides };
}
/** Service texts for the pi-rpc entries: Pi runs in Automatic only; Step Code stays blocked (help-only evidence). */
export const PI_MODES = 'pi-rpc Agent 首版只支持自动模式。Pi RPC 没有普通的执行前审批入口，精细模式因此阻断，不降级为自动执行。原生 ask_user_question 的无超时选择、输入请求等待真实答复，不属于自动审批；其他扩展对话仍受适配范围限制。argv 虽可传 --no-tools --no-mcp，但禁用全部工具的实际效果未实测，纯总结同样阻断。';
export const STEP_BLOCKED = '此 Agent 走 pi-rpc 驱动，但目录没有它的扩展接口与 MCP 配置位置的源码证据（Step Code 目前只有 CLI 帮助）：Lab 无法确认私有扩展会被加载并注册 prismlab 桥，也无法检测同名服务冲突，暂不可启动。';
export const runtimeCatalog: RuntimeCatalog = { diagnostics: [], items: [
  runtimeOption({ runtime: 'claude', display_name: 'Claude Code', driver: 'claude_stream_json', integration_status: 'integrated', launch: { state: 'dedicated', verified: true, code: null, reason: '由 Claude Code / Codex 专用适配器启动。' }, modes: { automatic: true, fine: true, summary_only: true, reason: 'Claude 受限模式需实际探测版本。' }, model_arguments: true, capabilities: [capability('coordinator', '主控', 'supported')] }),
  runtimeOption({ runtime: 'codex', display_name: 'Codex CLI', driver: 'codex_app_server', integration_status: 'integrated', launch: { state: 'dedicated', verified: true, code: null, reason: '由 Claude Code / Codex 专用适配器启动。' }, model_arguments: true }),
  runtimeOption({ runtime: 'opencode', display_name: 'OpenCode', detection: { status: 'found', count: 1, version: '1.20.0', version_source: 'package_metadata', code: null, reason: null } }),
  runtimeOption({ runtime: 'pi', display_name: 'Pi', driver: 'pi_rpc', model_arguments: true, detection: { status: 'found', count: 1, version: '1.3.0', version_source: 'package_metadata', code: null, reason: null },
    launch: { state: 'launchable', verified: false, code: null, reason: '可由 Lab 驱动启动（实验性）；未实测，待 R4 真实验证。' },
    modes: { automatic: true, fine: false, summary_only: false, reason: PI_MODES } }),
  runtimeOption({ runtime: 'stepcode', display_name: 'Step Code', driver: 'pi_rpc', integration_status: 'not_integrated', launch: { state: 'blocked', verified: false, code: 'catalog_pi_extension_unverified', reason: STEP_BLOCKED }, roles: [], exact_resume: false, modes: { automatic: false, fine: false, summary_only: false, reason: STEP_BLOCKED } }),
  runtimeOption({ runtime: 'tools-less', display_name: 'Tools-less ACP', custom: true, roles: ['executor'], exact_resume: false, detection: { status: 'missing', count: 0, version: null, version_source: null, code: 'catalog_executable_missing', reason: '未在 PATH 与目录声明的位置找到此 Agent 的可执行文件。' } }),
] };
/** GET …/instances/{id}/launch for a catalog instance of `option`, with one discovered `.exe` entry. */
export function catalogLaunchView(instance: AgentInstance, option: RuntimeOption, confirmed: boolean): CatalogLaunchView {
  const executable = `C:\\Agents\\${option.runtime}.exe`; const pi = option.driver === 'pi_rpc';
  return { runtime: option.runtime, display_name: option.display_name, custom: option.custom, launch: option.launch,
    executables: option.detection.status === 'found' ? [{ executable, node_executable: null, discovered_path: executable, package_version: option.detection.version, authorized: confirmed }] : [],
    detection: option.detection.status === 'found' ? null : { code: option.detection.code ?? 'catalog_executable_missing', reason: option.detection.reason ?? '未找到可执行文件。' },
    authorization: confirmed ? { executable, node_executable: null, current: true } : null,
    command: pi ? ['{exe}', '--mode', 'rpc', '--session-id', '{session_id}'] : ['{exe}', 'acp'], model_args: option.model_arguments ? ['--model', '{model}'] : [], model: instance.model,
    resume: option.exact_resume ? (pi ? 'session_id_arg' : 'acp_load') : 'none', lab_tools: option.roles.includes('coordinator') ? (pi ? 'pi_extension' : 'acp_session_mcp') : 'none', exact_resume: option.exact_resume,
    capabilities: option.modes, availability: instance.availability, detail: instance.detail, notes: ['不经 shell 启动，也不运行 .cmd/.ps1 垫片；npm 安装通过 Node 直接运行包入口。'] };
}
export const worker: WorkerCard = { task_id: 'task-one', run_id: 'run-one', instance_id: 'codex-one', label: '分析实例', goal: '比较方法', revision: 1, status: 'running', delivered: true, started: true, exit: null, submitted: false, summary: null, artifacts: [], checks: [], pending_question: null, current_revision: 1, current_goal: '比较方法', task_version: '1', control: 'active', submission_id: null, submission_revision: null, remaining_work: [] };
export function chatBackend(initial = project()) {
  const state = { project: initial, projects: [initial], instances: structuredClone(instances), messages: [] as Message[], workers: [] as WorkerCard[], taskMessages: [] as Message[], restarts: [] as unknown[], confirmedLaunches: [] as string[], unauthorized: false, failProject: false, conflictNext: false, failNextMessage: false, denyNextMessage: false, after: null as string | null, moreMessages: [] as Message[],
    // GET /feed (API.md §3) is served from `messages` (main) / `taskMessages` (scope=run) plus these structured records.
    // A message's `rev` defaults to its `sequence`; `history` answers `before` requests (default: nothing earlier).
    feed: { rev: '0', turns: [] as TurnView[], activities: [] as ActivitySummary[], runs: [] as RunActivity[], history_before: null as string | null, history: null as FeedResponse | null } };
  function feedFor(url: URL): FeedResponse {
    const params = url.searchParams; const main = params.get('scope') !== 'run'; const task = params.get('task'); const run = params.get('run'); const since = params.get('since');
    const bound = <T extends { task_id: string | null; run_id: string | null }>(items: T[]) => main ? items : items.filter(item => item.task_id === task && item.run_id === run);
    const messages: FeedMessage[] = (main ? state.messages : state.taskMessages.filter(item => item.task_id === task && (!item.run_id || item.run_id === run))).map(item => ({ observed_at_ms: null, ...item, rev: (item as Partial<FeedMessage>).rev ?? item.sequence }));
    const turns = bound(state.feed.turns); const activities = bound(state.feed.activities);
    const rev = String([...messages, ...turns, ...activities].reduce((max, item) => BigInt(item.rev) > max ? BigInt(item.rev) : max, BigInt(state.feed.rev)));
    if (params.has('before')) return { messages: [], activities: [], turns: [], runs: [], history_before: null, ...state.feed.history, rev, more: false };
    const newer = <T extends { rev: string }>(items: T[]) => since ? items.filter(item => BigInt(item.rev) > BigInt(since)) : items;
    return { rev, more: false, messages: newer(messages), activities: newer(activities), turns: newer(turns), runs: main ? state.feed.runs : [], ...(since ? {} : { history_before: state.feed.history_before }) };
  }
  function increment() { state.project = { ...state.project, version: String(BigInt(state.project.version) + 1n) }; return state.project; }
  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const path = String(input); const url = new URL(path, 'http://localhost'); const method = init?.method ?? 'GET';
    if (state.unauthorized) return error('authentication_required', 401);
    if (url.pathname === '/api/v1/projects' && method === 'GET') return json({ items: state.projects });
    if (url.pathname === '/api/v1/projects' && method === 'POST') { const body = JSON.parse(String(init!.body)); const next = project({ project_id: 'new-project', workspace: body.workspace, name: body.name }); state.projects.push(next); return json(next); }
    if (url.pathname.endsWith('/open')) { const id = decodeURIComponent(url.pathname.split('/').at(-2)!); state.project = state.projects.find(item => item.project_id === id)!; return json(state.project); }
    if (method !== 'GET' && !url.pathname.endsWith('/coordinator/preview') && state.conflictNext) { state.conflictNext = false; increment(); return error('version_conflict', 409); }
    if (url.pathname === '/api/v1/agent-runtimes' && method === 'GET') return json(runtimeCatalog);
    if (url.pathname.endsWith('/instances') && method === 'GET') return json({ items: state.instances });
    const catalogInstance = () => { const id = decodeURIComponent(url.pathname.split('/').at(-2)!); const instance = state.instances.find(item => item.instance_id === id); const option = runtimeCatalog.items.find(item => item.runtime === instance?.runtime); return instance && option && option.driver === 'acp' ? { id, instance, option } : null; };
    if (url.pathname.endsWith('/launch') && method === 'GET') { const found = catalogInstance(); return found ? json(catalogLaunchView(found.instance, found.option, state.confirmedLaunches.includes(found.id))) : error('invalid_request', 400); }
    if (url.pathname.endsWith('/launch') && method === 'PUT') { const found = catalogInstance(); if (!found) return error('invalid_request', 400); state.confirmedLaunches.push(found.id); const next = { ...found.instance, version: String(Number(found.instance.version) + 1), availability: 'available' as const, detail: '可执行文件已确认；此 Agent 未实测（待 R4）。' }; state.instances = state.instances.map(item => item.instance_id === found.id ? next : item); return json(next); }
    if (url.pathname.endsWith('/profile') && method === 'GET' && catalogInstance()) { const found = catalogInstance()!; return json({ configured: state.confirmedLaunches.includes(found.id), selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: found.option.modes, kind: 'catalog' }); }
    if (url.pathname.endsWith('/profile') && method === 'GET') return json({ configured: false, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: { source_root: 'D:\\native', global_config_file: null }, capabilities: { automatic: true, fine: false, summary_only: false, reason: '当前实例未实现精细模式执行前阻断' } });
    if (url.pathname.endsWith('/restart') && method === 'POST') { const body = JSON.parse(String(init!.body)); state.restarts.push(body); const restart = { command_id: body.command_id, when: body.when, state: body.when === 'later' ? 'deferred' : 'restarting', reason: null, target_revision: body.target_revision, session_id: 'session-main', old_attempt_id: 'attempt-old', new_attempt_id: null, replacement_session_id: null, native_session_id: null }; return json({ ...increment(), restart }); }
    if (url.pathname.includes('/instances/') && method === 'PUT') { const body = JSON.parse(String(init!.body)); const id = decodeURIComponent(url.pathname.split('/').at(-1)!); const existing = state.instances.find(item => item.instance_id === id); const option = runtimeCatalog.items.find(item => item.runtime === body.runtime && item.driver === 'acp'); const next: AgentInstance = { ...(existing ?? { roles: option ? option.roles : ['coordinator', 'executor'], availability: 'requires_authorization', detail: null, ...(option ? { runtime_label: option.display_name } : {}) }), instance_id: id, version: String(Number(body.expected_version) + 1), label: body.label, runtime: body.runtime, model: body.model } as AgentInstance; state.instances = existing ? state.instances.map(item => item.instance_id === id ? next : item) : [...state.instances, next]; return json(next); }
    if (url.pathname.endsWith('/coordinator/preview')) { const body = JSON.parse(String(init!.body)); const identity = (id: string | null) => { const instance = state.instances.find(item => item.instance_id === id); return instance ? { instance_id: instance.instance_id, label: instance.label, version: instance.version } : null; }; return json({ project_id: state.project.project_id, version: state.project.version, from: identity(state.project.coordinator?.instance_id ?? null), to: identity(body.instance_id), executor_ids: body.executor_ids, mode: body.mode, requires_handoff: !!state.project.coordinator && state.project.coordinator.instance_id !== body.instance_id, blockers: [], tasks: [], summary: '仅保存协作选择，不启动 Agent。' }); }
    if (url.pathname.endsWith('/coordinator')) { const body = JSON.parse(String(init!.body)); state.project = { ...state.project, coordinator: body.instance_id ? { instance_id: body.instance_id, session_id: null } : null, executor_ids: body.executor_ids, mode: body.mode }; return json(increment()); }
    if (url.pathname.endsWith('/authorize')) { const body = JSON.parse(String(init!.body)); state.project = { ...state.project, authorization: { ...state.project.authorization, native_config: body.allow_native_config, model_calls: body.allow_model_calls, max_turns: body.max_turns, ...(body.reported_budget === undefined ? {} : { reported_budget: { ...(state.project.authorization.reported_budget ?? { tokens: null, cost_usd: null }), ...body.reported_budget } }) }, available_actions: ['select_coordinator', 'authorize', 'send', 'pause'] }; state.instances = state.instances.map(instance => ({ ...instance, availability: 'available' })); return json(increment()); }
    if (url.pathname.endsWith('/feed') && method === 'GET') return json(feedFor(url));
    if (url.pathname.endsWith('/messages') && url.pathname.includes('/tasks/')) return json({ items: state.taskMessages, next_after: null });
    if (url.pathname.endsWith('/messages') && method === 'GET') return json({ items: url.searchParams.has('after') ? state.moreMessages : state.messages, next_after: url.searchParams.has('after') ? null : state.after });
    if (url.pathname.endsWith('/messages') && method === 'POST') {
      if (state.failNextMessage) { state.failNextMessage = false; throw new TypeError('network'); }
      if (state.denyNextMessage) { state.denyNextMessage = false; return error('forbidden', 403); }
      const body = JSON.parse(String(init!.body)); state.messages.push({ id: body.command_id, sequence: String(state.messages.reduce((max, item) => Math.max(max, Number(item.sequence)), 0) + 1), author: 'user', instance_id: null, task_id: null, run_id: null, kind: 'text', text: body.text, delivery: 'queued', delivery_applicable: true, recipient: null, turn_id: null }); state.project.available_actions = ['authorize', 'send', 'pause', 'stop']; state.project.stoppable_scopes = [{ kind: 'coordinator' }]; return json(increment());
    }
    if (url.pathname.endsWith('/control')) { const body = JSON.parse(String(init!.body)); if (body.action === 'pause') { state.project.status = 'paused'; state.project.available_actions = ['resume', 'stop', 'authorize']; } else if (body.action === 'resume') { state.project.status = 'idle'; state.project.available_actions = ['send', 'pause', 'authorize']; } return json(increment()); }
    if (url.pathname.endsWith('/coordinator-wakeup')) { const body = JSON.parse(String(init!.body)); if (body.action === 'set_mode') { state.project = { ...state.project, coordinator_wakeup_mode: body.mode, ...(body.mode === 'auto' ? { pending_coordinator_wakeup: null } : {}) }; } else if (body.action === 'send' || body.action === 'dismiss') { state.project = { ...state.project, pending_coordinator_wakeup: null }; } return json(increment()); }
    if (url.pathname.endsWith('/recovery')) { state.project = { ...state.project, recovery: null, status: 'idle', available_actions: ['send', 'pause', 'authorize'] }; return json(increment()); }
    if (url.pathname.includes('/questions/') && url.pathname.endsWith('/answer')) { const body = JSON.parse(String(init!.body)); state.project.pending_questions = state.project.pending_questions.map(question => ({ ...question, answer: body.text })); return json(increment()); }
    if (url.pathname.includes('/approvals/')) { state.project.pending_approvals = []; return json(increment()); }
    if (url.pathname.endsWith('/tasks')) return json({ items: state.workers });
    if (url.pathname.endsWith('/plans') && method === 'GET') return json({ items: [] });
    if (/\/task-records\/[^/]+$/.test(url.pathname)) return json(task({ id: decodeURIComponent(url.pathname.split('/').at(-1)!) }));
    if (url.pathname.endsWith('/task-records')) return json({ items: [], next_after: null });
    if (url.pathname.endsWith('/sessions')) return json({ items: [], next_after: null });
    if (url.pathname === `/api/v1/projects/${encodeURIComponent(state.project.project_id)}`) { if (state.failProject) throw new TypeError('offline'); return json(state.project); }
    return error('not_found', 404);
  });
  vi.stubGlobal('fetch', transport); return { state, transport };
}
