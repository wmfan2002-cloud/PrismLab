import type { ComponentType } from 'react';
import { Bot, Brain, FilePen, FileText, Globe, ListChecks, Plug, Search, Terminal, Wrench } from 'lucide-react';
import { ACTIVITY_KINDS, type ActivityDuration, type ActivityKind, type ActivitySummary, type FileChangeKind, type TurnError, type TurnState, type TurnUsage, type TurnView } from '../feed/types';
import { canonicalEffortToken } from '../modelPreferences';
import type { AgentInstance, Message, WorkerCard } from '../types';
import PrismLabActivityIcon from './PrismLabActivityIcon';

export {
  parseRoutineLabLifecycle,
  type RoutineLabLifecycleFact,
  type RoutineLabLifecycleStage,
} from '../messageDelivery';

export type ActivityIconComponent = ComponentType<{
  size?: number;
  className?: string;
  'aria-hidden'?: boolean | 'true' | 'false';
}>;

const HIDDEN_INTERNAL_RECOVERY_NOISE = [
  '原生恢复进程在投递新输入前退出',
  'Lab 重开时，本次恢复尚未确认就绪',
  '原生 Agent 未能完成启动或握手',
  '登记会话和已保存输入保留，请按恢复入口核对',
] as const;

const WORKER_SUPPLEMENT_MIRROR_PREFIXES = [
  '用户给执行者的补充信息（不改变任务要求）',
  '用户要求将补充送到执行者当前轮（不改变任务要求）',
] as const;

/**
 * Legacy persisted Lab recovery diagnostics and internal coordinator-bound worker-supplement
 * mirrors that should stay hidden from the visible conversation stream (the user already sees
 * their original supplement inside the executor thread, and the mirror rides along to the
 * coordinator when the executor returns).
 */
export function isHiddenInternalRecoveryNoise(message: Message): boolean {
  const displayText = message.display_text?.trim() ?? '';
  const rawText = message.text.trim();
  if (
    message.author === 'user'
    && message.kind === 'text'
    && message.task_id !== null
    && message.run_id !== null
    && message.target_run == null
    && (message.id.startsWith('worker-mirror-') || message.id.endsWith('-coordinator'))
    && WORKER_SUPPLEMENT_MIRROR_PREFIXES.some(
      prefix => rawText.startsWith(prefix) || displayText.startsWith(prefix),
    )
  ) {
    return true;
  }
  if (message.author !== 'lab' || message.kind !== 'status') return false;
  return HIDDEN_INTERNAL_RECOVERY_NOISE.some(
    phrase => displayText.includes(phrase) || rawText.includes(phrase),
  );
}

/**
 * Pure view-layer dedupe: when two consecutive `lab` `status` messages for the same instance/task/run
 * have identical text or one starts with the other's full text, render only the richer one.
 */
export function dedupeAdjacentLabStatus<T>(
  items: readonly T[],
  getMessage: (item: T) => Message | null | undefined,
): T[] {
  const result: T[] = [];
  for (const item of items) {
    const msg = getMessage(item);
    const prevItem = result.at(-1);
    const prevMsg = prevItem ? getMessage(prevItem) : null;
    if (
      msg
      && prevMsg
      && prevMsg.author === 'lab'
      && prevMsg.kind === 'status'
      && msg.author === 'lab'
      && msg.kind === 'status'
      && (prevMsg.instance_id ?? null) === (msg.instance_id ?? null)
      && (prevMsg.task_id ?? null) === (msg.task_id ?? null)
      && (prevMsg.run_id ?? null) === (msg.run_id ?? null)
    ) {
      const prevText = (prevMsg.display_text ?? prevMsg.text).trim();
      const nextText = (msg.display_text ?? msg.text).trim();
      if (prevText && nextText) {
        if (nextText === prevText || nextText.startsWith(prevText)) {
          result[result.length - 1] = item;
          continue;
        }
        if (prevText.startsWith(nextText)) {
          continue;
        }
      }
    }
    result.push(item);
  }
  return result;
}

/** Visual tone; every tone is always paired with a text label (never colour-only). */
export type Tone = 'running' | 'pending' | 'success' | 'failed' | 'attention' | 'muted';
export type Label = { label: string; tone: Tone };

