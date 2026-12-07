import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowUpRight } from 'lucide-react';
import { type ApiClient, ApiError, asApiError } from '../api';
import { mapWithConcurrency, usePushDrivenRefresh } from '../events/serviceEventStream';
import { Notice, StatusChip, TextButton } from '../ui';
import AgentAvatar from '../chat/AgentAvatar';
import type { ProjectSnapshot, ReportedBudgetStatus, WorkerCard } from '../chat/types';
import { workerState } from '../chat/workerState';
import type { TeamDetail, TeamOverviewItem } from '../conversations/types';
import { formatUsd, sumUsd } from '../pricing/money';

export type MonitorTone = 'running' | 'warning' | 'danger' | 'neutral';
export type MonitorInsight = { project?: ProjectSnapshot; workers?: WorkerCard[]; error: string };
export type UsageWorkspaceOption = { project_id: string; name: string; workspace?: string; is_scratch?: boolean };
export type WorkspaceUsageRow = {
  projectId: string;
  name: string;
  /** The shared scratch workspace that holds standalone chats. */
  isScratch?: boolean;
  loaded: boolean;
  conversationCount: number;
  reportedCount: number;
  missingCount: number;
  summary: ReturnType<typeof summarizeBudgets>;
  error: string;
};

export function monitorInsightKey(projectId: string, conversationId: string): string {
  return `${projectId}:${conversationId}`;
}

const MONITOR_CONCURRENCY = 4;

/** Reads only already-open conversations. No open, resume, input, or private feed requests. */
export function useMonitorInsights(api: ApiClient, projectId: string, teams: TeamOverviewItem[], connected: boolean, enabled = true) {
  const key = JSON.stringify(teams.filter(team => team.detail !== null).map(team => team.conversation_id));
  const ids = useMemo(() => JSON.parse(key) as string[], [key]);
  const [read, setRead] = useState<{ api: ApiClient; projectId: string; values: Record<string, MonitorInsight> } | null>(null);
  const [revision, setRevision] = useState(0);
  const generationRef = useRef(0);
  const readingRef = useRef(false);

  const active = enabled && connected && ids.length > 0;
  const refresh = useCallback(async () => {
    if (!active || readingRef.current || document.visibilityState === 'hidden') return;
    const expected = generationRef.current;
    readingRef.current = true;
    try {
      const entries = await mapWithConcurrency(ids, MONITOR_CONCURRENCY, async id => {
        const client = api.forConversation(projectId, id);
        const [snapshot, workers] = await Promise.allSettled([client.project(projectId), client.workers(projectId)]);
        let project: ProjectSnapshot | undefined; let error = '';
        if (snapshot.status === 'fulfilled') {
          if (snapshot.value.project_id === projectId && snapshot.value.conversation_id === id) project = snapshot.value;
          else error = new ApiError('conversation_scope_mismatch', '返回状态不属于所选对话。', 409).message;
        } else error = asApiError(snapshot.reason).message;
        if (workers.status === 'rejected') error ||= asApiError(workers.reason).message;
        return [id, { project, workers: workers.status === 'fulfilled' ? workers.value.items : undefined, error }] as const;
      });
      if (generationRef.current === expected) {
        setRead({ api, projectId, values: Object.fromEntries(entries) });
      }
    } finally {
      if (generationRef.current === expected) readingRef.current = false;
    }
  }, [api, projectId, ids, active, revision]);

  useEffect(() => {
    generationRef.current += 1;
    readingRef.current = false;
    return () => {
      generationRef.current += 1;
      readingRef.current = false;
    };
  }, [refresh, active]);

  usePushDrivenRefresh({
    enabled: active,
    scopeKey: refresh,
    onRefresh: refresh,
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 2000,
    liveFallbackMs: null,
    fallbackMs: 45_000,
  });

  return { values: read?.api === api && read.projectId === projectId ? read.values : {}, retry: () => setRevision(value => value + 1) };
}

