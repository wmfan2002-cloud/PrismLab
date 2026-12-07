import { useEffect, useRef, useState, type ReactNode } from 'react';
import { ArrowRight, HelpCircle, RotateCcw, Search, ShieldAlert, X } from 'lucide-react';
import { IconButton, TextButton } from '../ui';
import { actionableRecoveryItems, projectQuestions, unlistedCoordinatorRecovery, waitsForCoordinator } from '../progress/presentation';
import { approvalStatusLabel, approvalTitle, instanceName } from './labels';
import type { AgentInstance, Approval, ProjectSnapshot, RecoveryItem, WorkerCard } from './types';

type Kind = 'questions' | 'approvals' | 'recoveries';
type Entry = { key: string; kind: Kind; icon: ReactNode; status: string; title: string; scope: string; hint: string; search?: string; disabled?: boolean; open: () => void };
const FILTERS = [{ kind: 'all', label: '全部' }, { kind: 'questions', label: '问题' }, { kind: 'approvals', label: '审批' }, { kind: 'recoveries', label: '恢复' }] as const;

export default function PendingAttention({ project, instances, workers, disabled, request = 0, onQuestion, onApproval, onRecovery, onCoordinatorRecovery, onHandoff }: {
  project: ProjectSnapshot; instances: AgentInstance[]; workers: WorkerCard[]; disabled: boolean; request?: number;
  onQuestion: (id: string) => void; onApproval: (item: Approval) => void; onRecovery: (item: RecoveryItem) => void;
  onCoordinatorRecovery: () => void; onHandoff: () => void;
}) {
  const [filter, setFilter] = useState<'all' | Kind>('all'); const [query, setQuery] = useState(''); const search = useRef<HTMLInputElement>(null);
  const toolsShown = useRef(false); const [more, setMore] = useState(false);
  useEffect(() => { setFilter('all'); setQuery(''); setMore(false); }, [request]);
  const { unanswered } = projectQuestions(project);
  const recoveries = actionableRecoveryItems(project);
  function scope(taskId: string | null, instanceId?: string | null, revision?: number | null, shownTitle?: string) {
    const name = instanceId ? instanceName(instances, instanceId) : '';
    const task = taskId ? workers.find(item => item.task_id === taskId)?.current_goal ?? '任务名称未载入' : '主对话';
    return [name, task === shownTitle ? '' : task, revision != null ? `要求 r${revision}` : ''].filter(Boolean).join(' · ');
  }
  const entries: Entry[] = [
    // Questions the coordinator answers first are listed on their task card, not here.
    ...unanswered.filter(item => !waitsForCoordinator(project, item, workers)).map(item => { const record = project.question_history.find(record => record.id === item.id); return { key: `question-${item.id}`, kind: 'questions' as const, icon: <HelpCircle size={14}/>, status: '需要你的答复', title: item.question, scope: scope(item.task_id, record?.instance_id, record?.revision), hint: '', open: () => onQuestion(item.id) }; }),
    ...project.pending_approvals.map(item => { const title = approvalTitle(item, workers.find(worker => worker.task_id === item.task_id)?.current_goal); return { key: `approval-${item.id}`, kind: 'approvals' as const, icon: <ShieldAlert size={14}/>, status: approvalStatusLabel(item), title, scope: scope(item.task_id, item.instance_id, undefined, title), hint: item.kind === 'plan' ? item.plan_blocker || (item.proposed_plan ? `v${item.proposed_plan.version} · ${item.proposed_plan.definition.steps.length} 项任务` : '') : '', search: item.summary, open: () => onApproval(item) }; }),
    ...recoveries.map(item => ({ key: `recovery-${item.session_id}`, kind: 'recoveries' as const, icon: <RotateCcw size={14}/>, status: item.role === 'coordinator' ? '主控原生会话待核对' : '执行者运行待核对', title: instanceName(instances, item.instance_id), scope: scope(item.task_id, undefined, item.revision), hint: item.reason, open: () => onRecovery(item) })),
  ];
  const recovery = unlistedCoordinatorRecovery(project);
  if (recovery) entries.push({ key: `coordinator-${recovery.session_id}`, kind: 'recoveries', icon: <RotateCcw size={14}/>, status: '主控原生会话待恢复', title: instanceName(instances, project.coordinator?.instance_id, '主控'), scope: '主对话', hint: recovery.reason, open: onCoordinatorRecovery });
  if (project.handoff_pending && project.handoff_recovery != null) entries.push({ key: 'handoff', kind: 'recoveries', icon: <RotateCcw size={14}/>, status: '主控交接待恢复', title: '继续原已确认交接', scope: '主对话', hint: '新派发已暂停', open: onHandoff });
  const words = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const visible = entries.filter(item => (filter === 'all' || item.kind === filter) && words.every(word => [item.status, item.title, item.scope, item.hint, item.search].filter(Boolean).join(' ').toLocaleLowerCase().includes(word)));
  const filtered = filter !== 'all' || !!query;
  toolsShown.current ||= entries.length > 3;
  const tools = toolsShown.current || filtered;
  const row = (item: Entry) => <button type="button" key={item.key} data-attention-id={item.key} className={`attention-item ${item.kind}`} disabled={disabled || item.disabled} onClick={item.open}>
    <span className="attention-item-status">{item.icon}{item.status}<ArrowRight size={14} className="attention-item-arrow" aria-hidden/></span><strong>{item.title}</strong><span className="attention-item-scope">{item.scope}</span>{item.hint && <small>{item.hint}</small>}
  </button>;
  if (!entries.length && !request && !filtered) return null;
  return <section className="collab-section pending-attention" aria-label="待处理事项">
    <div className="collab-section-title"><h3 tabIndex={-1} data-attention-heading>待处理事项<span className="count">{entries.length}</span></h3></div>
    {tools && <div className="attention-tools"><div className="segmented" role="group" aria-label="筛选待处理事项">{FILTERS.map(item => <button type="button" key={item.kind} aria-pressed={filter === item.kind} onClick={() => { setFilter(item.kind); setMore(false); }}>{item.label} <span>{item.kind === 'all' ? entries.length : entries.filter(entry => entry.kind === item.kind).length}</span></button>)}</div><div className="attention-search"><Search size={16} aria-hidden/><input ref={search} type="search" aria-label="搜索待处理事项" placeholder="搜索问题、Agent 或任务" value={query} onChange={event => { setQuery(event.target.value); setMore(false); }}/>{query && <IconButton label="清空待处理搜索" icon={<X size={16}/>} onClick={() => { setQuery(''); search.current?.focus(); }}/>}</div></div>}
    {filtered && <div className="attention-result-count" role="status"><span>匹配 {visible.length} / {entries.length} 项</span><TextButton onClick={() => { setFilter('all'); setQuery(''); setMore(false); }}>查看全部事项</TextButton></div>}
    {!!visible.length && <div className="attention-group"><div className="attention-list">{visible.slice(0, 4).map(row)}</div>
      {visible.length > 4 && <details className="attention-more" open={more}><summary onClick={event => { event.preventDefault(); setMore(value => !value); }}>{more ? '收起其余' : '查看其余'} {visible.length - 4} 项</summary><div className="attention-list">{visible.slice(4).map(row)}</div></details>}
    </div>}
    {!visible.length && <p className="attention-empty">{entries.length ? '没有符合当前筛选的事项。' : '当前没有待处理事项。'}</p>}
  </section>;
}