export function kindOf(activity: Pick<ActivitySummary, 'kind'>): ActivityKind {
  return (ACTIVITY_KINDS as readonly string[]).includes(activity.kind) ? activity.kind as ActivityKind : 'other';
}

/** Status words follow API.md §3 / RESEARCH D.3 exactly; "运行中" only while the owning turn is `running`. */
export function activityStatus(activity: Pick<ActivitySummary, 'status'> & { kind?: string }, turnState: TurnState | null): Label {
  // A plan update is not a tool call: it is never approved or declined and has no outcome of its own. While it is
  // "started" the native plan may still change; every settled status only means the last update was received.
  if (activity.kind === 'plan') {
    return activity.status === 'started' ? { label: '更新中', tone: 'running' } : { label: '已更新', tone: activity.status === 'completed' ? 'success' : 'muted' };
  }
  switch (activity.status) {
    // This lifecycle also covers a queued denial awaiting a write/resolution receipt.
    // It does not establish an allow decision or native execution.
    case 'pending': return { label: '等待原生反馈', tone: 'pending' };
    case 'started': return turnState === 'running' ? { label: '运行中', tone: 'running' } : { label: '已发出，等待原生结果', tone: 'pending' };
    case 'output_only': return { label: '收到输出（未观察到开始）', tone: 'pending' };
    case 'awaiting_approval': return { label: '等待你批准', tone: 'attention' };
    // A successful plan update must not read as "the plan is complete" next to "1/3 项完成".
    case 'completed': return activity.kind === 'plan' ? { label: '已更新', tone: 'success' } : { label: '已完成', tone: 'success' };
    case 'failed': return { label: '失败', tone: 'failed' };
    case 'declined': return { label: '已拒绝，未执行', tone: 'muted' };
    case 'unresolved': return { label: '轮次已结束，未收到结果', tone: 'muted' };
    default: return { label: '状态未知', tone: 'muted' };
  }
}
export function activityStatusHelp(activity: Pick<ActivitySummary, 'status'> & { kind?: string }, turnState: TurnState | null): string | null {
  // Plans only ever report "更新中 / 已更新"; the tool-specific explanations below would be wrong for them.
  if (activity.kind === 'plan') return null;
  switch (activity.status) {
    case 'pending': return '还没有收到原生反馈。';
    case 'started': return turnState === 'running' ? null : '本轮已不在运行，还没有收到结果。';
    case 'output_only': return '收到了输出，没有收到开始事件。';
    case 'awaiting_approval': return '请在审批对话框中批准或拒绝。';
    case 'declined': return '此调用没有执行。';
    case 'unresolved': return '本轮已结束，没有收到这次调用的结果。';
    case 'completed': case 'failed': return null;
    default: return '状态无法识别。';
  }
}

export const TURN_LABEL: Record<TurnState, Label> = {
  planned: { label: '等待投递', tone: 'pending' },
  writing: { label: '正在投递原生输入', tone: 'pending' },
  accepted: { label: '已送达，等待原生开始', tone: 'pending' },
  running: { label: '正在运行', tone: 'running' },
  completed: { label: '已完成', tone: 'success' },
  // A stop request followed by the native end of that turn (HOST_CONTRACTS §7); never a delivery failure.
  interrupted: { label: '已中断', tone: 'attention' },
  failed: { label: '失败', tone: 'failed' },
  reconcile: { label: '待核对', tone: 'attention' },
  abandoned: { label: '已放弃 · 结果未知', tone: 'muted' },
};
export function turnLabel(state: TurnState | null | undefined): Label {
  return (state && TURN_LABEL[state]) || { label: '轮次状态未知', tone: 'muted' };
}
export function isTerminalTurn(state: TurnState) { return state === 'completed' || state === 'interrupted' || state === 'failed' || state === 'reconcile' || state === 'abandoned'; }

