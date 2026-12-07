import { Activity, ChevronDown } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { ApiClient, newId } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import { useNativeMcpMode } from '../resources/useNativeMcpMode';
import { IconButton, TextButton } from '../ui';
import AgentAvatar from './AgentAvatar';
import MemberModelChoice, { modelChoiceNote } from './MemberModelChoice';
import { effectiveInstanceModel } from './runtimeModel';
import { LOGIN_METHOD, loginCommand, loginHint } from './transcript/presentation';
import type { LoginStatus, ProjectSnapshot, RuntimeOption, Team, TeamMember } from './types';

/** The Agents a first message registers by itself: found, verified in both roles, and unambiguous to start. */
const joins = (item: RuntimeOption) => !item.custom && item.detection.status === 'found'
  && (item.launch.state === 'dedicated' || item.launch.state === 'launchable' && item.launch.verified && item.detection.count === 1);

type Tone = 'busy' | 'ok' | 'warn';
type Row = { id: string; runtime: string; name: string; detail: string; state: string; tone?: Tone; hint?: string; checking?: boolean; checkable?: boolean; member?: TeamMember };

/** "Not logged in" comes only from the Agent's own status command; no model request was made to learn it. */
const loggedOut = (runtime: string): Pick<Row, 'state' | 'tone' | 'hint'> => ({
  state: '需登录', tone: 'warn',
  hint: `${loginHint(runtime)}（${loginCommand(runtime)}）登录后点“测试连通性”确认。`,
});
const loginKind = (login: LoginStatus) => login.method ? `（${LOGIN_METHOD[login.method]}）` : '';

/** What the roster says about one member, most pressing first. */
function condition(member: TeamMember): Pick<Row, 'state' | 'tone' | 'hint'> {
  if (member.active_runs > 0) return { state: member.available ? (member.active_runs > 1 ? `${member.active_runs} 项进行中` : '进行中') : `暂不可用 · ${member.active_runs} 项进行中`, tone: member.available ? 'busy' : 'warn',
    hint: member.available ? undefined : '已有任务仍归属这位助手，暂不接新任务。' };
  if (!member.available) return { state: '暂不可用', tone: 'warn' };
  if (member.checking) return { state: '检测中…' };
  if (member.login?.state === 'logged_out') return loggedOut(member.runtime);
  if (member.recent_failure) return { state: `刚失败 · ${member.recent_failure}`, tone: 'warn', hint: member.recent_failure.includes('登录')
    ? `${loginHint(member.runtime)}登录后点“测试连通性”确认。`
    : '主控会先安排其他助手。' };
  if (member.check_notice) return { state: '检测待确认', hint: member.check_notice };
  const role = member.coordinates ? '主控 · ' : '';
  if (member.verified) {
    const seconds = member.response_seconds;
    // A minute for one word is start-up plus thinking plus the upstream: every turn of this member will be slow.
    if (seconds !== undefined && seconds >= 45) return { state: `${role}回复约 ${seconds} 秒`, tone: 'warn', hint: '每一轮都会偏慢。' };
    return { state: member.coordinates ? '主控' : '已就绪', tone: 'ok', hint: seconds !== undefined ? `已就绪 · 连通性测试 ${seconds} 秒` : undefined };
  }
  if (member.login_checking) return { state: '查看登录…' };
  const login = member.login;
  if (member.coordinates) {
    return {
      state: '主控',
      tone: 'ok',
      hint: login?.state === 'logged_in' ? `已登录${loginKind(login)} · 可同时分身执行任务` : '可同时分身执行任务',
    };
  }
  if (login?.state === 'logged_in') {
    return { state: '已就绪', tone: 'ok', hint: `已登录${loginKind(login)}，可点“测试连通性”验证。` };
  }
  return { state: '已就绪', tone: 'ok', hint: '已安装且可直接调度，可点“测试连通性”验证。' };
}

/** A row before the first message, with what its CLI said about the login, if anything. */
function previewRow(row: Row, login: LoginStatus | undefined): Row {
  if (login?.state === 'logged_out') return { ...row, ...loggedOut(row.runtime) };
  if (login?.state === 'logged_in') return { ...row, state: '已就绪', tone: 'ok', hint: `已登录${loginKind(login)}。` };
  return row;
}

/** Seconds a coordinator turn of executor returns waits for more while others work; the service default is 3, 0 is off. */
const GATHER_DEFAULT = 3;
const GATHER_CHOICES = [0, 2, 3, 5, 8];

