import { useId, useState } from 'react';
import { AlertTriangle, CheckCircle2, ChevronRight, Layers3, ListChecks, Radio } from 'lucide-react';
import type { Run } from '../api';
import { runtimeLabel } from '../chat/labels';
import TechnicalDetails from '../chat/TechnicalDetails';
import { Button, Field } from '../ui';
import type { NativeSkillsReport, ToolEvidenceAttempt } from './toolEvidenceTypes';
import RunResourceLifecycle, { hasVisibleResourceRouting } from './RunResourceLifecycle';

const MCP_STATUS = { starting: '启动中', ready: '就绪', failed: '失败', cancelled: '已取消' } as const;
const SKILLS_FAILURE = { request_failed: '查询失败', invalid_response: '原生回复无效', timeout: '查询超时', transport_unavailable: '运行时连接不可用', process_exited: '查询期间进程已退出' } as const;
const SKILL_SCOPE = { user: '用户', project: '项目', temporary: '临时' } as const;
const SKILL_ORIGIN = { package: '包', 'top-level': '顶层' } as const;
const PROJECTION = { inherited: '沿用原生配置', inherited_plus_pinned: '沿用原生配置＋附加已批准资源', disabled: '启动时不加载' } as const;
type EvidenceRun = Pick<Run, 'id' | 'execution_snapshot' | 'dispatch_selection' | 'tool_evidence' | 'resource_routing'>
  & Partial<Pick<Run, 'exit' | 'withdrawal'>>;

function attemptLabel(attempt: ToolEvidenceAttempt, index: number) {
  return `第 ${index + 1} 次启动 · ${attempt.resumed ? '恢复会话' : '新建会话'} · ${runtimeLabel(attempt.runtime)}`;
}

function observedTime(value: number | null | undefined) {
  if (value === null || value === undefined) return undefined;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? undefined : date.toLocaleString('zh-CN', { hour12: false });
}

function latestReportSummary(attempt: ToolEvidenceAttempt | undefined) {
  if (!attempt) return '启动记录未留存';
  const skills = attempt.skills?.status === 'reported' ? `原生 Skills：${attempt.skills.truncated ? `部分报告 ${attempt.skills.entries.length} 项` : `列出 ${attempt.skills.entries.length} 项`}` : '';
  if (!attempt.mcp) return skills || '尚无原生 MCP 报告';
  const servers = attempt.mcp.servers;
  if (!servers.length) return ['尚未报告原生 MCP 条目', skills].filter(Boolean).join(' · ');
  const ready = servers.filter(server => server.status === 'ready').length;
  const starting = servers.filter(server => server.status === 'starting').length;
  const cancelled = servers.filter(server => server.status === 'cancelled').length;
  return [ready && `${ready} 就绪`, starting && `${starting} 启动中`, cancelled && `${cancelled} 已取消`, skills].filter(Boolean).join(' · ');
}

function NativeSkillsFacts({ value }: { value: NativeSkillsReport | null | undefined }) {
  const [expanded, setExpanded] = useState(false); const listId = useId();
  if (!value) return <p className="tool-evidence-skills">原生 Skills：尚无报告。</p>;
  if (value.status === 'failed') return <p className="tool-evidence-skills tool-evidence-state is-failed">原生 Skills：{SKILLS_FAILURE[value.reason]}，未取得命令目录报告。</p>;
  const visible = expanded ? value.entries : value.entries.slice(0, 6);
  return <div className="tool-evidence-skills" role="group" aria-label="原生列出的 Skill 命令">
    <p>{value.truncated ? `原生列出的 Skill 命令：${value.entries.length} 项（部分结果）。` : value.entries.length ? `原生列出的 Skill 命令：${value.entries.length} 项。` : '原生 Skills：命令目录未返回 Skill 命令。'}</p>
    {value.entries.length > 0 && <ul id={listId} className="tool-evidence-servers">{visible.map((entry, index) => <li key={`${entry.name}:${index}`}><span>{entry.name}</span><span className="tool-evidence-state">{[entry.scope && SKILL_SCOPE[entry.scope], entry.origin && SKILL_ORIGIN[entry.origin]].filter(Boolean).join(' · ')}</span></li>)}</ul>}
    {value.entries.length > 6 && <Button size="sm" variant="quiet" aria-expanded={expanded} aria-controls={listId} onClick={() => setExpanded(!expanded)}>{expanded ? '收起' : `查看全部 ${value.entries.length} 项`}</Button>}
    <p className="tool-evidence-note">{value.truncated ? '仅显示部分有效条目；' : 'Pi 原生命令目录；'}列出不代表已启用或本轮已读取正文、执行。</p>
  </div>;
}

