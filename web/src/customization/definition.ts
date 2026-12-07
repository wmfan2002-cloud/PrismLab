import { newId } from '../api';
import type { Definition, StepDefinition } from './types';

export function newStep(roleId: string, number: number): StepDefinition {
  return { step_id: newId('step'), title: `步骤 ${number}`, role_id: roleId, requirements: { goal: '', work_scope: '', deliverables: [], acceptance_criteria: [] }, depends_on: [], review_policy: 'coordinator_or_user', execution: { model: { kind: 'inherit' }, tools: { kind: 'inherit' }, per_run_max_turns: null } };
}
export function newDefinition(): Definition {
  const role = { role_id: newId('role'), label: '协作助手', instructions: '' };
  return { name: '', description: '', roles: [role], steps: [newStep(role.role_id, 1)] };
}
export function normalizeDefinition(value: Definition): Definition {
  return { ...value, name: value.name.trim(), description: value.description.trim(), roles: value.roles.map(role => ({ ...role, label: role.label.trim(), instructions: role.instructions.trim() })), steps: value.steps.map(step => ({ ...step, title: step.title.trim(), requirements: { ...step.requirements, goal: step.requirements.goal.trim(), work_scope: step.requirements.work_scope.trim(), deliverables: step.requirements.deliverables.map(item => item.trim()).filter(Boolean), acceptance_criteria: step.requirements.acceptance_criteria.map(item => item.trim()).filter(Boolean) }, execution: { ...step.execution, model: step.execution.model.kind === 'explicit' ? { kind: 'explicit', id: step.execution.model.id.trim() } : step.execution.model } })) };
}

export type DefinitionIssue = { message: string; field: 'name' | 'roles' | 'steps' | 'title' | 'goal' | 'work_scope' | 'deliverables' | 'acceptance_criteria' | 'role' | 'model' | 'turns' | 'dependencies' | 'tools'; stepId?: string; roleId?: string };
/** Structured errors drive the editor's step selection and field focus; the string API stays available to callers. */
export function definitionIssues(value: Definition): DefinitionIssue[] {
  const definition = normalizeDefinition(value);
  const issues: DefinitionIssue[] = [];
  if (!definition.name) issues.push({ field: 'name', message: '请填写名称。' });
  if (!definition.roles.length) issues.push({ field: 'roles', message: '请至少添加一个逻辑角色。' });
  for (const role of definition.roles) if (!role.label) issues.push({ field: 'roles', roleId: role.role_id, message: '请为每个逻辑角色填写名称。' });
  if (!definition.steps.length) issues.push({ field: 'steps', message: '请至少保留一个步骤。' });
  for (const step of definition.steps) {
    const add = (field: DefinitionIssue['field'], message: string) => issues.push({ stepId: step.step_id, field, message });
    const required = { title: step.title, goal: step.requirements.goal, work_scope: step.requirements.work_scope, deliverables: step.requirements.deliverables.length, acceptance_criteria: step.requirements.acceptance_criteria.length };
    const labels = { title: '标题', goal: '目标', work_scope: '工作范围', deliverables: '交付内容', acceptance_criteria: '完成标准' };
    const missing = (Object.keys(required) as (keyof typeof required)[]).find(field => !required[field]);
    if (missing) add(missing, `请补全“${step.title || '未命名步骤'}”的${labels[missing]}。`);
    if (!definition.roles.some(role => role.role_id === step.role_id)) add('role', `请为“${step.title}”选择角色。`);
    if (step.execution.model.kind === 'explicit' && !step.execution.model.id) add('model', `请填写“${step.title}”的指定模型名称，或改为沿用原生选择。`);
    const turns = step.execution.per_run_max_turns;
    if (step.execution.tools.kind === 'inherit_plus_pinned' && (step.execution.tools.resources.length === 0 || step.execution.tools.resources.length > 32)) add('tools', '附加资源请选择 1–32 项，或切回沿用原生配置。');
    if (turns !== null && (!Number.isInteger(turns) || turns < 1 || turns > 10000)) add('turns', `“${step.title}”的单次 Run 轮次上限须为 1–10000，或留空。`);
    const invalidDependency = step.depends_on.find(id => !canDependOn(definition, step.step_id, id));
    if (invalidDependency) add('dependencies', `“${step.title}”的步骤依赖包含循环或已不存在的步骤。请调整依赖后再保存。`);
  }
  return issues;
}
export function definitionError(value: Definition): string | null { return definitionIssues(value)[0]?.message ?? null; }

/** Adding step → dependency is valid only if following that dependency cannot lead back to the step. */
export function canDependOn(value: Definition, stepId: string, dependencyId: string): boolean {
  if (!value.steps.some(step => step.step_id === stepId) || !value.steps.some(step => step.step_id === dependencyId)) return false;
  const visited = new Set<string>();
  function visit(id: string): boolean {
    if (id === stepId) return false;
    if (visited.has(id)) return true;
    visited.add(id);
    return value.steps.find(step => step.step_id === id)?.depends_on.every(visit) ?? false;
  }
  return visit(dependencyId);
}