const KIND: Record<ActivityKind, { verb: string; icon: ActivityIconComponent; mono: boolean }> = {
  command: { verb: '运行', icon: Terminal, mono: true },
  file_change: { verb: '编辑', icon: FilePen, mono: true },
  read: { verb: '读取', icon: FileText, mono: true },
  search: { verb: '搜索', icon: Search, mono: true },
  web: { verb: '联网', icon: Globe, mono: false },
  mcp: { verb: '调用', icon: Plug, mono: false },
  lab_tool: { verb: 'Lab 工具', icon: PrismLabActivityIcon, mono: false },
  plan: { verb: '更新计划', icon: ListChecks, mono: false },
  reasoning: { verb: '思考过程', icon: Brain, mono: false },
  sub_agent: { verb: '子 Agent', icon: Bot, mono: false },
  other: { verb: '调用', icon: Wrench, mono: false },
};
const LAB_VERB: Record<string, string> = {
  lab_dispatch: '提出派工', lab_question: '提出问题', lab_answer: '答复问题', lab_review: '提出验收判断',
  lab_submit: '提交结果', lab_send_message: '发送协作消息', lab_continue_task: '请求继续任务',
  lab_adopt_revision: '声明采用修订', lab_deliver_revision: '提出送达修订', lab_task_status: '查询任务状态',
  lab_team: '查看团队', lab_stop_run: '停止运行',
  lab_resources: '查找技能与工具', lab_skill: '加载技能', lab_mcp_tools: '查看工具列表', lab_mcp_call: '调用按需工具',
  lab_dispatch_batch: '批量提出派工', lab_continue_batch: '批量请求继续任务', lab_review_batch: '批量提出验收判断',
  lab_dispatch_rule_batch: '按规则批量派工',
  lab_experiment_ledger_list: '查看实验台账', lab_experiment_ledger_read: '读取台账版本',
  lab_create_experiment_ledger: '创建实验台账', lab_propose_experiment_ledger: '提出实验结果',
  lab_accept_experiment_ledger_proposal: '采纳实验提案', lab_decline_experiment_ledger_proposal: '记录不采纳理由',
  lab_independent_reviews: '查看独立审查', lab_set_independent_review: '设置独立审查',
  lab_request_independent_review: '安排独立审查', lab_independent_review_report: '提交审查意见',
  lab_material_comments: '查看材料评论', lab_material_comment: '读取评论线程',
  lab_comment_material: '评论准确资料', lab_reply_material_comment: '答复材料评论',
  lab_set_material_comment_status: '更新评论状态',
  lab_diagram_list: '查看工作区图表', lab_diagram_read: '读取图表结构', lab_diagram_write: '绘制或更新图表',
  lab_browser_open: '打开网页', lab_browser_snapshot: '读取页面结构', lab_browser_click: '点击页面元素',
  lab_browser_type: '在网页输入文本', lab_browser_press: '发送网页按键', lab_browser_scroll: '滚动网页',
  lab_browser_wait: '等待页面状态', lab_browser_eval: '执行页面脚本', lab_browser_screenshot: '截取网页画面',
  lab_browser_console: '查看控制台与网络', lab_browser_tabs: '管理浏览器标签', lab_browser_dialog: '处理页面弹窗',
};
/**
 * `mcp__prismlab__lab_dispatch`, `prismlab.lab_dispatch` and `lab_dispatch` all name the same Lab tool: the last
 * `__`/`.` segment is the tool name (a plain suffix match would start inside `prismlab__…`).
 */
export function labToolName(toolName: string) {
  const name = toolName.split(/__|\./).at(-1) ?? '';
  return /^lab_[a-z]+(?:_[a-z]+)*$/.test(name) ? name : null;
}
export function labToolVerb(toolName: string) { const name = labToolName(toolName); return (name && LAB_VERB[name]) || '调用 Lab 工具'; }

