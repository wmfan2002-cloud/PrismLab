import { RequirementView } from '../ui';
import type { Definition, ExecutionIntent } from './types';

export default function DefinitionView({ value }: { value: Definition }) {
  return <div className="definition-read-view"><h4>逻辑角色</h4><dl>{value.roles.map(role => <div key={role.role_id}><dt>{role.label}</dt><dd>{role.instructions || '未补充角色说明'}</dd></div>)}</dl><h4>步骤与实际依赖</h4>{value.steps.map(step => <details key={step.step_id}><summary>{step.title}</summary><p>角色：{value.roles.find(role => role.role_id === step.role_id)?.label ?? step.role_id}</p><RequirementView value={step.requirements}/><p>依赖：{step.depends_on.length ? step.depends_on.map(id => value.steps.find(item => item.step_id === id)?.title ?? id).join('、') : '无前置依赖'}</p><p>验收：{step.review_policy === 'user_required' ? '必须由用户作正式验收决定' : '主控或用户按要求验收'}</p><IntentView value={step.execution}/></details>)}</div>;
}
export function IntentView({ value }: { value: ExecutionIntent }) {
  return <dl className="configuration-facts"><div><dt>模型选择</dt><dd>{value.model.kind === 'explicit' ? `指定 ${value.model.id}` : '沿用实例与原生选择，最终模型未知'}</dd></div><div><dt>工具选择</dt><dd>{value.tools.kind === 'inherit' ? '沿用当前控制模式的工具策略' : value.tools.kind === 'inherit_plus_pinned' ? <>沿用原生＋附加手选资源<ul>{value.tools.resources.map(item => <li key={item.resource_id}>{item.resource_id} · {item.kind} v{item.version}</li>)}</ul>派发时核对版本、来源与权限，保存意图不授权执行。</> : <>{value.tools.builtin_tools.join('、') || '不启用内置工具'}{(value.tools.mcp_servers.length > 0 || value.tools.skills.length > 0) && <span className="configuration-unsupported"> · 外部 MCP/Skills 选择不受支持：{[...value.tools.mcp_servers, ...value.tools.skills].join('、')}</span>}</>}</dd></div><div><dt>单次运行轮次上限</dt><dd>{value.per_run_max_turns ?? '不设运行轮次上限'} · 仍受项目总上限约束</dd></div></dl>;
}
