import type { AgentInstance, WorkerCard } from '../chat/types';
import type { ActivityDetail, ActivityDetailText, ActivitySummary, FeedMessage, FeedResponse, RunActivity, TurnView } from '../chat/feed/types';
import { summaryReport } from './summaryFixtures';

// Synthetic shapes for the phase-1 feed contract (API.md). The backend does not exist yet; values are realistic but
// invented. Coordinator: Codex `codex-one` (分析实例). Executor: Claude Code `claude-one` (审查实例).
export const feedInstances: AgentInstance[] = [
  { instance_id: 'codex-one', version: '1', label: '分析实例', runtime: 'codex', model: 'gpt-5-codex', roles: ['coordinator', 'executor'], availability: 'available', detail: null },
  { instance_id: 'claude-one', version: '1', label: '审查实例', runtime: 'claude', model: null, roles: ['coordinator', 'executor'], availability: 'available', detail: null },
];
export const T0 = 1792500000000;

export function feedMessage(overrides: Partial<FeedMessage> = {}): FeedMessage {
  return { id: 'message-one', sequence: '1', rev: '1', observed_at_ms: T0, author: 'coordinator', instance_id: 'codex-one', task_id: null, run_id: null, kind: 'text', text: '主控正文', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: 'turn-c1', ...overrides };
}
export function turnView(overrides: Partial<TurnView> = {}): TurnView {
  return { id: 'turn-c1', rev: '1', order: '1', role: 'coordinator', instance_id: 'codex-one', task_id: null, run_id: null, revision: null, state: 'completed', summary_only: false, started_at_ms: T0, ended_at_ms: T0 + 42000, usage: null, error: null, ...overrides };
}
export function activity(overrides: Partial<ActivitySummary> = {}): ActivitySummary {
  return {
    id: 'act:turn-c1:item-1', rev: '1', order: '1', turn_id: 'turn-c1', instance_id: 'codex-one', role: 'coordinator', task_id: null, run_id: null, revision: null,
    kind: 'read', tool_name: 'read_file', summary: 'crates/prismlab-web/src/projects.rs', status: 'completed',
    input: [{ label: '路径', value: 'crates/prismlab-web/src/projects.rs', hidden: false }], output_preview: null,
    exit_code: null, cwd: null, duration: null, started_at_ms: T0 + 1000, ended_at_ms: T0 + 1200, files: [], plan: null, approval_id: null,
    flags: { private_file: false, unsupported_shape: false, hidden_fields: 0 }, ...overrides,
  };
}
export function feedResponse(overrides: Partial<FeedResponse> = {}): FeedResponse {
  return { rev: '1', more: false, messages: [], activities: [], turns: [], runs: [], ...overrides };
}
export function detailOf(summary: ActivitySummary, overrides: Partial<ActivityDetail> = {}): ActivityDetail {
  const { output_preview: preview, ...rest } = summary;
  return { ...rest, output: preview ? { head: preview.text, tail: '', total_bytes: preview.total_bytes, omitted_bytes: 0, truncated: false } : null, details: [], ...overrides };
}

const failingLines = Array.from({ length: 160 }, (_, index) => `test feed_http::case_${String(index).padStart(3, '0')} ... ${index === 151 ? 'FAILED' : 'ok'}`);
export const longFailureTail = [...failingLines.slice(-40), '', 'failures:', '    feed_http::limit_bounds', '', 'test result: FAILED. 159 passed; 1 failed; 0 ignored', 'error: test failed, to rerun pass `-p prismlab-web --test feed_http`'].join('\n');

