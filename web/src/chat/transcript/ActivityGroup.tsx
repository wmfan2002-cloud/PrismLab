import { useId } from 'react';
import { ChevronRight, FileSearch } from 'lucide-react';
import type { ActivitySummary, TurnState } from '../feed/types';
import ActivityRow from './ActivityRow';
import ReasoningBlock from './ReasoningBlock';
import { activitySubtree, type ActivityHierarchy } from './activityHierarchy';
import { useDisclosure, useTranscript } from './context';
import { activityStatus, activityTitle, type Label } from './presentation';

export function groupTitle(activities: readonly ActivitySummary[], turnState: TurnState | null) {
  const current = turnState === 'running' ? [...activities].reverse().find(item => item.status === 'started') : undefined;
  if (current) { const title = activityTitle(current); return `${title.verb}${title.object ? ` ${title.object}` : ''}`; }
  const count = (kind: string) => activities.filter(item => item.kind === kind).length;
  const reads = activities.filter(item => item.kind === 'read'); const searches = count('search');
  const readVerb = reads.every(item => item.status === 'completed') ? '已读取' : '读取';
  return [
    reads.length ? `${readVerb} ${reads.length} 个文件` : null, searches ? `搜索 ${searches} 次` : null,
    count('command') ? `运行 ${count('command')} 条命令` : null, count('file_change') ? `编辑 ${count('file_change')} 次` : null,
    count('web') ? `联网 ${count('web')} 次` : null, count('mcp') ? `MCP ${count('mcp')} 次` : null,
    count('sub_agent') ? `子 Agent 调用 ${count('sub_agent')} 次` : null, count('lab_tool') ? `Lab 工具 ${count('lab_tool')} 次` : null,
    count('other') ? `执行 ${count('other')} 次工具` : null,
    count('plan') ? `更新计划 ${count('plan')} 次` : null, count('reasoning') ? `思考 ${count('reasoning')} 段` : null,
  ].filter(Boolean).join('，') || `${activities.length} 项活动`;
}
/** Group status names each non-success outcome instead of averaging them away. */
export function groupStatus(activities: readonly ActivitySummary[], turnState: TurnState | null): Label {
  const calls = activities.filter(item => item.kind !== 'reasoning' && item.kind !== 'plan');
  const thinking = turnState === 'running' && activities.some(item => item.kind === 'reasoning' && item.status === 'started');
  const updating = turnState === 'running' && activities.some(item => item.kind === 'plan' && item.status === 'started');
  if (!calls.length) return thinking ? { label: '思考中', tone: 'running' } : updating ? { label: '更新中', tone: 'running' } : { label: '', tone: 'muted' };
  const labels = calls.map(item => activityStatus(item, turnState));
  const running = labels.some(item => item.tone === 'running');
  const count = (accept: (item: ActivitySummary) => boolean) => calls.filter(accept).length;
  const failed = count(item => item.status === 'failed');
  // `pending` includes unconfirmed permission replies, so it waits instead of counting as done.
  const pending = labels.filter(item => item.tone === 'pending').length;
  const approval = count(item => item.status === 'awaiting_approval');
  const unresolved = count(item => item.status === 'unresolved'); const declined = count(item => item.status === 'declined');
  const unknown = labels.filter(item => item.label === '状态未知').length;
  const parts = [failed && `${failed} 项失败`, approval && `${approval} 项等待批准`, running ? `运行中 · 共 ${calls.length} 项` : thinking ? '思考中' : updating ? '更新计划中' : null, pending && `${pending} 项等待结果`, unresolved && `${unresolved} 项未收到结果`, declined && `${declined} 项已拒绝`, unknown && `${unknown} 项状态未知`].filter(Boolean);
  if (!parts.length) return { label: '已完成', tone: 'success' };
  return { label: parts.join(' · '), tone: failed ? 'failed' : approval ? 'attention' : running || thinking || updating ? 'running' : pending ? 'pending' : 'muted' };
}

/** A singleton and the group it grows into share the same row tree, preserving an inspected output and its focus. */
export default function ActivityGroup({ groupKey, activities, turnState, embedded = false, hierarchy }: { groupKey: string; activities: ActivitySummary[]; turnState: TurnState | null; embedded?: boolean; hierarchy?: ActivityHierarchy }) {
  const { disclosures } = useTranscript();
  const allActivities = activitySubtree(activities, hierarchy);
  const [expanded, toggle] = useDisclosure(groupKey, allActivities.some(activity => disclosures.get(activity.id) === true)); const panel = useId();
  const grouped = !embedded && activities.length > 1; const open = !grouped || expanded;
  const status = groupStatus(allActivities, turnState); const title = groupTitle(allActivities, turnState);
  return <div className={grouped ? `activity-group tone-${status.tone}` : 'activity-sequence'} data-transcript-anchor={groupKey}>
    {grouped && <button type="button" className="activity-trigger" aria-expanded={open} aria-controls={open ? panel : undefined} onClick={toggle}>
      <FileSearch className="activity-icon" size={14} aria-hidden/>
      <span className="activity-object" title={title}>{title}</span>
      {status.label && <span className="activity-status"><span className="activity-dot" aria-hidden/><span className="activity-status-text" title={status.label}>{status.label}</span></span>}
      <ChevronRight className="activity-chevron" size={14} aria-hidden/>
    </button>}
    <div className={grouped ? 'activity-group-items' : undefined} id={panel} hidden={!open}>{activities.map(activity => <ActivityBranch key={activity.id} activity={activity} turnState={turnState} hierarchy={hierarchy}/>)}</div>
  </div>;
}

/** Children retain their own outcomes and approval actions beneath the exact native parent call. */
export function ActivityBranch({ activity, turnState, hierarchy, depth = 0 }: { activity: ActivitySummary; turnState: TurnState | null; hierarchy?: ActivityHierarchy; depth?: number }) {
  const { disclosures } = useTranscript();
  if (activity.kind === 'reasoning') return <ReasoningBlock activity={activity} turnState={turnState}/>;
  const children = hierarchy?.children.get(activity.id) ?? [];
  const descendants = activitySubtree(children, hierarchy);
  return <ActivityRow activity={activity} turnState={turnState} nestedDepth={depth} parentUnlinked={hierarchy?.unlinked.has(activity.id)}
    subactivityExpanded={descendants.some(child => disclosures.get(child.id) === true || disclosures.get(`group:${child.id}`) === true)}
    subactivityCount={descendants.length} subactivityState={descendants.length ? groupStatus(descendants, turnState) : undefined}>
    {children.length > 0 && children.map(child => <ActivityBranch key={child.id} activity={child} turnState={turnState} hierarchy={hierarchy} depth={Math.min(depth + 1, 3)}/>)}
  </ActivityRow>;
}
