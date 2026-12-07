import { useEffect, useId, useRef, useState } from 'react';
import { CheckCircle2, RefreshCw, TriangleAlert } from 'lucide-react';
import { ApiClient, newId, type ApiError } from '../api';
import { Button } from '../ui';
import CommandNotice from './CommandNotice';
import { useCommand, useLatest } from './useCommand';
import type { CoordinatorProcess, InstanceRestart, ProjectSnapshot, RestartRequestView, RestartWhen } from './types';

/** Header line for the coordinator process. Opening a Project starts it; that never sends input. */
export function processLabel(process: CoordinatorProcess): { label: string; tone: 'ready' | 'busy' | 'warning' | 'idle' } {
  switch (process.state) {
    case 'starting': return { label: '主控进程启动中', tone: 'busy' };
    case 'ready': return { label: process.native_confirmed ? '主控进程已就绪' : '主控进程已就绪 · 原生会话在首次输入时确认', tone: 'ready' };
    case 'running': return { label: '主控执行中', tone: 'busy' };
    case 'restarting': return { label: '正在重启主控以加载新配置', tone: 'busy' };
    case 'stopping': return { label: '主控进程关闭中', tone: 'busy' };
    case 'needs_attention': return { label: '主控进程待核对', tone: 'warning' };
    case 'not_started': return { label: '主控未启动', tone: 'idle' };
  }
}

export function CoordinatorProcessLine({ process }: { process: CoordinatorProcess }) {
  const { label, tone } = processLabel(process);
  const text = `${label}${process.reason ? ` · ${process.reason}` : ''}`;
  const explain = !!process.reason && (process.state === 'not_started' || process.state === 'needs_attention');
  return <p className={`coordinator-process ${tone}${explain ? ' explain' : ''}`} role="status" title={text}><span aria-hidden="true"/><span className="coordinator-process-text">{text}</span></p>;
}

/** What happened to a restart choice. A session without conversation is never described as resumed. */
export function restartStatus(request: RestartRequestView | null, paused = false): string | null {
  if (!request) return null;
  const reason = request.reason ? `：${request.reason}` : '';
  switch (request.state) {
    case 'scheduled': return request.when === 'after_turn' ? `已排定：本轮结束后重启；重启前不会开始新的轮次${paused ? '。项目暂停中，恢复推进后才会重启' : ''}。` : '正在等待安全关闭点…';
    case 'restarting': return request.fresh_process ? '正在重启：已安全关闭原进程，此前没有对话，正在以新进程开始。' : '正在重启：已安全关闭原进程，正在恢复同一原生会话。';
    case 'resumed': return request.fresh_process ? '已以新进程开始：此前没有对话，没有可恢复的内容。' : `已重启并恢复同一原生会话${request.reason ? `。${request.reason}` : '。'}`;
    case 'deferred': return request.reason ?? '已选择稍后重启。';
    case 'blocked': return `未重启${reason}`;
    case 'failed': return `重启未完成${reason}`;
    case 'reconciliation_required': return `需要核对${reason}`;
  }
}

/**
 * Persistent "config updated" strip of one instance, docked above the composer. Restarting ends the native process
 * and resumes the same Lab session (or, when there was no conversation, starts a fresh process in it); it never
 * interrupts a running turn, so "立即重启" is unavailable while one runs. Once "本轮结束后重启" is scheduled the
 * status line already says so; the turn note then only remains as the disabled button's description.
 */
