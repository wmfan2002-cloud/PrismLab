import { useMemo, useState } from 'react';
import { Activity, ArrowUpRight, CalendarDays, Check, ChevronDown, CircleHelp, ClipboardList, Clock3, Library, RefreshCw, Search, ShieldCheck, Users } from 'lucide-react';
import { type ApiClient, type ApiError, type TaskStatus } from '../api';
import { Button, EmptyState, IconButton, InlineLoading, Notice, StatusBadge, StatusChip, TextButton } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import PageActions from '../shell/PageActions';
import AgentAvatar from '../chat/AgentAvatar';
import { instanceRuntimeLabel } from '../chat/labels';
import { displayInstanceModel, effectiveInstanceModel } from '../chat/runtimeModel';
import type { ProjectSnapshot } from '../chat/types';
import { teamHasAttention, teamHasExecution } from '../conversations/presentation';
import { useTeamOverview } from '../conversations/useTeamOverview';
import type { TeamMember, TeamOverviewItem, TeamWork } from '../conversations/types';
import type { PublishedMaterial } from '../materials/types';
import { useMonitorSearch } from './useMonitorSearch';
import {
  MonitorAgents,
  MonitorBudget,
  MonitorTeamProgress,
  MonitorWorkspaceBreakdown,
  monitorInsightKey,
  summarizeBudgets,
  useGlobalUsageOverview,
  useMonitorInsights,
  type MonitorInsight,
  type MonitorTone,
  type UsageWorkspaceOption,
  type WorkspaceUsageRow,
} from './MonitorInsights';

type HeatmapDayBucket = {
  total: number;
  runs: number;
  answers: number;
  materials: number;
};

type HeatmapCell = {
  key: string;
  dateLabel: string;
  count: number;
  level: 0 | 1 | 2 | 3 | 4;
  future: boolean;
  tooltip: string;
};

type HeatmapWeek = {
  key: string;
  monthLabel: string;
  days: HeatmapCell[];
};

const HEATMAP_WEEKS = 52;

function localDateKey(date: Date): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
}

function parseTimestampMs(raw: number | string | null | undefined): number | null {
  if (typeof raw === 'number') return Number.isFinite(raw) && raw > 0 ? raw : null;
  if (typeof raw === 'string' && /^\d+$/.test(raw.trim())) {
    const parsed = Number(raw.trim());
    return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
  }
  return null;
}

function quantizeHeatmapLevel(count: number, maxCount: number): 0 | 1 | 2 | 3 | 4 {
  if (count <= 0) return 0;
  if (maxCount <= 4) return Math.min(4, count) as 1 | 2 | 3 | 4;
  return Math.min(4, Math.max(1, Math.ceil((count / maxCount) * 4))) as 1 | 2 | 3 | 4;
}

function buildHeatmapTooltip(dateLabel: string, bucket: HeatmapDayBucket | undefined, future: boolean): string {
  if (future) return `${dateLabel} · 未来日期`;
  if (!bucket || bucket.total === 0) return `${dateLabel} · 无活动`;
  const parts: string[] = [];
  if (bucket.runs > 0) parts.push(`运行 ${bucket.runs}`);
  if (bucket.answers > 0) parts.push(`答复 ${bucket.answers}`);
  if (bucket.materials > 0) parts.push(`资料 ${bucket.materials}`);
  return `${dateLabel} · ${bucket.total} 条活动${parts.length ? `（${parts.join(' · ')}）` : ''}`;
}

