import { RequirementView } from '../ui';
import { instanceName } from '../chat/labels';
import type { AgentInstance } from '../chat/types';
import { IntentView } from './DefinitionView';
import type { PlanView } from './types';

/** Display the recorded definition, including every requirement and execution choice. */
export default function PlanDefinitionView({ plan, instances }: { plan: PlanView; instances: AgentInstance[] }) {
  return <section className="recorded-plan-definition" aria-label="计划内容">
    <div className="recorded-plan-heading"><h3>{plan.definition.name}</h3><span>v{plan.version} · {plan.definition.steps.length} 项任务</span></div>
    {plan.definition.description && <p>{plan.definition.description}</p>}
    <ol>{plan.definition.steps.map(step => {
      const role = plan.definition.roles.find(item => item.role_id === step.role_id);
      return <li key={step.step_id}><h4>{step.title}</h4><p className="recorded-plan-assignee">{role?.label} · {instanceName(instances, plan.role_bindings[step.role_id], '尚未分配助手')}</p>
        {step.requirements.goal.trim() !== step.title.trim() && <p>{step.requirements.goal}</p>}
        <p className="recorded-plan-dependency">{step.depends_on.length ? `等待验收：${step.depends_on.map(id => plan.definition.steps.find(item => item.step_id === id)?.title ?? id).join('、')}` : '可独立安排'}{step.review_policy === 'user_required' && ' · 用户验收'}</p>
        <details><summary>完整要求与配置</summary>{role?.instructions && <p>角色说明：{role.instructions}</p>}<RequirementView value={step.requirements}/><p>验收：{step.review_policy === 'user_required' ? '必须由用户验收' : '主控或用户验收'}</p><IntentView value={step.execution}/></details>
      </li>;
    })}</ol>
    {plan.definition.roles.some(role => !plan.definition.steps.some(step => step.role_id === role.role_id)) && <details><summary>其他角色安排</summary>{plan.definition.roles.filter(role => !plan.definition.steps.some(step => step.role_id === role.role_id)).map(role => <p key={role.role_id}>{role.label} · {instanceName(instances, plan.role_bindings[role.role_id], '尚未分配助手')}{role.instructions && ` · ${role.instructions}`}</p>)}</details>}
  </section>;
}