/** Read-only aggregation across all registered workspaces for Global Usage mode. Never opens closed conversations. */
export function useGlobalUsageOverview(
  api: ApiClient,
  workspaces: readonly UsageWorkspaceOption[],
  enabled: boolean,
  connected: boolean,
) {
  const workspaceKey = JSON.stringify(workspaces.map(item => [item.project_id, item.name]));
  const workspaceList = useMemo(() => JSON.parse(workspaceKey) as [string, string][], [workspaceKey]);
  const [state, setState] = useState<{
    api: ApiClient;
    key: string;
    teams: TeamOverviewItem[];
    insights: Record<string, MonitorInsight>;
    materials: import('../materials/types').PublishedMaterial[];
    workspaceErrors: Record<string, string>;
    materialErrors: Record<string, string>;
    loaded: boolean;
    loading: boolean;
    updatedAt: number | null;
  }>({
    api,
    key: '',
    teams: [],
    insights: {},
    materials: [],
    workspaceErrors: {},
    materialErrors: {},
    loaded: false,
    loading: false,
    updatedAt: null,
  });
  const [revision, setRevision] = useState(0);
  const generationRef = useRef(0);
  const readingRef = useRef(false);

  const active = enabled && connected && workspaceList.length > 0;
  const refresh = useCallback(async () => {
    if (!active || readingRef.current || document.visibilityState === 'hidden') return;
    const expected = generationRef.current;
    readingRef.current = true;
    setState(previous => ({ ...previous, loading: true }));
    const nextTeams: TeamOverviewItem[] = [];
    const nextInsights: Record<string, MonitorInsight> = {};
    const nextMaterials: import('../materials/types').PublishedMaterial[] = [];
    const nextErrors: Record<string, string> = {};
    const nextMaterialErrors: Record<string, string> = {};
    const openTeamWork: Array<{ projectId: string; item: TeamOverviewItem }> = [];

    try {
      await mapWithConcurrency(workspaceList, MONITOR_CONCURRENCY, async ([projectId]) => {
        if (generationRef.current !== expected) return;
        const [overviewResult, materialsResult] = await Promise.allSettled([
          api.teamOverview(projectId),
          api.publishedMaterials(projectId),
        ]);
        if (generationRef.current !== expected) return;
        if (materialsResult.status === 'fulfilled') {
          nextMaterials.push(...materialsResult.value.items);
        } else {
          nextMaterialErrors[projectId] = asApiError(materialsResult.reason).message;
        }
        if (overviewResult.status === 'rejected') {
          nextErrors[projectId] = asApiError(overviewResult.reason).message;
          return;
        }
        const overview = overviewResult.value;
        if (overview.project_id !== projectId || overview.items.some(item => item.project_id !== projectId)) {
          nextErrors[projectId] = new ApiError('project_scope_mismatch', '返回的团队概览不属于该工作区。', 409).message;
          return;
        }
        nextTeams.push(...overview.items);
        for (const item of overview.items) {
          if (item.detail !== null) {
            openTeamWork.push({ projectId, item });
          }
        }
      });

      await mapWithConcurrency(openTeamWork, MONITOR_CONCURRENCY, async ({ projectId, item }) => {
        if (generationRef.current !== expected) return;
        const client = api.forConversation(projectId, item.conversation_id);
        const [snapshot, workers] = await Promise.allSettled([client.project(projectId), client.workers(projectId)]);
        let project: ProjectSnapshot | undefined;
        let error = '';
        if (snapshot.status === 'fulfilled') {
          if (snapshot.value.project_id === projectId && snapshot.value.conversation_id === item.conversation_id) {
            project = snapshot.value;
          } else {
            error = new ApiError('conversation_scope_mismatch', '返回状态不属于所选对话。', 409).message;
          }
        } else {
          error = asApiError(snapshot.reason).message;
        }
        if (workers.status === 'rejected') error ||= asApiError(workers.reason).message;
        nextInsights[monitorInsightKey(projectId, item.conversation_id)] = {
          project,
          workers: workers.status === 'fulfilled' ? workers.value.items : undefined,
          error,
        };
      });

      if (generationRef.current === expected) {
        setState({
          api,
          key: workspaceKey,
          teams: nextTeams,
          insights: nextInsights,
          materials: nextMaterials,
          workspaceErrors: nextErrors,
          materialErrors: nextMaterialErrors,
          loaded: true,
          loading: false,
          updatedAt: Date.now(),
        });
      }
    } finally {
      if (generationRef.current === expected) readingRef.current = false;
    }
  }, [api, workspaceKey, workspaceList, active, revision]);

  useEffect(() => {
    generationRef.current += 1;
    readingRef.current = false;
    return () => {
      generationRef.current += 1;
      readingRef.current = false;
    };
  }, [refresh, active]);

  usePushDrivenRefresh({
    enabled: active,
    scopeKey: refresh,
    onRefresh: refresh,
    topics: ['conversation', 'projects'],
    debounceMs: 2000,
    liveFallbackMs: null,
    fallbackMs: 45_000,
  });

  const current = state.api === api && state.key === workspaceKey;
  return {
    teams: current ? state.teams : [],
    insights: current ? state.insights : {},
    materials: current ? state.materials : [],
    workspaceErrors: current ? state.workspaceErrors : {},
    materialErrors: current ? state.materialErrors : {},
    loaded: current ? state.loaded : false,
    loading: enabled && connected ? (current ? state.loading : true) : false,
    updatedAt: current ? state.updatedAt : null,
    retry: () => setRevision(value => value + 1),
  };
}