// --- Main conversation (scope=main) -----------------------------------------------------------------------------
export const legacyToolMessage = feedMessage({ id: 'legacy-tool', sequence: '900', rev: '900', observed_at_ms: null, kind: 'tool', turn_id: 'turn-legacy', text: '工具结束：读取文件\n参数：path：README.md\n输出：# PrismLab' });
export const userAsk = feedMessage({ id: 'user-1', sequence: '1000', rev: '1000', author: 'user', instance_id: null, text: '请检查 web 测试为什么失败，并安排一个执行者复核检索实验。', delivery: 'processed', delivery_applicable: true, turn_id: 'turn-c1' });
export const finishedTurn = turnView({ id: 'turn-c1', rev: '1030', order: '1001', state: 'completed', started_at_ms: T0, ended_at_ms: T0 + 42000, usage: { source: 'upstream', scope: 'turn_total', input_includes_cache: false, input_tokens: 12000, output_tokens: 900, cost_usd: null } });
const c1 = (id: string, order: string, overrides: Partial<ActivitySummary>) => activity({ id: `act:turn-c1:${id}`, rev: order, order, turn_id: 'turn-c1', ...overrides });
export const readProjects = c1('read-1', '1003', {});
export const readStore = c1('read-2', '1004', { summary: 'crates/prismlab-collaboration/src/store.rs', input: [{ label: '路径', value: 'crates/prismlab-collaboration/src/store.rs', hidden: false }] });
export const searchTick = c1('search-1', '1005', { kind: 'search', tool_name: 'grep', summary: 'fn tick', input: [{ label: '模式', value: 'fn tick', hidden: false }, { label: '范围', value: 'crates/', hidden: false }], output_preview: { text: 'crates/prismlab-web/src/projects.rs:90:    fn tick(&mut self) {', total_bytes: 64, truncated: false } });
export const commandOk = c1('cmd-fmt', '1006', { kind: 'command', tool_name: 'shell', summary: 'cargo fmt --check', input: [{ label: '命令', value: 'cargo fmt --check', hidden: false }], cwd: 'D:/work/demo', exit_code: 0, duration: { ms: 1200, source: 'native' } });
export const commandFailed = c1('cmd-test', '1007', {
  kind: 'command', tool_name: 'shell', summary: 'cargo test -p prismlab-web', status: 'failed', input: [{ label: '命令', value: 'cargo test -p prismlab-web', hidden: false }],
  output_preview: { text: longFailureTail, total_bytes: 52311, truncated: true }, exit_code: 101, cwd: 'D:/work/demo', duration: { ms: 8213, source: 'native' }, started_at_ms: T0 + 3000, ended_at_ms: T0 + 11213,
});
export const textBeforeEdit = feedMessage({ id: 'c1-text-2', sequence: '1008', rev: '1008', text: '测试失败在 `feed_http::limit_bounds`，我修改了两处文件：' });
export const fileChange = c1('patch-1', '1009', {
  kind: 'file_change', tool_name: 'apply_patch', summary: '2 个文件', input: [],
  files: [
    { path: 'crates/prismlab-web/src/feed.rs', hidden: false, change: 'modified', additions: 12, deletions: 3, detail_id: 'd1' },
    { path: '.env', hidden: true, change: 'modified', additions: null, deletions: null, detail_id: null },
  ],
  flags: { private_file: true, unsupported_shape: false, hidden_fields: 0 },
});
export const mcpCall = c1('mcp-1', '1010', { kind: 'mcp', tool_name: 'mcp__github__search_issues', summary: 'github · search_issues', input: [{ label: 'query', value: null, hidden: true }, { label: 'repo', value: null, hidden: true }], flags: { private_file: false, unsupported_shape: false, hidden_fields: 2 } });
export const labDispatch = c1('lab-1', '1011', { kind: 'lab_tool', tool_name: 'mcp__prismlab__lab_dispatch', summary: '复核检索实验的失败用例', input: [{ label: '目标', value: '复核检索实验的失败用例', hidden: false }, { label: '执行者', value: '审查实例', hidden: false }], output_preview: { text: '{"state":"awaiting_approval"}', total_bytes: 29, truncated: false } });
export const dispatchProjection = feedMessage({ id: 'dispatch-1', sequence: '1012', rev: '1012', task_id: 'task-one', run_id: 'run-one', text: '{"task":"task-one","run":"run-one","revision":1}', display_text: '已派发任务（修订 1）\n复核检索实验的失败用例' });
export const lintUnresolved = c1('cmd-lint', '1013', { kind: 'command', tool_name: 'shell', summary: 'npm run lint', status: 'unresolved', input: [{ label: '命令', value: 'npm run lint', hidden: false }], ended_at_ms: null });
export const finalText = feedMessage({ id: 'c1-text-3', sequence: '1014', rev: '1029', text: '已派发执行者复核；lint 结果未收到，需要时我会重跑。' });
export const openingText = feedMessage({ id: 'c1-text-1', sequence: '1002', rev: '1002', text: '我先看一下项目结构和失败的测试。' });