export function activityIcon(activity: Pick<ActivitySummary, 'kind'>) { return KIND[kindOf(activity)].icon; }
/** Lab tool parameters that name an instance by ID (`lab_send_message` summarises its recipient); shown by label. */
export const INSTANCE_FIELDS = ['执行者', '接收者'];
export function activityTitle(activity: ActivitySummary, instances: AgentInstance[] = [], workers: WorkerCard[] = []): { verb: string; object: string; mono: boolean } {
  const kind = kindOf(activity); const base = KIND[kind];
  // A reasoning trace has no tool name to show: its summary is the only object, and an empty one stays empty
  // instead of turning the row into "思考过程 reasoning".
  if (kind === 'reasoning') return { verb: base.verb, object: activity.summary, mono: false };
  if (kind === 'file_change') {
    const [first] = activity.files;
    const object = activity.files.length > 1 ? `${activity.files.length} 个文件` : first ? first.path ?? '路径已隐藏' : activity.summary;
    return { verb: base.verb, object, mono: activity.files.length === 1 };
  }
  if (kind === 'plan' && activity.plan) return { verb: base.verb, object: `${activity.plan.filter(step => step.status === 'completed').length}/${activity.plan.length} 项完成`, mono: false };
  if (kind === 'lab_tool') {
    const recipient = labToolName(activity.tool_name) === 'lab_send_message' ? instances.find(item => item.instance_id === activity.summary)?.label ?? '执行者' : undefined;
    const worker = workers.find(item => item.task_id === activity.summary || item.run_id === activity.summary);
    const reference = worker ? worker.current_goal : activity.summary === activity.task_id ? '关联任务' : activity.summary === activity.run_id ? '关联运行' : undefined;
    return { verb: labToolVerb(activity.tool_name), object: recipient ?? reference ?? activity.summary, mono: false };
  }
  return { verb: base.verb, object: activity.summary || activity.tool_name, mono: base.mono && !!activity.summary };
}
/** One plain-text line ("运行 npm test · 运行中") for places that take a string, e.g. CollaborationCard `summary`. */
export function activityLine(activity: ActivitySummary, turnState: TurnState | null, instances: AgentInstance[] = [], workers: WorkerCard[] = []) {
  const title = activityTitle(activity, instances, workers);
  return `${title.verb}${title.object ? ` ${title.object}` : ''} · ${activityStatus(activity, turnState).label}`;
}
export function diffStat(activity: Pick<ActivitySummary, 'files'>) {
  let additions: number | null = null; let deletions: number | null = null;
  for (const file of activity.files) {
    if (file.additions !== null) additions = (additions ?? 0) + file.additions;
    if (file.deletions !== null) deletions = (deletions ?? 0) + file.deletions;
  }
  return additions === null && deletions === null ? null : { additions, deletions };
}
export function diffStatText(stat: { additions: number | null; deletions: number | null }) {
  return [stat.additions !== null ? `+${stat.additions}` : null, stat.deletions !== null ? `−${stat.deletions}` : null].filter(Boolean).join(' ');
}