const PROCESS = { starting: '正在启动', ready: '等待输入', running: '执行中', restarting: '重新加载中', stopping: '停止中', needs_attention: '待核对', not_started: '尚未启动' };
function coordinatorLabel(project?: ProjectSnapshot) {
  if (!project) return '状态未读取';
  if (project.status === 'paused') return '推进已暂停';
  if (project.pending_questions.some(item => !item.task_id && item.answer === null && !item.closed_reason)) return '等待答复';
  if (project.pending_approvals.some(item => !item.task_id)) return '等待审批';
  if (project.recovery || project.handoff_pending || project.status === 'needs_attention') return '待核对';
  return project.coordinator_process ? PROCESS[project.coordinator_process.state] : project.coordinator?.session_id ? '会话已登记' : '尚未启动';
}

function coordinatorTone(project?: ProjectSnapshot): MonitorTone {
  if (!project) return 'neutral';
  if (project.recovery || project.handoff_pending || project.status === 'needs_attention') return 'warning';
  if (project.pending_questions.some(item => !item.task_id && item.answer === null && !item.closed_reason)) return 'warning';
  if (project.pending_approvals.some(item => !item.task_id)) return 'warning';
  if (project.coordinator_process?.state === 'running') return 'running';
  return 'neutral';
}

function workerRowTone(worker: WorkerCard, chipTone: ReturnType<typeof workerState>['tone']): MonitorTone {
  if (worker.turn_state === 'failed' || worker.exit === 'failed') return 'danger';
  if (chipTone === 'amber') return 'warning';
  if (chipTone === 'teal') return 'running';
  return 'neutral';
}

/** CSP-safe SVG segmented bar showing completed, running, and attention task proportions. */
export function MonitorTeamProgress({ detail }: { detail: TeamDetail }) {
  if (detail.total_tasks <= 0) return null;
  const completed = detail.task_counts.completed;
  const running = detail.task_counts.running;
  const attention = detail.task_counts.needs_attention + detail.task_counts.awaiting_authorization + detail.task_counts.awaiting_review;
  const total = Math.max(detail.total_tasks, completed + running + attention, 1);
  const completedW = Math.round((completed / total) * 10000) / 100;
  const runningW = Math.min(100 - completedW, Math.round((running / total) * 10000) / 100);
  const attentionW = Math.min(100 - completedW - runningW, Math.round((attention / total) * 10000) / 100);
  const pct = Math.round((completed / total) * 100);
  const hasLegend = completed > 0 || running > 0 || attention > 0;
  return <div className="monitor-progress" aria-label={`任务进度：已完成 ${completed} / ${detail.total_tasks}（${pct}%）`}>
    <div className="monitor-progress-bar">
      <svg className="monitor-progress-svg" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true" focusable="false">
        <rect className="monitor-progress-track" x={0} y={0} width={100} height={6}/>
        {completedW > 0 && <rect className="monitor-progress-seg is-complete" x={0} y={0} width={completedW} height={6}/>}
        {runningW > 0 && <rect className="monitor-progress-seg is-running" x={completedW} y={0} width={runningW} height={6}/>}
        {attentionW > 0 && <rect className="monitor-progress-seg is-attention" x={completedW + runningW} y={0} width={attentionW} height={6}/>}
      </svg>
    </div>
    <div className="monitor-progress-meta">
      <span className="monitor-progress-pct">{pct}%</span>
      {hasLegend && <span className="monitor-progress-legend">
        {completed > 0 && <span className="monitor-legend-item is-complete"><i aria-hidden="true"/>已完成 {completed}</span>}
        {running > 0 && <span className="monitor-legend-item is-running"><i aria-hidden="true"/>执行中 {running}</span>}
        {attention > 0 && <span className="monitor-legend-item is-attention"><i aria-hidden="true"/>待关注 {attention}</span>}
      </span>}
    </div>
  </div>;
}