export const summaryTurn = turnView({ id: 'turn-summary', rev: '1052', order: '1050', summary_only: true, state: 'completed', started_at_ms: T0 + 50000, ended_at_ms: T0 + 55000 });
/** The server must not send streamed text for a SummaryOnly turn; it is included to prove the client also drops it. */
export const summaryLeak = feedMessage({ id: 'summary-leak', sequence: '1051', rev: '1051', turn_id: 'turn-summary', text: '{"protocol":"prismlab.summary.v1","summary":"streamed-summary-text"}' });
export const summaryOnlyReport = summaryReport({ turn_id: 'turn-summary', sequence: '1051', coordinator_id: 'codex-one', summary: '已核对执行者提交，采用数据集 A。' });

export const userFollowUp = feedMessage({ id: 'user-2', sequence: '1100', rev: '1100', author: 'user', instance_id: null, text: '顺便看看 diff 是否完整。', delivery: 'accepted', delivery_applicable: true, turn_id: 'turn-c2' });
export const runningTurn = turnView({ id: 'turn-c2', rev: '1106', order: '1101', state: 'running', started_at_ms: T0 + 60000, ended_at_ms: null });
export const streamingText = feedMessage({ id: 'c2-text-1', sequence: '1102', rev: '1105', turn_id: 'turn-c2', text: '正在检查差异，先看构建输出' });
export const outputOnly = activity({ id: 'act:turn-c2:tail', rev: '1103', order: '1103', turn_id: 'turn-c2', kind: 'command', tool_name: 'shell', summary: 'tail -n 20 build.log', status: 'output_only', input: [], output_preview: { text: 'Compiling prismlab-web v0.1.0', total_bytes: 29, truncated: false }, started_at_ms: null, ended_at_ms: null });
export const liveCommand = activity({ id: 'act:turn-c2:build', rev: '1106', order: '1104', turn_id: 'turn-c2', kind: 'command', tool_name: 'shell', summary: 'cargo build -p prismlab-web', status: 'started', input: [{ label: '命令', value: 'cargo build -p prismlab-web', hidden: false }], output_preview: { text: '   Compiling prismlab-host v0.1.0\n   Compiling prismlab-web v0.1.0', total_bytes: 66, truncated: false }, cwd: 'D:/work/demo', started_at_ms: T0 + 61000, ended_at_ms: null });

export const executorLatest = activity({ id: 'act:turn-e1:pytest', rev: '2004', order: '2004', turn_id: 'turn-e1', instance_id: 'claude-one', role: 'executor', task_id: 'task-one', run_id: 'run-one', revision: 1, kind: 'command', tool_name: 'Bash', summary: 'pytest tests/test_retrieval.py -k recall', status: 'started', input: [{ label: '命令', value: 'pytest tests/test_retrieval.py -k recall', hidden: false }], started_at_ms: T0 + 70000, ended_at_ms: null });
export const runActivity: RunActivity = { task_id: 'task-one', run_id: 'run-one', instance_id: 'claude-one', turn_state: 'running', latest_activity: executorLatest, active_since_ms: T0 + 65000 };
export const feedWorker: WorkerCard = { task_id: 'task-one', run_id: 'run-one', instance_id: 'claude-one', label: '审查实例', goal: '复核检索实验的失败用例', revision: 1, status: 'running', delivered: true, started: true, exit: null, submitted: false, summary: null, artifacts: [], checks: [], pending_question: null, current_revision: 1, current_goal: '复核检索实验的失败用例', task_version: '3', control: 'active', submission_id: null, submission_revision: null, remaining_work: [] };

