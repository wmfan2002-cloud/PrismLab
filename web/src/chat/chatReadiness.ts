import { instanceRuntimeLabel, isNativeRuntime } from './labels';
import { reportedBudgetLabel, reportedBudgetReason } from './ReportedBudget';
import { turnsExhausted } from './usage';
import type { AgentInstance, ProjectSnapshot } from './types';

export type ChatReadiness = { reason: string; details: string[]; action: 'profile' | 'authorize'; authorizationLabel: string };

/** Explains preparation only; the service's available_actions remains the authority for sending and execution. */
export function chatReadiness(project: ProjectSnapshot, coordinator?: AgentInstance): ChatReadiness | null {
  const { native_config, model_calls, used_turns, max_turns } = project.authorization;
  const scope = project.conversation_id ? '此对话' : '本工作区';
  const authorization = !native_config || !model_calls ? `${scope}的 Agent 使用已关闭，可在用量设置中开启。` : null;
  const turns = !authorization && turnsExhausted(project.authorization) ? `已达到你设置的 ${max_turns} 轮上限（已用 ${used_turns} 轮）。` : null;
  const budget = reportedBudgetReason(project.reported_budget);
  const budgetLabel = reportedBudgetLabel(project.reported_budget);
  const authorizationLabel = '用量设置';
  if (!coordinator || project.recovery) {
    const reason = budgetLabel ?? (turns ? '预算限制' : null);
    return reason ? { reason, details: [budget, turns].filter((item): item is string => !!item), action: 'authorize', authorizationLabel } : null;
  }
  const runtime = instanceRuntimeLabel(coordinator);
  const configuration = coordinator.availability === 'missing' ? `尚未检测到 ${runtime} 的可用程序。`
    : coordinator.availability === 'unsupported' ? `${runtime} 的当前配置无法启动。`
    : coordinator.availability === 'needs_check' ? `${runtime} 的启动状态待核对。`
    : coordinator.availability === 'requires_authorization' ? `请核对 ${coordinator.label} 的${isNativeRuntime(coordinator.runtime) ? '配置来源' : '启动程序'}与授权。` : null;
  const entryBlocked = ['missing', 'unsupported', 'needs_check'].includes(coordinator.availability);
  const reason = (entryBlocked ? configuration : null) ?? budgetLabel ?? authorization ?? (turns ? '预算限制' : null) ?? configuration;
  if (!reason) return null;
  const action = entryBlocked || !budget && !authorization && !turns ? 'profile' : 'authorize';
  const details = [...new Set([coordinator.availability !== 'available' ? coordinator.detail : null, budget, authorization, turns])].filter((item): item is string => !!item && item !== reason);
  return { reason, details, action, authorizationLabel };
}