export default function RestartPrompt({ api, project, restart, label, connected, onSaved, onRefresh, onFailure }: {
  api: ApiClient; project: ProjectSnapshot; restart: InstanceRestart; label: string; connected: boolean;
  onSaved: (project: ProjectSnapshot) => void; onRefresh: () => Promise<void>; onFailure: (error: ApiError) => void;
}) {
  const command = useCommand(onFailure); const apiRef = useLatest(api); const hint = useId();
  const [dismissed, setDismissed] = useState<string | null>(null);
  const { pending, request } = restart;
  const restarting = request?.state === 'restarting';
  // A restart in flight stays visible even if a newer change is already waiting.
  const current = restarting || !pending || request?.target_revision === pending.revision ? request : null;
  const paused = project.status === 'paused';
  const status = restartStatus(current, paused);
  const scheduledAfterTurn = current?.state === 'scheduled' && current.when === 'after_turn';
  const blockedReason = restarting ? '正在重启，完成后可对最新的配置提示重新选择。' : pending?.launch_blocked ?? null;
  const disabled = !connected || command.locked || command.conflict || restarting;
  const turnActive = !!pending?.turn_active;
  const nowReason = blockedReason ?? (turnActive ? scheduledAfterTurn ? '当前轮次执行中；已排定本轮结束后重启。' : '当前轮次执行中，请选本轮结束后重启。' : null);
  function choose(when: RestartWhen) {
    if (!pending || disabled || (when !== 'later' && blockedReason) || (when === 'now' && turnActive)) return;
    const body = { command_id: newId('command'), expected_instance_version: pending.instance_version, target_revision: pending.revision, when };
    command.execute(() => apiRef.current.restartInstance(project.project_id, restart.instance_id, body), onSaved);
  }
  if (!pending && current && current.state === 'resumed' && dismissed === current.command_id) return null;
  const warning = !!current && ['blocked', 'failed', 'reconciliation_required'].includes(current.state);
  const resumed = !pending && current?.state === 'resumed';
  const headlinePrefix = pending?.native_config ? '本机配置文件已更新。' : '配置已更新。';
  const headline = pending
    ? pending.fresh_process ? `${headlinePrefix}${label} 需要重启以加载新配置；此前没有对话，将以新进程开始，不中断当前轮次。`
      : pending.exact_resume === false ? `${headlinePrefix}${label} 不能精确恢复原生会话：重启会新建原生会话并附交接材料，须你确认，不会自动执行。`
      : `${headlinePrefix}${label} 需要重启以加载新配置；会恢复同一原生会话，不中断当前轮次。`
    : `${label} 的配置重启`;
  const Icon = warning ? TriangleAlert : resumed ? CheckCircle2 : RefreshCw;
  // Compact banner: at-a-glance tags (decorative; every fact is also stated in the sentences below), a one-line
  // headline and muted detail lines that expand on hover / focus (always expanded on touch). Text stays verbatim.
  const kind = pending ? pending.fresh_process ? 'fresh' : pending.exact_resume === false ? 'handoff' : 'resume' : resumed ? 'result' : 'status';
  const tags: { key: string; text: string; tone?: 'warning' | 'muted' }[] = [];
  if (pending) tags.push(kind === 'fresh' ? { key: 'kind', text: '新进程' } : kind === 'handoff' ? { key: 'kind', text: '需新建交接', tone: 'warning' } : { key: 'kind', text: '精确恢复' });
  if (pending && paused) tags.push({ key: 'paused', text: '项目暂停中', tone: 'muted' });
  if (pending && turnActive) tags.push({ key: 'turn', text: '轮次执行中', tone: 'muted' });
  return <section className={`restart-prompt ${warning ? 'warning' : resumed ? 'success' : ''}`} data-kind={kind} aria-label={`${label} 配置待重启`}>
    <span className="restart-icon" aria-hidden="true"><Icon size={14}/></span>
    <div className="restart-body">
      <div className="restart-head">
        {tags.length > 0 && <span className="restart-tags" aria-hidden="true">{tags.map(tag => <span key={tag.key} className="restart-tag" data-tone={tag.tone}>{tag.text}</span>)}</span>}
        <strong className="restart-headline" title={headline}>{headline}</strong>
      </div>
      <div className="restart-details">
        {pending && (() => {
          const detailSuffix = pending.hot_reload === 'requires_restart'
            ? '此变更需重启进程后生效。'
            : pending.hot_reload === 'unsupported'
              ? '当前运行时不支持免重启应用，需重启生效。'
              : '热加载未经验证，按需要重启处理。';
          const detailText = `${pending.reason} · ${detailSuffix}`;
          return <p title={detailText}>{detailText}</p>;
        })()}
        {status && <p className="restart-status" role="status">{status}</p>}
        {pending?.restartable && nowReason && <p id={hint} className={scheduledAfterTurn && !blockedReason ? 'sr-only' : undefined}>{nowReason}</p>}
        {pending?.restartable && paused && !blockedReason && <p>{project.conversation_id ? '此对话' : '项目'}已暂停：{scheduledAfterTurn ? '「立即重启」仍会重启进程（不发送输入）。' : '「立即重启」仍会重启进程（不发送输入）；「本轮结束后重启」会等恢复推进后执行。'}</p>}
        {pending?.terminal_hint && <p className="restart-terminal">{pending.terminal_hint}</p>}
      </div>
      <CommandNotice command={command} onReview={onRefresh} connected={connected}/>
    </div>
    {pending?.restartable && <div className="restart-actions">
      <Button size="sm" variant="primary" className="restart-btn min-h-[26px] px-2.5 text-[length:var(--text-xs)]" onClick={() => choose('now')} disabled={disabled || !!nowReason} aria-describedby={nowReason ? hint : undefined}>立即重启</Button>
      <Button size="sm" className="restart-btn min-h-[26px] px-2.5 text-[length:var(--text-xs)]" onClick={() => choose('after_turn')} disabled={disabled || !!blockedReason || scheduledAfterTurn} aria-describedby={blockedReason ? hint : undefined}>本轮结束后重启</Button>
      <Button size="sm" variant="quiet" className="restart-btn min-h-[26px] px-2.5 text-[length:var(--text-xs)]" onClick={() => choose('later')} disabled={disabled || current?.state === 'deferred'}>稍后</Button>
    </div>}
    {resumed && <div className="restart-actions"><Button size="sm" variant="quiet" className="restart-btn min-h-[26px] px-2.5 text-[length:var(--text-xs)]" onClick={() => setDismissed(current!.command_id)}>知道了</Button></div>}
  </section>;
}