export function formatDuration(ms: number) {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))}ms`;
  const seconds = ms / 1000;
  if (seconds < 10) return `${seconds.toFixed(1)}s`;
  if (seconds < 60) return `${Math.round(seconds)}s`;
  const total = Math.round(seconds); const hours = Math.floor(total / 3600); const minutes = Math.floor((total % 3600) / 60);
  return hours ? `${hours}h ${minutes}m` : `${minutes}m ${total % 60}s`;
}
export function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}
/** Native durations and Lab-clock observations are labelled separately (API.md §2). */
export function activityDuration(activity: { duration: ActivityDuration | null; started_at_ms: number | null; ended_at_ms: number | null }) {
  if (activity.duration) return { text: formatDuration(activity.duration.ms), source: activity.duration.source === 'native' ? '原生报告' : 'Lab 观测' };
  if (activity.started_at_ms !== null && activity.ended_at_ms !== null) return { text: formatDuration(activity.ended_at_ms - activity.started_at_ms), source: 'Lab 观测' };
  return null;
}

/** Observed span of a multi-step process segment; ticks only while actively running and omits unknown spans. */
export function processDuration(
  activities: readonly Pick<ActivitySummary, 'status' | 'duration' | 'started_at_ms' | 'ended_at_ms'>[],
  turnState: TurnState | null,
  now: number,
): string | null {
  let minStart: number | null = null;
  let maxEnd: number | null = null;
  let knownSum = 0;
  let hasDuration = false;
  for (const item of activities) {
    if (item.started_at_ms !== null) minStart = minStart === null ? item.started_at_ms : Math.min(minStart, item.started_at_ms);
    if (item.ended_at_ms !== null) maxEnd = maxEnd === null ? item.ended_at_ms : Math.max(maxEnd, item.ended_at_ms);
    if (item.duration) {
      knownSum += item.duration.ms;
      hasDuration = true;
    }
  }
  const active = turnState === 'running' && activities.some(item => item.status === 'started');
  if (active) {
    return minStart !== null ? formatDuration(Math.max(0, now - minStart)) : null;
  }
  if (minStart !== null && maxEnd !== null && maxEnd >= minStart) {
    return formatDuration(maxEnd - minStart);
  }
  if (hasDuration) return formatDuration(knownSum);
  return null;
}
/** Which window a usage report describes; a missing scope adds no prefix rather than guessing one. */
const USAGE_SCOPE: Record<NonNullable<TurnUsage['scope']>, string> = { turn_total: '本轮合计', last_request: '最后一次请求', last_message: '最后一条消息' };
const money = (value: number) => `$${value.toFixed(value < 0.01 ? 4 : 2)}`;
/**
 * Usage is shown only as reported upstream; missing values are "未知", never 0. A turn-total cost reads "本轮费用"; a
 * native running total is labelled "原生会话累计" next to it and never shown as the turn's own cost.
 */
export function usageText(usage: TurnUsage | null) {
  if (!usage) return '用量未知';
  const count = (value: number | null) => value === null ? '未知' : value.toLocaleString('en-US');
  // A missing or future scope value adds no prefix rather than printing an unknown key.
  const label = usage.scope ? USAGE_SCOPE[usage.scope as keyof typeof USAGE_SCOPE] : undefined;
  const scope = label ? `${label} · ` : '';
  const cache = usage.input_includes_cache == null ? '' : usage.input_includes_cache ? '（含缓存）' : '（不含缓存读取）';
  const session = usage.session_cost_usd == null ? '' : `（原生会话累计 ${money(usage.session_cost_usd)}）`;
  const costLabel = usage.scope === 'turn_total' ? '本轮费用' : '费用';
  const cost = usage.cost_source === 'estimated'
    ? ` · ${costLabel}估算 ${usage.estimated_cost_usd == null ? '未知' : `$${usage.estimated_cost_usd}`}（非原生费用报告）`
    : usage.cost_source === 'unknown' ? ` · ${costLabel}未知${session}`
    : usage.cost_usd !== null ? ` · ${costLabel} ${money(usage.cost_usd)}${session}`
    : session ? ` · ${costLabel}未知${session}` : '';
  return `${scope}输入 ${count(usage.input_tokens)}${cache} · 输出 ${count(usage.output_tokens)} tokens${cost}${usage.cost_source === 'estimated' ? '（token 为上游报告）' : '（上游报告）'}`;
}

const TURN_ERROR_CATEGORY: Record<string, string> = {
  auth_required: '需要登录或认证', model_unavailable: '模型不可用', quota_exceeded: '额度不足',
  rate_limited: '请求过于频繁', upstream_transient: '上游暂时不可用', other: '其他错误',
};
const TURN_ERROR_SOURCE: Record<string, string> = { native: '原生终态', stderr: '进程错误输出', local: 'Lab 诊断', none: '无原生说明' };
export function turnErrorCategory(category: string) { return TURN_ERROR_CATEGORY[category] ?? TURN_ERROR_CATEGORY.other; }
/** The category label is display only: every category is a failed turn. Unknown future values read "其他错误". */
export function turnErrorTitle(error: TurnError) { return `本轮失败 · ${turnErrorCategory(error.category)}`; }
export function turnErrorSource(source: string) { return TURN_ERROR_SOURCE[source] ?? '未知来源'; }
/** The turn's stored native observation is its model identity; current instance settings cannot fill historical gaps. */
export function turnModelText(turn: Pick<TurnView, 'observed_model'>) {
  return turn.observed_model ? `原生会话使用 ${turn.observed_model}` : '该轮模型未记录';
}
function normalizeTurnEffort(value: string | null | undefined): string | null {
  if (value == null) return null;
  const trimmed = value.trim();
  if (!trimmed) return null;
  return canonicalEffortToken(trimmed) ?? trimmed;
}

/** The compact header keeps an unconfirmed request distinct from an observed effort; missing facts stay in details. */
export function turnEffortSummary(turn: Pick<TurnView, 'requested_effort' | 'observed_effort'>) {
  const observed = normalizeTurnEffort(turn.observed_effort);
  const requested = normalizeTurnEffort(turn.requested_effort);
  if (observed) return `思考 ${observed}${requested && requested !== observed ? ` · 请求 ${requested}` : ''}`;
  return requested ? `请求 ${requested}` : null;
}
/** Requested and observed effort belong to this attempt; neither is inferred from current instance settings. */
export function turnEffortText(turn: Pick<TurnView, 'requested_effort' | 'observed_effort'>) {
  const observed = normalizeTurnEffort(turn.observed_effort);
  const requested = normalizeTurnEffort(turn.requested_effort);
  if (observed) return `思考 ${observed}（原生报告）${requested && requested !== observed ? ` · 请求 ${requested}` : ''}`;
  return requested ? `请求思考 ${requested} · 实际深度未报告` : '思考深度未记录';
}
/**
 * R4 F11 confirmed that OpenCode restores the model recorded in its session rather than the new native default.
 * Explain that behavior at a model failure; other runtimes have no such verified recovery rule here.
 */
/**
 * How to sign in again, as each installed CLI documents it (checked against their help on 2026-11-12). PrismLab runs
 * none of these itself: logging in stays the user's action in their own terminal.
 */
const LOGIN_COMMAND: Record<string, string> = {
  claude: '在终端运行 claude auth login（或 claude setup-token）重新登录',
  codex: '在终端运行 codex login 重新登录，codex login status 可查看状态',
  opencode: '在终端运行 opencode providers login 登录对应提供方',
  pi: '在终端运行 pi，用 /login 连接对应提供方或密钥；pi auth check --provider <名称> 可检查',
  kimi: '在终端运行 kimi login 完成设备码登录',
};
export function loginHint(runtime: string | undefined) {
  const command = runtime ? LOGIN_COMMAND[runtime] : undefined;
  return `${command ? `${command}，` : '请在该 Agent 自己的终端里重新登录，'}之后重试；如果这个 Agent 用的是工作台渠道，请到设置里核对该渠道的密钥。`;
}
/** The short form for a roster state, from the same help check (2026-11-12). Only runtimes with a login status command report "未登录". */
const LOGIN_SHORT: Record<string, string> = { claude: '运行 claude auth login', codex: '运行 codex login', pi: '在 pi 中输入 /login' };
export function loginCommand(runtime?: string) { return (runtime && LOGIN_SHORT[runtime]) || '在它自己的终端里登录'; }
/** The kind of login a status command reported; never whose. */
export const LOGIN_METHOD: Record<string, string> = { account: '账号登录', key: '密钥或令牌', cloud: '云服务凭据' };

export function sessionModelHint(turn: Pick<TurnView, 'observed_model' | 'error'>, instance?: Pick<AgentInstance, 'runtime'>) {
  if (turn.error?.category === 'auth_required') return loginHint(instance?.runtime);
  if (instance?.runtime !== 'opencode' || turn.error?.category !== 'model_unavailable') return null;
  return turn.observed_model
    ? `原生会话沿用模型 ${turn.observed_model}，修改原生默认模型只影响新会话。`
    : 'OpenCode 原生会话沿用记录的模型，修改原生默认模型只影响新会话。';
}
/** First non-empty line of the redacted reason, cut by characters; the full text stays in 「详情」. */
export function turnErrorSummary(error: TurnError, limit = 120) {
  const line = error.message?.split('\n').map(text => text.trim()).find(Boolean);
  if (!line) return error.source === 'local' ? `Lab 诊断未记录原因（错误码 ${error.code}）。` : `原生未提供原因（错误码 ${error.code}）。`;
  const chars = [...line];
  return chars.length > limit ? `${chars.slice(0, limit).join('')}…` : line;
}
/** The raw text behind a failed turn for its 「详情」: the redacted reason, then the error code and its source. */
export function turnErrorDetail(error: TurnError) {
  return [
    error.message?.trim() || null,
    error.truncated ? '原因过长，只保留了前一部分。' : null,
    `code: ${error.code} · 来源：${turnErrorSource(error.source)}`,
  ].filter(Boolean).join('\n');
}

export const CHANGE_LABEL: Record<FileChangeKind, string> = { added: '新增', modified: '修改', deleted: '删除', renamed: '重命名', unknown: '变更' };
export function changeLabel(change: string) { return CHANGE_LABEL[change as FileChangeKind] ?? CHANGE_LABEL.unknown; }
