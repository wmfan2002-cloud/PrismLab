import type { PlanView, StepDefinition } from '../customization/types';

export type ConversationPlanIndex = { scope: string; items: PlanView[] | null; selectedPlanId: string | null };
export const conversationPlanScope = (projectId: string, conversationId?: string) => JSON.stringify([projectId, conversationId ?? 'default']);

/** 只有服务已读取的计划关联参与去重，未读取的任务始终保留。 */
export function planTaskIndex(plans: PlanView[] | null | undefined) {
  const tasks = new Map<string, { plan: PlanView; step: StepDefinition | undefined; displayed: boolean }>();
  for (const plan of plans ?? []) for (const task of plan.tasks) {
    const step = plan.definition.steps.find(step => step.step_id === task.step_id);
    tasks.set(task.task_id, { plan, step, displayed: !!step && plan.tasks.find(item => item.step_id === step.step_id)?.task_id === task.task_id });
  }
  return tasks;
}