/**
 * A normal successful restart removes the instance's restart record, so the strip would just vanish. This keeps
 * the last in-flight request seen for the coordinator and, when its record disappears while the process of the
 * same Lab session is ready again, reports that result once. Anything else (another coordinator, a process that
 * did not come back, a record that moved to another state) produces no claim.
 */
export function useRestartOutcome(project: ProjectSnapshot, instanceId: string | undefined) {
  const [outcome, setOutcome] = useState<{ key: string; fresh: boolean } | null>(null);
  const watched = useRef<{ instanceId: string; request: RestartRequestView } | null>(null);
  const entry = instanceId ? project.instance_restarts?.find(item => item.instance_id === instanceId) : undefined;
  const request = entry?.request ?? null;
  const process = project.coordinator_process;
  useEffect(() => {
    if (!instanceId) { watched.current = null; return; }
    if (watched.current && watched.current.instanceId !== instanceId) watched.current = null;
    if (request) {
      watched.current = request.state === 'scheduled' || request.state === 'restarting' ? { instanceId, request } : null;
      if (request.state === 'scheduled' || request.state === 'restarting') setOutcome(null);
      return;
    }
    const last = watched.current?.request; watched.current = null;
    if (!entry && last && process && (process.state === 'ready' || process.state === 'running') && (!last.session_id || !process.session_id || process.session_id === last.session_id)) {
      setOutcome({ key: last.command_id, fresh: last.fresh_process });
    }
  }, [instanceId, entry, request, process]);
  useEffect(() => {
    if (!outcome) return;
    const timer = window.setTimeout(() => setOutcome(null), 30000);
    return () => window.clearTimeout(timer);
  }, [outcome]);
  return { outcome, dismiss: () => setOutcome(null) };
}

/** Brief, dismissible confirmation of a completed restart; it never says the new model already took effect. */
export function RestartResult({ label, fresh, onDismiss }: { label: string; fresh: boolean; onDismiss: () => void }) {
  return <section className="restart-prompt success" data-kind="result" aria-label={`${label} 重启结果`}>
    <span className="restart-icon" aria-hidden="true"><CheckCircle2 size={14}/></span>
    <div className="restart-body">
      <div className="restart-head"><strong className="restart-headline" role="status">{fresh ? '已以新进程开始：此前没有对话，没有可恢复的内容。' : '已重启并恢复同一原生会话。'}</strong></div>
      <div className="restart-details"><p>{label} 的新进程已就绪；新配置是否生效，以下一轮的实际观察为准。</p></div>
    </div>
    <div className="restart-actions"><Button size="sm" variant="quiet" className="restart-btn min-h-[26px] px-2.5 text-[length:var(--text-xs)]" onClick={onDismiss}>知道了</Button></div>
  </section>;
}

/** Executor Runs keep their launch configuration: closing their process would end the Run. */
export function executorRestartNotice(project: ProjectSnapshot | undefined, instanceId: string | null, taskId: string, runId: string | null): boolean {
  if (!project || !instanceId || !runId) return false;
  return !!project.instance_restarts?.some(item => item.instance_id === instanceId && item.pending?.executor_runs.some(run => run.task_id === taskId && run.run_id === runId));
}