function MonitorActivityHeatmap({
  teams,
  insights,
  materials,
  defaultOpen = false,
  keyFor = team => team.conversation_id,
  globalScope = false,
}: {
  teams: TeamOverviewItem[];
  insights: Record<string, MonitorInsight>;
  materials: PublishedMaterial[];
  defaultOpen?: boolean;
  keyFor?: (team: TeamOverviewItem) => string;
  globalScope?: boolean;
}) {
  const heatmap = useMemo(() => {
    const buckets = new Map<string, HeatmapDayBucket>();
    const scopedKeys = teams.map(team => keyFor(team));
    const scopedConversationIds = new Set(teams.map(team => team.conversation_id));

    const record = (ms: number | null, kind: 'runs' | 'answers' | 'materials') => {
      if (ms === null) return;
      const date = new Date(ms);
      if (Number.isNaN(date.getTime())) return;
      const key = localDateKey(date);
      const bucket = buckets.get(key) ?? { total: 0, runs: 0, answers: 0, materials: 0 };
      bucket.total += 1;
      bucket[kind] += 1;
      buckets.set(key, bucket);
    };

    for (const key of scopedKeys) {
      const insight = insights[key];
      if (!insight) continue;
      for (const worker of insight.workers ?? []) {
        record(parseTimestampMs(worker.stage?.last_activity_ms), 'runs');
      }
      for (const question of insight.project?.question_history ?? []) {
        for (const answer of question.answers ?? []) {
          record(parseTimestampMs(answer.answered_at_ms), 'answers');
        }
      }
    }

    for (const item of materials) {
      if (!globalScope && scopedConversationIds.size > 0 && !scopedConversationIds.has(item.source_conversation_id)) continue;
      const publishedMs = parseTimestampMs(item.published_at_ms);
      const createdMs = parseTimestampMs(item.material?.created_at_ms);
      record(publishedMs ?? createdMs, 'materials');
    }

    const today = new Date();
    today.setHours(0, 0, 0, 0);
    const todayMs = today.getTime();
    const endOfWeek = new Date(today);
    endOfWeek.setDate(today.getDate() + (6 - today.getDay()));
    const startDate = new Date(endOfWeek);
    startDate.setDate(endOfWeek.getDate() - (HEATMAP_WEEKS * 7 - 1));

    let maxCount = 0;
    let totalEvents = 0;
    let activeDays = 0;
    const cursor = new Date(startDate);
    for (let offset = 0; offset < HEATMAP_WEEKS * 7; offset++) {
      if (cursor.getTime() <= todayMs) {
        const count = buckets.get(localDateKey(cursor))?.total ?? 0;
        if (count > 0) {
          activeDays += 1;
          totalEvents += count;
          if (count > maxCount) maxCount = count;
        }
      }
      cursor.setDate(cursor.getDate() + 1);
    }

    const weeks: HeatmapWeek[] = [];
    let lastShownMonth = -1;
    const walk = new Date(startDate);
    for (let w = 0; w < HEATMAP_WEEKS; w++) {
      const days: HeatmapCell[] = [];
      let monthLabel = '';
      for (let d = 0; d < 7; d++) {
        const cellDate = new Date(walk);
        const key = localDateKey(cellDate);
        const future = cellDate.getTime() > todayMs;
        const bucket = future ? undefined : buckets.get(key);
        const count = bucket?.total ?? 0;
        if (d === 0 && cellDate.getMonth() !== lastShownMonth && (w > 0 || cellDate.getDate() <= 7)) {
          monthLabel = `${cellDate.getMonth() + 1}月`;
          lastShownMonth = cellDate.getMonth();
        }
        days.push({
          key,
          dateLabel: key,
          count,
          level: future ? 0 : quantizeHeatmapLevel(count, maxCount),
          future,
          tooltip: buildHeatmapTooltip(key, bucket, future),
        });
        walk.setDate(walk.getDate() + 1);
      }
      weeks.push({ key: days[0].key, monthLabel, days });
    }

    return { weeks, totalEvents, activeDays };
  }, [teams, insights, materials, keyFor, globalScope]);

  return (
    <details
      className="monitor-heatmap-card"
      open={defaultOpen || heatmap.totalEvents > 0}
      aria-label="近 52 周活动热力图"
    >
      <summary className="monitor-heatmap-header">
        <div className="monitor-heatmap-title">
          <h2><CalendarDays size={14} aria-hidden="true"/>近 52 周活动</h2>
          <span className="monitor-heatmap-summary">
            {heatmap.totalEvents > 0
              ? `${heatmap.totalEvents} 条活动 · 活跃 ${heatmap.activeDays} 天`
              : '暂无活动'}
          </span>
        </div>
        <div className="monitor-heatmap-legend" aria-hidden="true">
          <span>少</span>
          <span className="monitor-heatmap-cell" data-level="0"/>
          <span className="monitor-heatmap-cell" data-level="1"/>
          <span className="monitor-heatmap-cell" data-level="2"/>
          <span className="monitor-heatmap-cell" data-level="3"/>
          <span className="monitor-heatmap-cell" data-level="4"/>
          <span>多</span>
        </div>
      </summary>
      <div className="monitor-heatmap-scroll" role="region" aria-label="52 周每日活动网格" tabIndex={0}>
        <div className="monitor-heatmap-grid">
          <div className="monitor-heatmap-weekdays" aria-hidden="true">
            <span className="monitor-heatmap-month-spacer"/>
            <span/>
            <span>一</span>
            <span/>
            <span>三</span>
            <span/>
            <span>五</span>
            <span/>
          </div>
          <div className="monitor-heatmap-weeks">
            {heatmap.weeks.map(week => (
              <div className="monitor-heatmap-week" key={week.key}>
                <span className="monitor-heatmap-month" aria-hidden="true">{week.monthLabel}</span>
                {week.days.map(day => (
                  <span
                    key={day.key}
                    className="monitor-heatmap-cell"
                    data-level={String(day.level)}
                    data-future={day.future ? 'true' : undefined}
                    title={day.tooltip}
                    aria-label={day.tooltip}
                  />
                ))}
              </div>
            ))}
          </div>
        </div>
      </div>
    </details>
  );
}