/** The task's current intent is deliberately not a prop: only this Run's frozen selection is evidence. */
export default function RunToolEvidence({ run }: { run: EvidenceRun }) {
  const attempts = run.tool_evidence?.attempts ?? [];
  const [chosen, setChosen] = useState<{ runId: string; attemptId: string } | null>(null);
  const chosenIndex = chosen?.runId === run.id ? attempts.findIndex(attempt => attempt.attempt_id === chosen.attemptId) : -1;
  const index = chosenIndex < 0 ? attempts.length - 1 : chosenIndex;
  const attempt = attempts[index];
  const failedAttempts = attempts.filter(item => item.mcp?.servers.some(server => server.status === 'failed')).length;
  const failedSkills = attempts.filter(item => item.skills?.status === 'failed').length;
  const failedPinned = attempts.filter(item => ['failed', 'partial', 'timeout'].includes(item.pinned?.report?.skill_catalog ?? '')).length;
  const hasFailure = !!failedAttempts || !!failedSkills || !!failedPinned;
  const summary = hasFailure ? [failedAttempts && `${failedAttempts} 次启动报告原生 MCP 失败`, failedSkills && `${failedSkills} 次启动原生 Skills 读取失败`, failedPinned && `${failedPinned} 次启动未确认手选 Skill`].filter(Boolean).join(' · ') : latestReportSummary(attempts.at(-1));
  const tools = run.execution_snapshot?.tools ?? run.dispatch_selection?.tools;
  const projection = attempt?.projection;
  const firstCall = attempt?.lab_bridge_first_call;
  const routing = hasVisibleResourceRouting(run.resource_routing) ? run.resource_routing : null;
  const finished = Boolean(run.exit || run.withdrawal);

  return <>{routing && <RunResourceLifecycle routing={routing} finished={finished}/>}<details className="run-configuration run-tool-evidence">
    <summary><ChevronRight size={14} aria-hidden/><strong>本次工具记录</strong><span className={`tool-evidence-summary${hasFailure ? ' has-failure' : ''}`}>{hasFailure && <AlertTriangle size={14} aria-hidden/>}{attempts.length > 1 ? `${attempts.length} 次启动 · ` : ''}{summary}</span></summary>
    <div className="tool-evidence-body">
      {attempt && <div className="tool-evidence-attempt">{attempts.length > 1 ? <Field label="查看启动记录"><select value={attempt.attempt_id} onChange={event => setChosen({ runId: run.id, attemptId: event.target.value })}>{attempts.map((item, position) => <option key={item.attempt_id} value={item.attempt_id}>{attemptLabel(item, position)}</option>)}</select></Field> : <p>{attemptLabel(attempt, index)}</p>}<span>运行时版本：{attempt.runtime_version || '未记录'}</span></div>}
      <div className="tool-evidence-facts">
        {attempt?.pinned && <section className="tool-evidence-report" aria-label="手选资源实际接线"><h4>本次附加资源</h4><ul>{attempt.pinned.frozen.resources.map(item => <li key={item.reference.resource_id}>{item.name} · {item.reference.kind} v{item.reference.version}</li>)}</ul><p>私有运行投影：{attempt.pinned.report ? '已生成' : '尚未记录'}</p><p>Skill 目录：{attempt.pinned.report ? ({ not_requested: '本次未选择 Skill', pending: '准备中', discovered: '所选路径已发现且启用', failed: '查询失败，已阻止输入', partial: '目录不完整或选择缺失，已阻止输入', timeout: '查询超时，已阻止输入' })[attempt.pinned.report.skill_catalog] : '未知'}</p><p>含明确 Skill 选择的输入已写入：{attempt.pinned.report?.input_written_turns.length ?? 0} 轮{attempt.pinned.report?.input_written_turns_truncated ? '（记录已截断，仅显示前 256 轮）' : ''}。完整正文加载与模型采用：未知。</p><p className="tool-evidence-note">MCP 连接状态以原生逐项报告为准；部分就绪不表示全部资源可用。</p></section>}
        <section className="tool-evidence-report" aria-label="原生报告"><h4><Radio size={14} aria-hidden/>原生报告</h4>{attempt?.mcp ? <>
          <p className="tool-evidence-source">Codex 启动报告</p>
          {attempt.mcp.servers.length ? <ul className="tool-evidence-servers">{attempt.mcp.servers.map(server => <li key={server.name}><span>{server.name}</span><span className={`tool-evidence-state is-${server.status}`}>{MCP_STATUS[server.status]}</span></li>)}</ul> : <p className="tool-evidence-unknown">尚未报告原生 MCP 条目。</p>}
          <p className="tool-evidence-note">仅含已报告条目，不代表完整库存；就绪不等于已调用。</p>
        </> : <p className="tool-evidence-unknown">原生 MCP：尚无报告。</p>}<NativeSkillsFacts key={`${run.id}:${attempt?.attempt_id ?? 'unreported'}`} value={attempt?.skills}/>
          <div className="tool-evidence-first-call"><span>Lab 工具首次调用</span>{firstCall ? <><strong><CheckCircle2 size={14} aria-hidden/><span>已记录 · <code>{firstCall.tool}</code></span></strong>{firstCall.observed_at_ms !== null && <time>{observedTime(firstCall.observed_at_ms)}</time>}</> : <p>尚无调用记录。</p>}</div>
        </section>
        <section className="tool-evidence-selection" aria-label="所选配置"><h4><ListChecks size={14} aria-hidden/>所选配置</h4>{tools ? <>
          <p className="tool-evidence-source">{run.execution_snapshot ? '来自本运行的执行快照' : '来自本运行的派发快照'}</p>
          <dl><div><dt>内置工具</dt><dd>{tools.builtin_tools === null ? '沿用原生，名称未记录' : tools.builtin_tools.join('、') || '未启用'}</dd></div><div><dt>原生 MCP</dt><dd>{tools.external_mcp === 'disabled' ? '启动时不加载' : '沿用原生，名称未记录'}</dd></div><div><dt>原生 Skills</dt><dd>{tools.skills === 'disabled' ? '启动时不加载' : '沿用原生，名称未记录'}</dd></div></dl>
        </> : <p className="tool-evidence-unknown">未留存所选配置。</p>}</section>
        <section className="tool-evidence-projection" aria-label="本次投影"><h4><Layers3 size={14} aria-hidden/>本次投影</h4>{projection ? <>
          <p className="tool-evidence-source">Lab 启动记录</p>
          <dl><div><dt>Lab 工具桥</dt><dd>{projection.lab_bridge === 'configured' ? '已配置' : projection.lab_bridge === 'disabled' ? '已禁用' : '未记录'}</dd></div><div><dt>原生 MCP</dt><dd>{projection.external_mcp ? PROJECTION[projection.external_mcp] ?? '未记录' : '未记录'}</dd></div><div><dt>原生 Skills</dt><dd>{projection.skills ? PROJECTION[projection.skills] ?? '未记录' : '未记录'}</dd></div></dl>
        </> : <p className="tool-evidence-unknown">本次启动的投影未记录。</p>}</section>
      </div>
      {attempt && <TechnicalDetails label="工具诊断详情" values={{
        '启动尝试 ID': attempt.attempt_id, '会话 ID': attempt.session_id,
        '投影来源': projection?.source, '投影记录时间': observedTime(projection?.observed_at_ms),
        'MCP 报告来源': attempt.mcp?.source, 'MCP 报告范围': attempt.mcp?.coverage,
        'Skills 报告来源': attempt.skills?.source, 'Skills 报告范围': attempt.skills?.coverage, 'Skills 记录时间': observedTime(attempt.skills?.observed_at_ms),
        'Skills 读取失败原因': attempt.skills?.status === 'failed' ? attempt.skills.reason : undefined,
        ...Object.fromEntries((attempt.mcp?.servers ?? []).flatMap(server => { const time = observedTime(server.observed_at_ms); return time ? [[`MCP ${server.name} · 报告时间`, time]] : []; })),
        '首次调用轮次 ID': firstCall?.turn_id,
      }}/>}
    </div>
  </details></>;
}