const rowsOf = (team: Team): Row[] => team.members.map(member => {
  const choice = modelChoiceNote(member.model_choice);
  return {
    id: member.instance_id, runtime: member.runtime, name: member.label, detail: [effectiveInstanceModel(member), choice].filter(Boolean).join(' · '),
    checking: member.checking || member.login_checking, checkable: member.available && member.active_runs === 0 && !member.checking, member, ...condition(member),
  };
});

export function TeamSchedulingControls({ api, project, active, connected }: { api: ApiClient; project: ProjectSnapshot; active: boolean; connected: boolean }) {
  const started = !!project.coordinator;
  const [limit, setLimit] = useState<number | null>(null);
  const [gather, setGather] = useState<number | null>(null);
  const [hasMembers, setHasMembers] = useState(false);
  const [round, setRound] = useState(0);
  const [settingLimit, setSettingLimit] = useState(false);
  const [settingGather, setSettingGather] = useState(false);

  useEffect(() => {
    if (!started || !active || !connected) return;
    let current = true;
    api.team(project.project_id)
      .then(team => {
        if (!current) return;
        setLimit(team.parallel_limit);
        setGather(team.return_gather_seconds);
        setHasMembers(team.members.length > 0);
      })
      .catch(() => {});
    return () => { current = false; };
  }, [api, project.project_id, project.version, started, active, connected, round]);

  const chooseLimit = (value: number) => {
    setSettingLimit(true);
    api.setParallelLimit(project.project_id, { command_id: newId('command'), limit: value === 4 ? null : value })
      .then(result => { setLimit(result.team.parallel_limit); setHasMembers(result.team.members.length > 0); })
      .catch(() => setRound(current => current + 1))
      .finally(() => setSettingLimit(false));
  };
  const chooseGather = (value: number) => {
    setSettingGather(true);
    api.setReturnGather(project.project_id, { command_id: newId('command'), seconds: value === GATHER_DEFAULT ? null : value })
      .then(result => { setGather(result.team.return_gather_seconds); setHasMembers(result.team.members.length > 0); })
      .catch(() => setRound(current => current + 1))
      .finally(() => setSettingGather(false));
  };

  if (!started || !hasMembers || (limit === null && gather === null)) return null;
  const gatherChoices = gather === null || GATHER_CHOICES.includes(gather) ? GATHER_CHOICES : [...GATHER_CHOICES, gather].sort((a, b) => a - b);
  return (
    <div className="grid gap-2">
      {limit !== null && (
        <p className="team-automatic-note team-automatic-limit mt-0">
          并行上限
          <select aria-label="同时工作的助手数" value={limit} disabled={!connected || settingLimit} onChange={event => chooseLimit(Number(event.target.value))}>
            {[1, 2, 3, 4, 5, 6, 7, 8].map(value => <option key={value} value={value}>{value}</option>)}
          </select>
          位同时工作，其余排队。
        </p>
      )}
      {gather !== null && (
        <p className="team-automatic-note team-automatic-limit team-automatic-gather mt-0" title="把几乎同时交回的结果合并成主控的一轮处理">
          回报汇集
          <select aria-label="回报汇集等待秒数" value={gather} disabled={!connected || settingGather} onChange={event => chooseGather(Number(event.target.value))}>
            {gatherChoices.map(value => <option key={value} value={value}>{value === 0 ? '关闭' : `${value} 秒`}</option>)}
          </select>
          {gather === 0 ? '：立即交给主控。' : '：合并相邻回报。'}
        </p>
      )}
    </div>
  );
}

/**
 * The automatic team at a glance: who the project assistant can hand work to now and whether each is ready, or,
 * before the first message, which detected Agents will join. Internal scheduling controls live under a collapsed disclosure.
 */