export type MonitorFilter = 'all' | 'attention' | 'execution';
export type MonitorAttention = 'questions' | 'approvals' | 'recoveries';
export type UsageScopeMode = 'global' | 'workspace';
type SearchWork = TeamWork & { hasRuns?: boolean };
type Props = {
  api: ApiClient; project: ProjectSnapshot; connected: boolean;
  projects?: readonly UsageWorkspaceOption[];
  initialConversationId?: string; initialFilter?: MonitorFilter;
  initialView?: 'monitor' | 'usage';
  initialUsageScope?: UsageScopeMode;
  onFailure: (error: ApiError) => void;
  onConversation: (conversationId: string) => void;
  onAttention?: (conversationId: string, kind: MonitorAttention) => void;
  onTask: (conversationId: string, taskId: string) => void;
  onSharedMaterials: () => void;
};

const NEXT: Record<TaskStatus, string> = {
  awaiting_authorization: '批准派发', pending_execution: '等待开始', running: '查看执行',
  awaiting_review: '查看提交', needs_attention: '核对问题', paused: '查看暂停原因',
  cancelled: '查看结果', completed: '查看结果',
};

function workTone(status: TaskStatus): MonitorTone {
  if (status === 'running') return 'running';
  if (status === 'needs_attention' || status === 'awaiting_authorization' || status === 'awaiting_review') return 'warning';
  return 'neutral';
}

function teamTone(team: TeamOverviewItem, insight?: MonitorInsight): MonitorTone {
  if (insight?.error || insight?.workers?.some(worker => worker.turn_state === 'failed' || worker.exit === 'failed')) return 'danger';
  if (teamHasAttention(team)) return 'warning';
  if (teamHasExecution(team)) return 'running';
  return 'neutral';
}

function Member({ value, role }: { value: TeamMember; role: string }) {
  const runtime = instanceRuntimeLabel(value); const name = value.label || runtime;
  const resolvedModel = effectiveInstanceModel(value);
  const displayModel = displayInstanceModel(value);
  return <div className="monitor-member"><AgentAvatar runtime={value.runtime}/><div><strong>{name}</strong><span>{role}{name !== runtime && ` · ${runtime}`}</span><small title={resolvedModel ?? undefined}>{value.model ? `配置 ${value.model}` : displayModel}</small></div></div>;
}

function WorkRow({ work, onOpen, disabled }: { work: SearchWork; onOpen: () => void; disabled: boolean }) {
  const runtime = work.assignment ? instanceRuntimeLabel(work.assignment) : '';
  const name = work.assignment?.label || runtime;
  return <button type="button" className="monitor-work-row" data-tone={workTone(work.status)} onClick={onOpen} disabled={disabled} aria-label={`查看任务：${work.title || '未命名任务'}`}>
    <span className="monitor-work-title"><strong>{work.title || '未命名任务'}</strong><span>{work.assignment ? name === runtime ? name : `${name} · ${runtime}` : work.hasRuns ? '已有运行' : '尚未派发'}</span></span>
    <StatusBadge status={work.status}/><span className="monitor-next">{NEXT[work.status]}<ArrowUpRight size={12} aria-hidden="true"/></span>
  </button>;
}