export function MonitorAgents({ team, insight, connected, onTask, onRetry }: { team: TeamOverviewItem; insight?: MonitorInsight; connected: boolean; onTask: (id: string) => void; onRetry: () => void }) {
  const detail = team.detail; if (!detail) return null;
  const activeWorkers = insight?.workers?.filter(worker => worker.instance_id && worker.run_id && worker.status !== 'completed' && worker.status !== 'cancelled' && worker.status !== 'withdrawn') ?? [];
  const idle = detail.collaborators.filter(member => !activeWorkers.some(worker => worker.instance_id === member.instance_id));
  const coordTone = coordinatorTone(insight?.project);
  const coordLabel = coordinatorLabel(insight?.project);
  return <section className="monitor-agent-activity" aria-label={`${team.name}的 Agent 状态`}>
    {detail.coordinator && <div className="monitor-agent-row" data-tone={coordTone}><AgentAvatar runtime={detail.coordinator.runtime}/><strong>{detail.coordinator.label}</strong><span>主控</span>{coordTone === 'neutral' ? <span className="monitor-agent-quiet-state">{coordLabel}</span> : <StatusChip tone={coordTone === 'running' ? 'teal' : 'amber'}>{coordLabel}</StatusChip>}</div>}
    {activeWorkers.map(worker => { const member = detail.collaborators.find(item => item.instance_id === worker.instance_id); const state = workerState(worker); const rowTone = workerRowTone(worker, state.tone); return <button type="button" className="monitor-agent-row" data-tone={rowTone} key={`${worker.task_id}:${worker.run_id}`} disabled={!connected} onClick={() => onTask(worker.task_id)} aria-label={`查看 ${worker.label} 的任务：${worker.current_goal || worker.goal}`}><AgentAvatar runtime={member?.runtime}/><strong>{worker.label}</strong><span title={worker.current_goal || worker.goal}>{worker.current_goal || worker.goal}</span><StatusChip tone={state.tone}>{state.label}</StatusChip><ArrowUpRight size={12} className="monitor-agent-jump" aria-hidden="true"/></button>; })}
    {!!idle.length && <p>{idle.map(member => member.label).join('、')} · {insight?.workers ? '空闲' : '状态未读取'}</p>}
    {insight?.error && <p className="monitor-read-error" data-tone="danger">运行信息未完整读取<TextButton disabled={!connected} onClick={onRetry}>重试</TextButton></p>}
  </section>;
}

/** Exact decimal USD arithmetic; estimates and native reports stay separate, limits never add across teams. */
export function summarizeBudgets(budgets: ReportedBudgetStatus[]) {
  const tokensRaw = budgets.reduce((sum, item) => sum + BigInt(item.reported_tokens), 0n);
  return {
    tokensRaw,
    tokens: tokensRaw.toLocaleString(),
    nativeCost: sumUsd(...budgets.map(item => item.reported_cost_usd)),
    estimate: sumUsd(...budgets.map(item => item.estimated_cost_usd ?? '0')),
    estimated: budgets.reduce((sum, item) => sum + (item.estimated_cost_turns ?? 0), 0),
    unknownTokens: budgets.reduce((sum, item) => sum + item.unknown_token_turns, 0),
    unknownCost: budgets.reduce((sum, item) => sum + item.unknown_cost_turns - (item.estimated_cost_turns ?? 0), 0),
    inFlight: budgets.reduce((sum, item) => sum + item.in_flight_turns, 0),
    unrecorded: budgets.reduce((sum, item) => sum + item.unrecorded_turns, 0),
  };
}

