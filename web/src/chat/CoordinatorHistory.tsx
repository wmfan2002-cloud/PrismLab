import type { TaskDetail } from '../api';
import { instanceName } from './labels';
import type { AgentInstance, HandoffRecord } from './types';

const HANDOFF_STATUS = { pending: '已保存 · 等待下次获准输入', delivered: '摘要已送达', processed: '摘要所在轮次已结束', superseded: '已由后续交接承接' };

export function TaskCoordinatorHistory({ task, instances = [] }: { task: TaskDetail; instances?: AgentInstance[] }) {
  if (!task.coordinator_history?.length) return null;
  return <details className="coordinator-history"><summary>主控归属记录</summary>{task.coordinator_history.map(item => <article key={item.command_id}><strong>{instanceName(instances, item.from_instance_id)} → {instanceName(instances, item.to_instance_id)}</strong><p>{item.reason}</p><code>{item.command_id}</code></article>)}</details>;
}
export function ProjectHandoffHistory({ handoffs, instances }: { handoffs: HandoffRecord[] | undefined; instances: AgentInstance[] }) {
  if (!handoffs?.length) return null;
  return <details className="coordinator-history"><summary>主控交接记录 · {handoffs.length}</summary>{[...handoffs].reverse().map(item => <article key={item.command_id}><strong>{instanceName(instances, item.from_instance_id)} → {instanceName(instances, item.to_instance_id)}</strong><p>{item.status === 'pending' && item.to_instance_id === null ? '已保存 · 用户直接管理' : HANDOFF_STATUS[item.status]} · {item.task_ids.length} 项任务</p><details><summary>交接摘要与补充</summary><p>{item.summary}</p>{item.note && <p>用户补充：{item.note}</p>}<code>{item.command_id}</code></details></article>)}</details>;
}