function WorkLine({ team, connected, onConversation, onTask, onAttention, matches, insight, onRetry }: { team: TeamOverviewItem; connected: boolean; onConversation: () => void; onTask: (id: string) => void; onAttention?: (kind: MonitorAttention) => void; matches?: SearchWork[]; insight?: MonitorInsight; onRetry: () => void }) {
  const detail = team.detail;
  const tone = teamTone(team, insight);
  const attention = detail && [
    { icon: CircleHelp, count: detail.attention.questions, label: '待答问题', kind: 'questions' as const, tone: 'warning' as const },
    { icon: ShieldCheck, count: detail.attention.approvals, label: '待审批', kind: 'approvals' as const, tone: 'warning' as const },
    { icon: RefreshCw, count: detail.attention.recoveries, label: '恢复待核对', kind: 'recoveries' as const, tone: 'danger' as const },
  ].filter(item => item.count > 0);
  const statusChipLabel = team.status === 'paused'
    ? '已暂停'
    : !detail
      ? '状态未读取'
      : teamHasExecution(team)
        ? '执行中'
        : teamHasAttention(team)
          ? '待处理'
          : null;
  return <article className={`monitor-line monitor-team-card${teamHasAttention(team) ? ' needs-attention' : ''}`} data-tone={tone} aria-label={team.name}>
    <header><div><h2>{team.name}</h2>{statusChipLabel && <StatusChip tone={team.status === 'paused' ? 'neutral' : tone === 'danger' ? 'red' : teamHasAttention(team) ? 'amber' : teamHasExecution(team) ? 'teal' : 'neutral'}>{statusChipLabel}</StatusChip>}</div><TextButton className="monitor-jump-button" aria-label={`进入对话：${team.name}`} disabled={!connected} onClick={onConversation}>进入对话<ArrowUpRight size={12} aria-hidden="true"/></TextButton></header>
    {detail ? <>
      <MonitorTeamProgress detail={detail}/>
      {!!attention?.length && <div className="monitor-attention">{attention.map(item => <button type="button" key={item.label} data-tone={item.tone} disabled={!connected} onClick={() => onAttention ? onAttention(item.kind) : onConversation()}><item.icon size={12} aria-hidden="true"/><span>{item.label}</span><strong>{item.count}</strong><ArrowUpRight size={12} aria-hidden="true"/></button>)}</div>}
      {team.status === 'paused' && <p className="monitor-paused" data-tone="warning"><Clock3 size={12} aria-hidden="true"/>此对话已暂停，请在对话中恢复。</p>}
      <div className="monitor-work-list">{(matches ?? detail.work).map(work => <WorkRow key={work.task_id} work={work} onOpen={() => onTask(work.task_id)} disabled={!connected}/>)}</div>
      {!matches?.length && !detail.work.length && <p className="monitor-empty-line">{detail.work_total ? '部分任务未列出。' : detail.execution_active ? 'Agent 正在处理，没有未完成任务。' : detail.total_tasks ? '没有未完成任务。' : '还没有任务。'}</p>}
      <MonitorAgents team={team} insight={insight} connected={connected} onTask={onTask} onRetry={onRetry}/>
      <footer><span>{matches ? `匹配 ${matches.length} 项 · 共 ${detail.total_tasks} 项任务` : `${detail.total_tasks} 项任务 · ${detail.task_counts.completed} 已完成`}</span>{!matches && detail.work_total > detail.work.length && <TextButton disabled={!connected} onClick={onConversation}>查看其余 {detail.work_total - detail.work.length} 项工作<ArrowUpRight size={14} aria-hidden="true"/></TextButton>}<details className="monitor-team"><summary><Users size={12} aria-hidden="true"/>{detail.coordinator ? 1 : 0} 位主控 · {detail.collaborators.length} 位执行者<ChevronDown size={16} className="monitor-team-chevron" aria-hidden="true"/></summary><div>{detail.coordinator && <Member value={detail.coordinator} role="主控"/>}{detail.collaborators.map(member => <Member key={member.instance_id} value={member} role="执行者"/>)}{!detail.coordinator && !detail.collaborators.length && <p>尚未配置实例。</p>}</div></details></footer>
    </> : <p className="monitor-empty-line">此对话尚未打开。<TextButton disabled={!connected} onClick={onConversation}>打开并查看<ArrowUpRight size={14} aria-hidden="true"/></TextButton></p>}
  </article>;
}