export const mainFeed = feedResponse({
  rev: '1106', more: false,
  messages: [legacyToolMessage, userAsk, openingText, textBeforeEdit, dispatchProjection, finalText, summaryLeak, userFollowUp, streamingText],
  activities: [readProjects, readStore, searchTick, commandOk, commandFailed, fileChange, mcpCall, labDispatch, lintUnresolved, outputOnly, liveCommand],
  turns: [finishedTurn, summaryTurn, runningTurn],
  runs: [runActivity],
});

// --- Executor run view (scope=run, task-one/run-one) --------------------------------------------------------------
export const executorTurn = turnView({ id: 'turn-e1', rev: '2005', order: '2001', role: 'executor', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', revision: 1, state: 'running', started_at_ms: T0 + 65000, ended_at_ms: null });
const e1 = (id: string, order: string, overrides: Partial<ActivitySummary>) => activity({ id: `act:turn-e1:${id}`, rev: order, order, turn_id: 'turn-e1', instance_id: 'claude-one', role: 'executor', task_id: 'task-one', run_id: 'run-one', revision: 1, ...overrides });
export const executorPlan = e1('todo-1', '2003', { kind: 'plan', tool_name: 'TodoWrite', summary: '', input: [], plan: [{ text: '复现失败用例', status: 'completed' }, { text: '核对召回率计算', status: 'in_progress' }, { text: '整理复核报告', status: 'pending' }] });
export const executorRead = e1('read-1', '2005', { tool_name: 'Read', summary: 'tests/test_retrieval.py', input: [{ label: '路径', value: 'tests/test_retrieval.py', hidden: false }] });
export const runFeed = feedResponse({
  rev: '2005',
  messages: [
    feedMessage({ id: 'run-started', sequence: '1990', rev: '1990', author: 'lab', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', kind: 'status', text: '{}', display_text: '执行者已开始运行（修订 1）', turn_id: null }),
    feedMessage({ id: 'e1-text-1', sequence: '2002', rev: '2002', author: 'executor', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', turn_id: 'turn-e1', text: '开始复核检索实验。' }),
  ],
  activities: [executorPlan, executorLatest, executorRead],
  turns: [executorTurn],
});

// --- Detail endpoints ------------------------------------------------------------------------------------------
export const failedCommandDetail = detailOf(commandFailed, { output: { head: '   Compiling prismlab-web v0.1.0\nrunning 160 tests', tail: longFailureTail, total_bytes: 52311, omitted_bytes: 12000, truncated: true } });
export const fileChangeDetail = detailOf(fileChange, { details: [{ id: 'd1', kind: 'diff', file_path: 'crates/prismlab-web/src/feed.rs', bytes: 2048, truncated: false }] });
export const feedDiff: ActivityDetailText = {
  id: 'd1', kind: 'diff', file_path: 'crates/prismlab-web/src/feed.rs', truncated: false,
  text: ['--- a/crates/prismlab-web/src/feed.rs', '+++ b/crates/prismlab-web/src/feed.rs', '@@ -10,4 +10,5 @@ pub fn routes() -> Router {', '     let limit = query.limit.unwrap_or(200);', '-    if limit > 1000 {', '+    if limit == 0 || limit > 500 {', '+        return Err(invalid_input("limit"));', '     }', '\\ No newline at end of file', ''].join('\n'),
};

