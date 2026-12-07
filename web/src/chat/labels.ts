import type { AgentInstance, Approval } from './types';

/** Display names for runtimes. Unknown runtimes (newer catalog entries) show their own identifier, never "undefined". */
export const RUNTIME_LABEL: Record<string, string> = { codex: 'Codex', claude: 'Claude Code' };
export function runtimeLabel(runtime: string) { return RUNTIME_LABEL[runtime] ?? runtime; }
/** Claude Code / Codex keep their established labels; a catalog Agent shows the display name the service attached. */
export function instanceRuntimeLabel(instance: Pick<AgentInstance, 'runtime' | 'runtime_label'>) { return isNativeRuntime(instance.runtime) ? runtimeLabel(instance.runtime) : instance.runtime_label || instance.runtime; }
/** The runtime name to show beside an assistant's own name; undefined when the name already says it ("Codex CLI" · "Codex"). */
export function distinctRuntimeLabel(instance: Pick<AgentInstance, 'label' | 'runtime' | 'runtime_label'>) {
  const runtime = instanceRuntimeLabel(instance);
  return instance.label.toLocaleLowerCase().includes(runtime.toLocaleLowerCase()) ? undefined : runtime;
}
/** Claude Code and Codex use their dedicated adapters and native profile sources; every other runtime is a catalog Agent. */
export function isNativeRuntime(runtime: string): runtime is 'codex' | 'claude' { return runtime === 'codex' || runtime === 'claude'; }

export const AVAILABILITY: Record<AgentInstance['availability'], string> = { available: '可启动', requires_authorization: '需配置授权', missing: '未安装', unsupported: '当前能力不支持', needs_check: '状态待核对' };
/** Shown only for runtimes whose registered sessions preserve their saved model. */
export const PRESERVED_MODEL_HINT = '恢复原会话会保留原模型；更换模型需要确认新建会话。';
export function modeLabel(mode: 'automatic' | 'fine') { return mode === 'fine' ? '精细模式' : '自动模式'; }
export function approvalKindLabel(kind: string) {
  const labels: Record<string, string> = { mcp_call: '按需工具服务调用', plan: '确认工作计划', dispatch: '派发任务', tool: '工具调用', shell: '执行命令', revision: '采用任务修订', deliver_revision: '投递新修订', network: '网络访问', new_task_rule: '规则外新任务', scheduled_check: '原运行的一次检查' };
  return labels[kind] ?? kind;
}
export function approvalTitle(approval: Approval, taskTitle?: string) {
  return approval.proposed_plan?.definition.name || approval.requirements?.goal || taskTitle || approvalSummaryBody(approval);
}
/**
 * The request text without its leading tool-name line: a native tool request's summary reads `Bash\n命令：…` and the
 * card's kind chip already names the tool, so the name shows once.
 */
export function approvalSummaryBody(approval: Pick<Approval, 'kind' | 'summary'>) {
  const [first, ...rest] = approval.summary.split('\n');
  return rest.length > 0 && first.trim() === approval.kind.trim() ? rest.join('\n') : approval.summary;
}
export function approvalStatusLabel(approval: Approval) {
  if (approval.kind === 'plan') return approval.recorded_decision === 'deny' ? '退回通知待重试' : approval.plan_tasks_created || approval.recorded_decision === 'allow' ? '计划已生成 · 确认结果待补送' : '待确认工作计划';
  return `${approval.recorded_decision === 'deny' ? '拒绝通知待重试' : approval.execution_state === 'authorization_committed' ? '已批准 · 派发待确认' : approval.recorded_decision === 'allow' ? '已批准 · 通知待送达' : '待批准'} · ${approvalKindLabel(approval.kind)}`;
}
/**
 * The user-facing name of a registered instance. Missing names remain explicit instead of exposing opaque instance IDs; `none` names the "no instance" case (e.g. the user acting directly).
 */
export function instanceName(instances: AgentInstance[], id: string | null | undefined, none = '用户直接操作') {
  if (!id) return none;
  const instance = instances.find(item => item.instance_id === id);
  return instance?.label || (instance ? instanceRuntimeLabel(instance) : '助手名称未记录');
}

/**
 * Who answered a question. The service records `user`, an instance ID, or `coordinator:<instance>`; each becomes
 * a name the user recognises.
 */
export function answererName(instances: AgentInstance[], answeredBy: string) {
  if (answeredBy === 'user') return '用户';
  const [role, id] = answeredBy.includes(':') ? answeredBy.split(':', 2) : ['', answeredBy];
  const label = instances.find(item => item.instance_id === id)?.label;
  if (!label) return role === 'coordinator' ? '主控（名称未记录）' : '助手名称未记录';
  return role === 'coordinator' ? `主控 ${label}` : label;
}

/** Displays a project path without the Windows extended-length prefix the service may report (`\\?\D:\…`). */
export function displayPath(path: string) { return path.replace(/^\\\\\?\\(?!UNC\\)/, ''); }