/** A user-only view over project metadata. Reading it never opens or wakes another conversation. */
export default function MonitorWorkspace({
  api,
  project,
  connected,
  projects,
  initialConversationId,
  initialFilter = 'all',
  initialView = 'monitor',
  initialUsageScope = 'global',
  onFailure,
  onConversation,
  onAttention,
  onTask,
  onSharedMaterials,
}: Props) {
  const isUsageView = initialView === 'usage';
  const globalChoices = useMemo<UsageWorkspaceOption[]>(() => {
    const seen = new Set<string>();
    const list: UsageWorkspaceOption[] = [];
    for (const item of projects ?? []) {
      if (seen.has(item.project_id)) continue;
      seen.add(item.project_id);
      list.push({
        project_id: item.project_id,
        name: item.is_scratch ? (item.name || '独立对话') : item.name,
        workspace: item.workspace,
        is_scratch: item.is_scratch,
      });
    }
    if (!seen.has(project.project_id)) {
      list.unshift({ project_id: project.project_id, name: project.name, workspace: project.workspace, is_scratch: project.is_scratch });
    }
    return list;
  }, [projects, project.project_id, project.name, project.workspace, project.is_scratch]);
  // Standalone chats share the one scratch workspace. Listing it last keeps the
  // global totals, the breakdown rows and the picker on the same set.
  const workspaceChoices = useMemo<UsageWorkspaceOption[]>(
    () => [...globalChoices.filter(item => !item.is_scratch), ...globalChoices.filter(item => item.is_scratch)],
    [globalChoices],
  );

  const [usageScopeMode, setUsageScopeMode] = useState<UsageScopeMode>(initialUsageScope);
  const [selectedWorkspaceId, setSelectedWorkspaceId] = useState(project.project_id);
  const effectiveWorkspaceId = workspaceChoices.some(item => item.project_id === selectedWorkspaceId)
    ? selectedWorkspaceId
    : project.project_id;
  const selectedWorkspace = workspaceChoices.find(item => item.project_id === effectiveWorkspaceId) ?? {
    project_id: project.project_id,
    name: project.name,
    workspace: project.workspace,
  };
  const isGlobalUsage = isUsageView && usageScopeMode === 'global';
  const targetProjectId = isUsageView ? effectiveWorkspaceId : project.project_id;

  const { teams, materials, refresh } = useTeamOverview(api, targetProjectId, connected && !isGlobalUsage, onFailure);
  const globalUsage = useGlobalUsageOverview(api, globalChoices, isGlobalUsage, connected);

  const [conversation, setConversation] = useState(initialConversationId ?? 'all');
  const [filter, setFilter] = useState<MonitorFilter>(initialFilter);
  const [query, setQuery] = useState('');
  const scoped = teams.items.filter(team => conversation === 'all' || team.conversation_id === conversation);
  const insights = useMonitorInsights(api, targetProjectId, scoped, connected, !isGlobalUsage);

  const activeTeams = isGlobalUsage ? globalUsage.teams : scoped;
  const activeInsights = isGlobalUsage ? globalUsage.insights : insights.values;
  const activeMaterials = isGlobalUsage ? globalUsage.materials : materials.items;
  const activeLoaded = isGlobalUsage ? globalUsage.loaded : teams.loaded;
  const activeLoading = isGlobalUsage ? globalUsage.loading : teams.loading;
  const activeUpdatedAt = isGlobalUsage ? globalUsage.updatedAt : teams.updatedAt;
  const activeKeyFor = useMemo(
    () =>
      isGlobalUsage
        ? (team: TeamOverviewItem) => monitorInsightKey(team.project_id, team.conversation_id)
        : (team: TeamOverviewItem) => team.conversation_id,
    [isGlobalUsage],
  );

  const known = activeTeams.filter(team => team.detail);
  const unknown = activeTeams.length - known.length;
  const counts = known.reduce((sum, team) => ({
    running: sum.running + team.detail!.task_counts.running,
    review: sum.review + team.detail!.task_counts.awaiting_review,
    complete: sum.complete + team.detail!.task_counts.completed,
  }), { running: 0, review: 0, complete: 0 });
  const attention = activeTeams.filter(teamHasAttention).length;

  const workspaceRows = useMemo<WorkspaceUsageRow[]>(() => {
    if (!isGlobalUsage) return [];
    return workspaceChoices.map(ws => {
      const wsTeams = globalUsage.teams.filter(team => team.project_id === ws.project_id);
      const budgets = wsTeams.flatMap(team => {
        const budget = globalUsage.insights[monitorInsightKey(team.project_id, team.conversation_id)]?.project?.reported_budget;
        return budget ? [budget] : [];
      });
      return {
        projectId: ws.project_id,
        name: ws.name,
        isScratch: !!ws.is_scratch,
        loaded: globalUsage.loaded,
        conversationCount: wsTeams.length,
        reportedCount: budgets.length,
        missingCount: wsTeams.length - budgets.length,
        summary: summarizeBudgets(budgets),
        error: globalUsage.workspaceErrors[ws.project_id] ?? '',
      };
    });
  }, [isGlobalUsage, workspaceChoices, globalUsage.loaded, globalUsage.teams, globalUsage.insights, globalUsage.workspaceErrors]);

  const needle = query.trim().toLocaleLowerCase();
  const search = useMonitorSearch(api, targetProjectId, scoped, !isGlobalUsage && !!needle, connected);
  const taskMatches = new Map<string, SearchWork[]>();
  const rank = (team: TeamOverviewItem) => teamHasAttention(team) ? 0 : teamHasExecution(team) ? 1 : team.detail ? 2 : 3;
  const visible = scoped.filter(team => {
    if (filter === 'attention' && !teamHasAttention(team) || filter === 'execution' && !teamHasExecution(team)) return false;
    const members = [team.detail?.coordinator, ...team.detail?.collaborators ?? []].filter(member => !!member);
    if (!needle || [team.name, ...members.flatMap(member => [member.label, member.runtime, member.model ?? ''])].join(' ').toLocaleLowerCase().includes(needle)) return true;
    const read = search.tasks[team.conversation_id];
    const matches: SearchWork[] = read ? read.items.filter(task => `${task.current_revision.requirements.goal}\n${task.current_revision.requirements.work_scope}\n${task.id}`.toLocaleLowerCase().includes(needle)).map(task => ({ task_id: task.id, title: task.current_revision.requirements.goal, status: task.status, hasRuns: task.run_count > 0, assignment: team.detail?.work.find(work => work.task_id === task.id)?.assignment ?? null })) : (team.detail?.work ?? []).filter(work => `${work.title}\n${work.task_id}`.toLocaleLowerCase().includes(needle));
    taskMatches.set(team.conversation_id, matches);
    return matches.length > 0;
  }).sort((a, b) => rank(a) - rank(b));

  const metric = (value: number) => activeLoaded && known.length ? value : '—';
  const canNavigateToWorkspace = !isUsageView || effectiveWorkspaceId === project.project_id;
  const globalErrorCount = Object.keys(globalUsage.workspaceErrors).length;
  const globalErrorDetail = Object.entries(globalUsage.workspaceErrors).map(([id, message]) => `${workspaceChoices.find(item => item.project_id === id)?.name || id}：${message}`).join('\n');
  const globalMaterialErrorCount = Object.keys(globalUsage.materialErrors).length;

  return <section className="monitor-workspace" data-view={initialView} data-usage-scope={isUsageView ? usageScopeMode : undefined} aria-label={isUsageView ? '用量统计' : '监控工作台'}>
    <header className="monitor-heading">
      <h1 className="sr-only">{isUsageView ? '用量统计' : '监控工作台'}</h1>
      <div className="monitor-toolbar">
        {isUsageView ? (
          <>
            <div className="monitor-scope-mode segmented" role="group" aria-label="统计范围模式">
              <button
                type="button"
                aria-pressed={usageScopeMode === 'global'}
                onClick={() => setUsageScopeMode('global')}
              >
                全局
              </button>
              <button
                type="button"
                aria-pressed={usageScopeMode === 'workspace'}
                onClick={() => setUsageScopeMode('workspace')}
              >
                选择工作区
              </button>
            </div>
            {usageScopeMode === 'workspace' && (
              <div className="monitor-usage-pickers">
                <label className="monitor-scope">
                  <span>工作区</span>
                  <select
                    aria-label="选择统计工作区"
                    value={effectiveWorkspaceId}
                    onChange={event => {
                      setSelectedWorkspaceId(event.target.value);
                      setConversation('all');
                    }}
                  >
                    {workspaceChoices.map(item => (
                      <option key={item.project_id} value={item.project_id}>{item.name}</option>
                    ))}
                  </select>
                </label>
                <label className="monitor-scope">
                  <span>对话</span>
                  <select
                    aria-label="选择统计对话"
                    value={conversation}
                    onChange={event => setConversation(event.target.value)}
                  >
                    <option value="all">全部对话</option>
                    {teams.items.map(team => (
                      <option key={team.conversation_id} value={team.conversation_id}>{team.name}</option>
                    ))}
                  </select>
                </label>
              </div>
            )}
            <div className="monitor-toolbar-spacer"/>
          </>
        ) : (
          <>
            <label className="monitor-scope">查看范围<select aria-label="监控对话范围" value={conversation} onChange={event => setConversation(event.target.value)}><option value="all">当前工作区 · 全部对话</option>{teams.items.map(team => <option key={team.conversation_id} value={team.conversation_id}>{team.name}</option>)}</select></label>
            <label className="monitor-search"><Search size={16}/><input type="search" aria-label="搜索工作、对话或 Agent" placeholder="搜索工作、对话或 Agent" value={query} onChange={event => setQuery(event.target.value)}/></label>
          </>
        )}
        <PageActions>
          <IconButton
            label="刷新状态"
            icon={<RefreshCw size={16}/>}
            busy={activeLoading}
            disabled={!connected || activeLoading}
            onClick={() => {
              if (isGlobalUsage) {
                globalUsage.retry();
              } else {
                refresh();
                search.retry();
                insights.retry();
              }
            }}
          />
        </PageActions>
      </div>
    </header>
    <div className="monitor-body">
      {!connected && <Notice tone="warning">连接已中断，显示上次读取的内容。</Notice>}
      {!isGlobalUsage && teams.error && <ErrorNotice tone="warning" summary={teams.loaded ? '工作状态未刷新，请重试。' : '工作状态没有载入，请重试。'} detail={teams.error} action={<TextButton disabled={!connected || teams.loading} onClick={refresh}>重新读取</TextButton>}/>}
      {isGlobalUsage && globalErrorCount > 0 && <ErrorNotice tone="warning" summary={`${globalErrorCount} 个工作区没有载入，未计入合计。`} detail={globalErrorDetail} action={<TextButton disabled={!connected || globalUsage.loading} onClick={globalUsage.retry}>重新读取</TextButton>}/>}
      {isGlobalUsage && globalMaterialErrorCount > 0 && <Notice tone="warning" compact>{globalMaterialErrorCount} 个工作区的共享资料没有载入，热力图可能不全。<TextButton disabled={!connected || globalUsage.loading} onClick={globalUsage.retry}>重试</TextButton></Notice>}
      {isGlobalUsage && !globalUsage.loaded && globalUsage.loading && <InlineLoading>正在汇总用量…</InlineLoading>}
      {isUsageView && (
        <div className="monitor-usage-hero">
          <MonitorBudget
            teams={activeTeams}
            values={activeInsights}
            connected={connected}
            onRetry={isGlobalUsage ? globalUsage.retry : insights.retry}
            title={isGlobalUsage ? '全局用量汇总' : `${selectedWorkspace.name} · 用量汇总`}
            subtitle={isGlobalUsage ? undefined : (conversation === 'all' ? '该工作区全部对话' : teams.items.find(item => item.conversation_id === conversation)?.name ?? '所选对话')}
            keyFor={activeKeyFor}
          />
        </div>
      )}
      {isGlobalUsage && (
        <MonitorWorkspaceBreakdown
          rows={workspaceRows}
          onInspectWorkspace={id => {
            setSelectedWorkspaceId(id);
            setConversation('all');
            setUsageScopeMode('workspace');
          }}
        />
      )}
      {isUsageView && (
        <MonitorActivityHeatmap
          teams={activeTeams}
          insights={activeInsights}
          materials={activeMaterials}
          keyFor={activeKeyFor}
          globalScope={isGlobalUsage}
          defaultOpen
        />
      )}
      <div className="monitor-summary"><div className="monitor-metrics" aria-label="已读取工作统计">
        <div className="monitor-metric-card" data-metric="running" data-active={activeLoaded && counts.running > 0 ? 'true' : undefined}>
          <span className="monitor-metric-label"><span className="monitor-metric-icon" aria-hidden="true"><Activity size={12}/></span>执行中任务</span>
          <strong>{metric(counts.running)}</strong>
        </div>
        <div className={`monitor-metric-card${attention ? ' has-attention' : ''}`} data-metric="attention" data-active={activeLoaded && attention > 0 ? 'true' : undefined}>
          <span className="monitor-metric-label"><span className="monitor-metric-icon" aria-hidden="true"><CircleHelp size={12}/></span>需处理对话</span>
          <strong>{activeLoaded ? attention : '—'}</strong>
        </div>
        <div className="monitor-metric-card" data-metric="review" data-active={activeLoaded && counts.review > 0 ? 'true' : undefined}>
          <span className="monitor-metric-label"><span className="monitor-metric-icon" aria-hidden="true"><ClipboardList size={12}/></span>待验收任务</span>
          <strong>{metric(counts.review)}</strong>
        </div>
        <div className="monitor-metric-card" data-metric="complete" data-active={activeLoaded && counts.complete > 0 ? 'true' : undefined}>
          <span className="monitor-metric-label"><span className="monitor-metric-icon" aria-hidden="true"><Check size={12}/></span>已完成任务</span>
          <strong>{metric(counts.complete)}</strong>
        </div>
      </div>
      <div className="monitor-freshness" role="status"><span>{activeUpdatedAt ? `更新于 ${new Date(activeUpdatedAt).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })}` : '尚未读取工作状态'}{activeLoading && ' · 刷新中'}</span>{unknown > 0 && <span>{unknown} 个对话未打开，未计入统计。</span>}</div></div>
      {!isUsageView && <MonitorActivityHeatmap teams={scoped} insights={insights.values} materials={materials.items}/>}
      {!isGlobalUsage && (
        <div className="monitor-columns"><div className="monitor-primary"><div className="monitor-filters segmented" role="group" aria-label="筛选监控工作">{([{ id: 'all', label: '全部工作' }, { id: 'attention', label: '需要处理' }, { id: 'execution', label: '正在执行' }] as const).map(item => <button type="button" key={item.id} aria-pressed={filter === item.id} onClick={() => setFilter(item.id)}>{item.label}</button>)}</div>
          {!teams.loaded && teams.loading && <InlineLoading>正在读取工作状态…</InlineLoading>}
          {search.loading && <InlineLoading>正在搜索任务…</InlineLoading>}
          {search.errors.length > 0 && <Notice tone="warning" compact>部分任务未读取，搜索结果不完整。<TextButton disabled={!connected || search.loading} onClick={search.retry}>重试搜索</TextButton></Notice>}
          <div className="monitor-lines">{visible.map(team => <WorkLine key={team.conversation_id} team={team} connected={connected && canNavigateToWorkspace} matches={taskMatches.get(team.conversation_id)} insight={insights.values[team.conversation_id]} onRetry={insights.retry} onConversation={() => onConversation(team.conversation_id)} onAttention={onAttention ? kind => onAttention(team.conversation_id, kind) : undefined} onTask={id => onTask(team.conversation_id, id)}/>)}</div>
          {teams.loaded && !visible.length && !search.loading && !search.errors.length && <EmptyState title={needle || filter !== 'all' || conversation !== 'all' ? '没有符合筛选的工作' : '还没有对话'} compact action={(needle || filter !== 'all' || conversation !== 'all') ? <Button size="sm" onClick={() => { setQuery(''); setFilter('all'); setConversation('all'); }}>查看全部工作</Button> : undefined}/>}
        </div><aside className="monitor-secondary" aria-label="资源与用量概览">
          <section><h2><Library size={12}/>共享成果</h2><p>{materials.loaded ? `${materials.items.length} 个已发布版本` : materials.loading ? '正在读取…' : '尚未读取'}</p>{materials.error && <ErrorNotice compact tone="warning" summary="共享成果没有载入，请重试。" detail={materials.error}/>}<Button size="sm" disabled={!connected || !canNavigateToWorkspace} onClick={onSharedMaterials}>浏览与导入<ArrowUpRight size={14}/></Button></section>
          {!isUsageView && <MonitorBudget teams={scoped} values={insights.values} connected={connected} onRetry={insights.retry}/>}
        </aside></div>
      )}
    </div>
  </section>;
}
