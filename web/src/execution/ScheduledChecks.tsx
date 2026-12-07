import { useCallback, useEffect, useRef, useState } from 'react';
import { CalendarClock } from 'lucide-react';
import { asApiError, newId, type ApiClient, type ApiError, type TaskDetail } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import type { ProjectSnapshot } from '../chat/types';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import { CHECK_LABEL, checkReason, type ScheduledCheckOverview } from './scheduledCheckTypes';

function localTime(date: Date) { return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16); }
const FINISHED = new Set(['turn_ended', 'delivery_failed', 'cancelled']);

export default function ScheduledChecks({ api, project, task, runId, connected, visible, onSnapshot, onFailure, onPendingChange, onContinue, onOpenApproval, refreshKey }: {
  api: ApiClient; project: ProjectSnapshot; task: TaskDetail; runId: string; connected: boolean; visible: boolean;
  onSnapshot: (project: ProjectSnapshot) => void; onFailure: (error: ApiError) => void; onPendingChange: (pending: boolean) => void;
  onContinue?: () => void; onOpenApproval?: (id: string) => void; refreshKey?: string | null;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure);
  const [overview, setOverview] = useState<ScheduledCheckOverview | null>(null);
  const [readError, setReadError] = useState(''); const [refresh, setRefresh] = useState(0);
  const [open, setOpen] = useState(false); const [when, setWhen] = useState(() => localTime(new Date(Date.now() + 30 * 60000)));
  const [text, setText] = useState(''); const [issue, setIssue] = useState('');
  useEffect(() => { onPendingChange(open || command.locked); return () => onPendingChange(false); }, [open, command.locked, onPendingChange]);
  const checkGeneration = useRef(0);
  const checkReading = useRef(false);
  const checkPoll = useRef(true);
  const readChecks = useCallback(async () => {
    if (!visible || !connected || checkReading.current || document.visibilityState === 'hidden') return;
    const expected = checkGeneration.current;
    checkReading.current = true;
    try {
      const value = await api.scheduledChecks(project.project_id, task.id, runId);
      if (expected === checkGeneration.current) {
        setOverview(value);
        setReadError('');
        checkPoll.current = value.items.some(item => !FINISHED.has(item.state));
      }
    } catch (error) {
      if (expected === checkGeneration.current) setReadError(asApiError(error).message);
    } finally {
      if (expected === checkGeneration.current) checkReading.current = false;
    }
  }, [api, project.project_id, task.id, task.version, runId, connected, visible, refresh, refreshKey]);
  useEffect(() => {
    checkGeneration.current += 1;
    checkReading.current = false;
    checkPoll.current = true;
    return () => {
      checkGeneration.current += 1;
      checkReading.current = false;
    };
  }, [readChecks, visible, connected]);
  usePushDrivenRefresh({
    enabled: visible && connected,
    scopeKey: readChecks,
    onRefresh: readChecks,
    topics: ['conversation', 'automations'],
    match: (topic, payload) => {
      if (topic === 'resync' || topic === 'automations') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === project.project_id;
      return false;
    },
    debounceMs: 500,
    liveFallbackMs: 30_000,
    fallbackMs: 8_000,
    refreshOnFocus: false,
    shouldAutoRefresh: () => checkPoll.current,
  });
  const target = overview?.target;
  const showTargetAction = !readError && target?.available === false && !!target?.reason && !!onContinue;
  function save() {
    if (!target?.available || readError || !connected || command.locked || command.conflict) return;
    const due = Date.parse(when);
    if (!Number.isSafeInteger(due) || due <= Date.now()) { setIssue('请选择未来的检查时间。'); return; }
    if (!text.trim()) { setIssue('请说明要检查的内容。'); return; }
    const body = { command_id: newId('command'), expected_version: project.version, check_id: newId('check'), run_id: runId,
      revision: target.revision, expected_task_version: target.task_version, due_at_ms: String(due), text: text.trim() };
    setIssue('');
    command.execute(() => apiRef.current.scheduleTaskCheck(project.project_id, task.id, body), result => { setOpen(false); setText(''); onSnapshot(result.project); setRefresh(value => value + 1); });
  }
  function cancel(id: string) {
    if (!connected || command.locked || command.conflict) return;
    const body = { command_id: newId('command'), expected_version: project.version };
    command.execute(() => apiRef.current.cancelTaskCheck(project.project_id, task.id, id, body), result => { onSnapshot(result.project); setRefresh(value => value + 1); });
  }
  return <section className="scheduled-checks"><div className="run-section-heading"><h3>原运行的一次检查</h3>{!open && <Button size="sm" icon={<CalendarClock size={14}/>} disabled={!connected || command.locked || !!readError || !target?.available} onClick={() => { setOpen(true); setWhen(localTime(new Date(Date.now() + 30 * 60000))); }}>预约检查</Button>}</div>
    {target?.reason && <p className="choice-help" role="status">{target.reason}</p>}
    {showTargetAction && <div className="scheduled-check-actions"><Button size="sm" variant="quiet" disabled={command.locked || open} onClick={onContinue}>查看原任务</Button></div>}
    {readError && <ErrorNotice compact tone="warning" summary="检查状态没有载入，请重试。" detail={readError}><Button size="sm" variant="quiet" onClick={() => setRefresh(value => value + 1)}>重新读取</Button></ErrorNotice>}
    {open && <div className="scheduled-check-editor"><p className="choice-help">绑定此运行与 r{target?.revision}，沿用原运行的剩余预算。{project.mode === 'automatic' ? '保存预约即批准到期时的这一次检查。' : '到期后由你批准这一次执行。'}</p>
      {target && <p className="choice-help">原运行轮次：{target.used_run_turns}{target.run_turn_limit === null ? ' · 未设上限' : ` / ${target.run_turn_limit}`}</p>}
      <fieldset className="form-fields" disabled={command.locked}><label className="field">检查时间 <span className="field-hint">本机时间</span><input type="datetime-local" value={when} onChange={event => { setWhen(event.target.value); setIssue(''); }}/></label><label className="field">检查内容<textarea rows={3} maxLength={16000} value={text} onChange={event => { setText(event.target.value); setIssue(''); }} placeholder="例如：检查实验进程是否结束，读取结果并在本任务报告"/></label></fieldset>
      {issue && <p className="notice error" role="alert">{issue}</p>}
      <div className="scheduled-check-actions"><Button size="sm" variant="quiet" disabled={command.locked} onClick={() => { setOpen(false); command.clear(); }}>收起预约</Button><Button size="sm" variant="primary" disabled={!connected || command.locked || command.conflict || !!readError || !target?.available} onClick={save}>保存预约</Button></div>
    </div>}
    {overview?.items.length ? <ul className="scheduled-check-list">{overview.items.map(item => <li key={item.check_id}><div><strong>{CHECK_LABEL[item.state]}{item.state === 'turn_ended' && item.turn_state && item.turn_state !== 'completed' ? ` · ${item.turn_state === 'failed' ? '轮次失败' : '轮次中断'}` : ''}</strong><span>{new Date(item.due_at_ms).toLocaleString()} · r{item.revision}{item.run_id !== runId && ' · 本任务的其他原运行'}</span><p>{item.text}</p>{checkReason(item.reason) && <p className="choice-help">{checkReason(item.reason)}</p>}</div><div className="scheduled-check-actions">{item.approval_id && item.state === 'awaiting_approval' && onOpenApproval && <Button size="sm" disabled={!connected || command.locked || command.conflict || open} onClick={() => onOpenApproval(item.approval_id!)}>批准检查</Button>}{!showTargetAction && (item.state === 'held' || item.state === 'reconcile') && onContinue && <Button size="sm" variant="quiet" disabled={command.locked || open} onClick={onContinue}>查看原任务</Button>}{item.can_cancel && <Button size="sm" variant="quiet" disabled={!connected || command.locked || command.conflict || open} onClick={() => cancel(item.check_id)}>取消预约</Button>}</div></li>)}</ul> : null}
    <CommandNotice command={command} connected={connected} onReview={async () => { setOverview(await apiRef.current.scheduledChecks(project.project_id, task.id, runId)); command.clear(); }}/>
  </section>;
}