export function MonitorBudget({
  teams,
  values,
  connected,
  onRetry,
  title = '所选范围用量',
  subtitle,
  keyFor = team => team.conversation_id,
}: {
  teams: TeamOverviewItem[];
  values: Record<string, MonitorInsight>;
  connected: boolean;
  onRetry: () => void;
  title?: string;
  subtitle?: string;
  keyFor?: (team: TeamOverviewItem) => string;
}) {
  const budgets = teams.flatMap(team => {
    const budget = values[keyFor(team)]?.project?.reported_budget;
    return budget ? [budget] : [];
  });
  const total = summarizeBudgets(budgets); const missing = teams.length - budgets.length;
  const failed = teams.some(team => values[keyFor(team)]?.error);
  const qualifiers = [
    total.inFlight > 0 ? `在途 ${total.inFlight} 轮` : null,
    total.unknownTokens > 0 ? `token 未知 ${total.unknownTokens} 轮` : null,
    total.unknownCost > 0 ? `费用未知 ${total.unknownCost} 轮` : null,
  ].filter(Boolean);
  return <section className="monitor-budget" aria-label={title}>
    <div className="monitor-budget-header">
      <h2>{title}</h2>
      <p>{subtitle ? `${subtitle} · ` : ''}{teams.length} 个对话 · {budgets.length} 份报告</p>
    </div>
    <dl><div><dt>已报告 token</dt><dd>{budgets.length ? total.tokens : '—'}</dd></div><div><dt>原生费用</dt><dd title={budgets.length ? `$${total.nativeCost} USD` : undefined}>{budgets.length ? formatUsd(total.nativeCost) : '—'}</dd></div>{total.estimated > 0 && <div><dt>估算费用 · {total.estimated} 轮</dt><dd title={`$${total.estimate} USD`}>{formatUsd(total.estimate)}</dd></div>}</dl>
    {budgets.length > 0 && qualifiers.length > 0 && <p>{qualifiers.join(' · ')}</p>}
    {total.unrecorded > 0 && <p>另有 {total.unrecorded} 轮尚未记录用量。</p>}
    {missing > 0 && <p>{missing} 个对话尚无可用报告，未计入合计。</p>}
    {failed && <Notice compact tone="warning">部分用量未读取。<TextButton disabled={!connected} onClick={onRetry}>重试</TextButton></Notice>}
  </section>;
}

export function MonitorWorkspaceBreakdown({
  rows,
  onInspectWorkspace,
}: {
  rows: readonly WorkspaceUsageRow[];
  onInspectWorkspace: (projectId: string) => void;
}) {
  if (rows.length === 0) return null;
  const totalTokens = rows.reduce(
    (sum, row) => sum + (row.loaded && row.reportedCount > 0 ? row.summary.tokensRaw : 0n),
    0n,
  );
  return (
    <section className="monitor-workspace-breakdown" aria-label="各工作区用量明细">
      <header className="monitor-breakdown-head">
        <h2>各工作区用量明细</h2>
        <span>{rows.filter(row => !row.isScratch).length} 个工作区{rows.some(row => row.isScratch) ? ' · 含独立对话' : ''}</span>
      </header>
      <div className="monitor-breakdown-list" role="list">
        {rows.map(row => {
          const sharePct =
            totalTokens > 0n && row.loaded && row.reportedCount > 0 && row.summary.tokensRaw > 0n
              ? Math.max(1.5, Math.min(100, Number((row.summary.tokensRaw * 1000n) / totalTokens) / 10))
              : 0;
          return (
            <div className="monitor-breakdown-row" role="listitem" key={row.projectId}>
              <div className="monitor-breakdown-name">
                <strong>{row.name}</strong>
                <span>
                  {row.error
                    ? '没有载入'
                    : !row.loaded
                      ? '正在读取…'
                      : `${row.conversationCount} 个对话 · ${row.reportedCount} 份报告${row.missingCount > 0 ? `（${row.missingCount} 个未计入）` : ''}`}
                </span>
                {totalTokens > 0n && row.loaded && !row.error && (
                  <svg
                    className="monitor-breakdown-bar"
                    viewBox="0 0 100 3"
                    preserveAspectRatio="none"
                    aria-hidden="true"
                    focusable="false"
                  >
                    <rect className="monitor-breakdown-bar-track" x={0} y={0} width={100} height={3} rx={1.5}/>
                    {sharePct > 0 && (
                      <rect className="monitor-breakdown-bar-fill" x={0} y={0} width={sharePct} height={3} rx={1.5}/>
                    )}
                  </svg>
                )}
              </div>
              <div className="monitor-breakdown-metrics">
                <span><em>Token</em><strong>{row.loaded && row.reportedCount > 0 ? row.summary.tokens : '—'}</strong></span>
                <span><em>原生费用</em><strong title={row.loaded && row.reportedCount > 0 ? `$${row.summary.nativeCost} USD` : undefined}>{row.loaded && row.reportedCount > 0 ? formatUsd(row.summary.nativeCost) : '—'}</strong></span>
              </div>
              <TextButton
                className="monitor-breakdown-action"
                aria-label={`切换统计范围到${row.isScratch ? '' : '工作区：'}${row.name}`}
                onClick={() => onInspectWorkspace(row.projectId)}
              >
                {row.isScratch ? '仅看独立对话' : '仅看此工作区'}
                <ArrowUpRight size={12} aria-hidden="true"/>
              </TextButton>
            </div>
          );
        })}
      </div>
    </section>
  );
}