export default function TeamAutomatic({ api, project, active, connected, hideAdvanced = false }: { api: ApiClient; project: ProjectSnapshot; active: boolean; connected: boolean; hideAdvanced?: boolean }) {
  const started = !!project.coordinator;
  const [rows, setRows] = useState<Row[] | null>(null);
  const [limit, setLimit] = useState<number | null>(null);
  const [gather, setGather] = useState<number | null>(null);
  const [failed, setFailed] = useState(false);
  const [asking, setAsking] = useState(false);
  // A check ends outside the conversation's version, so the roster is read again while one runs.
  const [round, setRound] = useState(0);
  const checking = !!rows?.some(row => row.checking);
  const mcp = useNativeMcpMode(api, connected);
  useEffect(() => {
    if (!active || !connected) return;
    let current = true;
    const read: Promise<{ rows: Row[]; limit: number | null; gather: number | null }> = started
      ? api.team(project.project_id).then(team => ({ limit: team.parallel_limit, gather: team.return_gather_seconds, rows: rowsOf(team) }))
      : api.agentRuntimes().then(catalog => ({ limit: null, gather: null, rows: catalog.items.filter(joins).map(item => ({
          id: item.runtime, runtime: item.runtime, name: item.display_name, detail: item.detection.version ? `v${item.detection.version}` : '', state: '已就绪', tone: 'ok' as const,
        })) }));
    read.then(next => { if (current) { setRows(next.rows); setLimit(next.limit); setGather(next.gather); setFailed(false); } }).catch(() => { if (current) setFailed(true); });
    return () => { current = false; };
  }, [api, project.project_id, project.version, started, active, connected, round]);
  useEffect(() => {
    if (!active || !connected) return;
    let debounceTimer: number | undefined;
    const scheduleRefresh = () => {
      if (document.visibilityState === 'hidden' || document.hidden) return;
      window.clearTimeout(debounceTimer);
      debounceTimer = window.setTimeout(() => {
        debounceTimer = undefined;
        if (document.visibilityState !== 'hidden' && !document.hidden) {
          setRound(value => value + 1);
        }
      }, 300);
    };
    const unsubs = [
      subscribeServiceEvent('agents', scheduleRefresh),
      subscribeServiceEvent('operation', scheduleRefresh),
      subscribeServiceEvent('conversation', payload => {
        if (payload.project_id === project.project_id) scheduleRefresh();
      }),
      subscribeServiceEvent('resync', scheduleRefresh),
    ];
    return () => {
      window.clearTimeout(debounceTimer);
      for (const unsub of unsubs) unsub();
    };
  }, [active, connected, project.project_id]);
  useEffect(() => {
    if (!checking || !active || !connected) return;
    let timer: number | undefined;
    const clear = () => {
      if (timer !== undefined) {
        window.clearTimeout(timer);
        timer = undefined;
      }
    };
    const arm = () => {
      clear();
      if (document.visibilityState === 'hidden' || document.hidden) return;
      const delay = getServiceStreamStatus() === 'live' ? 5_000 : 2_500;
      timer = window.setTimeout(() => {
        timer = undefined;
        if (document.visibilityState !== 'hidden' && !document.hidden) {
          setRound(value => value + 1);
        }
      }, delay);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) {
        clear();
      } else {
        setRound(value => value + 1);
      }
    };
    arm();
    const unsubStatus = subscribeServiceStreamStatus(() => arm());
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      clear();
      unsubStatus();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [checking, active, connected, rows]);
  // Each member's own login status command (no model request) for members with no fresh answer; the re-poll above shows the results.
  useEffect(() => {
    if (!started || !active || !connected) return;
    let current = true;
    api.teamLogin(project.project_id).then(result => { if (current) setRows(rowsOf(result.team)); }).catch(() => {});
    return () => { current = false; };
  }, [api, project.project_id, started, active, connected]);
  // Before the first message: ask once per mount what the joining Agents' CLIs say about their login.
  const [preview, setPreview] = useState<Record<string, LoginStatus> | null>(null);
  const previewAsked = useRef(false);
  useEffect(() => {
    if (started || !active || !connected || !rows?.length || previewAsked.current) return;
    previewAsked.current = true;
    api.agentRuntimeLogin({ runtimes: rows.map(row => row.id), project_id: project.project_id })
      .then(result => setPreview(Object.fromEntries(result.items.map(item => [item.runtime, item.login]))))
      .catch(() => {});
  }, [api, started, active, connected, rows]);
  const shown = !started && preview && rows ? rows.map(row => previewRow(row, preview[row.id])) : rows;
  const checkable = rows?.filter(row => row.checkable).map(row => row.id) ?? [];
  const [settingLimit, setSettingLimit] = useState(false);
  const chooseLimit = (value: number) => {
    setSettingLimit(true);
    api.setParallelLimit(project.project_id, { command_id: newId('command'), limit: value === 4 ? null : value })
      .then(result => { setLimit(result.team.parallel_limit); setRows(rowsOf(result.team)); })
      .catch(() => setRound(value => value + 1))
      .finally(() => setSettingLimit(false));
  };
  const [settingGather, setSettingGather] = useState(false);
  const chooseGather = (value: number) => {
    setSettingGather(true);
    api.setReturnGather(project.project_id, { command_id: newId('command'), seconds: value === GATHER_DEFAULT ? null : value })
      .then(result => { setGather(result.team.return_gather_seconds); setRows(rowsOf(result.team)); })
      .catch(() => setRound(value => value + 1))
      .finally(() => setSettingGather(false));
  };
  const gatherChoices = gather === null || GATHER_CHOICES.includes(gather) ? GATHER_CHOICES : [...GATHER_CHOICES, gather].sort((a, b) => a - b);
  const check = () => {
    setAsking(true);
    api.checkTeam(project.project_id, { instance_ids: checkable })
      .then(result => { setRows(rowsOf(result.team)); setFailed(false); })
      .catch(() => setRound(value => value + 1))
      .finally(() => setAsking(false));
  };
  const hasAdvanced = !hideAdvanced && ((limit !== null && rows && rows.length > 0) || (gather !== null && rows && rows.length > 0) || mcp.onDemand !== null);
  return <section className="team-automatic" aria-label="自动组队">
    <header>
      <div className="flex items-center gap-2 min-w-0">
        <strong>自动组队{shown?.length ? ` · ${shown.length} 位` : ''}</strong>
        {mcp.onDemand === true && (
          <span
            className="inline-flex items-center rounded-full border border-border/60 bg-muted px-2 py-0.5 text-[11px] font-medium text-muted-foreground"
            title="MCP 按需加载"
          >
            MCP 按需
          </span>
        )}
      </div>
      {started && <IconButton size="xs" label="测试连通性" icon={<Activity size={14} strokeWidth={1.75}/>} busy={asking || checking} disabled={!connected || asking || checking || checkable.length === 0} onClick={check}/>}
      <p>主控可自动调度全部已就绪助手，无需逐个勾选。</p>
    </header>
    {shown && shown.length > 0 && <ul>{shown.map(row => <li key={row.id} title={row.hint}><AgentAvatar runtime={row.runtime}/><span><strong title={row.name}>{row.name}</strong>{row.detail && <small>{row.detail}</small>}</span>{row.state && <em className={row.tone} title={row.hint}>{row.state}</em>}
      {row.member && <MemberModelChoice api={api} projectId={project.project_id} member={row.member} connected={connected} onSaved={team => setRows(rowsOf(team))}/>}</li>)}</ul>}
    {rows && rows.length === 0 && <p className="team-automatic-empty">还没有可用的 Agent。</p>}
    {!rows && <p className="team-automatic-empty" role="status">{failed ? '团队读取失败，正在重试…' : '正在读取…'}</p>}
    {hasAdvanced && (
      <details className="runtime-details mt-3 border-t border-border/60 pt-2">
        <summary>
          <span>高级设置</span>
          <ChevronDown size={14} strokeWidth={1.75} aria-hidden/>
        </summary>
        <div className="grid gap-2 pt-2">
          {limit !== null && rows && rows.length > 0 && <p className="team-automatic-note team-automatic-limit mt-0">并行上限
            <select aria-label="同时工作的助手数" value={limit} disabled={!connected || settingLimit} onChange={event => chooseLimit(Number(event.target.value))}>{[1, 2, 3, 4, 5, 6, 7, 8].map(value => <option key={value} value={value}>{value}</option>)}</select>
            位同时工作，其余排队。</p>}
          {gather !== null && rows && rows.length > 0 && <p className="team-automatic-note team-automatic-limit team-automatic-gather mt-0" title="把几乎同时交回的结果合并成主控的一轮处理">回报汇集
            <select aria-label="回报汇集等待秒数" value={gather} disabled={!connected || settingGather} onChange={event => chooseGather(Number(event.target.value))}>{gatherChoices.map(value => <option key={value} value={value}>{value === 0 ? '关闭' : `${value} 秒`}</option>)}</select>
            {gather === 0 ? '：立即交给主控。' : '：合并相邻回报。'}</p>}
          {mcp.onDemand !== null && <p className="team-automatic-note team-automatic-mcp mt-0">
            <span className={mcp.onDemand ? 'on' : undefined}>{mcp.onDemand ? 'MCP 按需加载' : 'MCP 加载本机全部'}</span>
            <TextButton disabled={!connected || mcp.busy} onClick={() => mcp.choose(!mcp.onDemand)}>{mcp.onDemand ? '改为全部加载' : '改回按需加载'}</TextButton>
          </p>}
        </div>
      </details>
    )}
  </section>;
}
