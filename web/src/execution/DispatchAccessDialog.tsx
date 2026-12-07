import { useEffect, useRef, useState } from 'react';
import { ApiClient, asApiError, newId, type ApiError, type TaskDetail } from '../api';
import { Button, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { AuthorizationDialog } from '../chat/AgentSetup';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import { useCommand, useLatest } from '../chat/useCommand';
import { ReportedBudgetSummary, reportedBudgetReason } from '../chat/ReportedBudget';
import type { ProjectSnapshot } from '../chat/types';
import { turnsExhausted, turnUsage } from '../chat/usage';

/** Conversation authorization and resumption are separate from approving this task's dispatch. */
export default function DispatchAccessDialog({ api, projectId, taskId, connected, onClose, onFailure }: {
  api: ApiClient; projectId: string; taskId: string; connected: boolean; onClose: () => void; onFailure: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api); const failure = useLatest(onFailure); const command = useCommand(onFailure);
  const [snapshot, setSnapshot] = useState<{ project: ProjectSnapshot; task: TaskDetail } | null>(null);
  const [latest, setLatest] = useState<ProjectSnapshot | null>(null);
  const [loading, setLoading] = useState(true); const [error, setError] = useState(''); const [attempt, setAttempt] = useState(0);
  const [editing, setEditing] = useState(false); const [message, setMessage] = useState('');
  const opener = useRef<HTMLButtonElement>(null); const returnFocus = useRef(false);
  useEffect(() => {
    if (editing || !returnFocus.current) return;
    const frame = requestAnimationFrame(() => { opener.current?.focus(); returnFocus.current = false; }); return () => cancelAnimationFrame(frame);
  }, [editing]);
  useEffect(() => {
    let live = true; setLoading(true); setError('');
    Promise.all([api.project(projectId), api.forProject(projectId).task(taskId)]).then(([project, task]) => { if (live) setSnapshot({ project, task }); }).catch(error => { if (live) { const next = asApiError(error); setError(next.message); failure.current(next); } }).finally(() => { if (live) setLoading(false); });
    return () => { live = false; };
  }, [api, projectId, taskId, attempt, failure]);
  const project = snapshot?.project; const task = snapshot?.task;
  const scope = project?.conversation_id ? '此对话' : '本项目';
  const budgetReason = reportedBudgetReason(project?.reported_budget);
  const needsAuthorization = !!project && (!project.authorization.native_config || !project.authorization.model_calls || turnsExhausted(project.authorization) || !!budgetReason);
  const taskStopped = task?.control === 'paused' || task?.control === 'cancelled';
  const canResume = connected && !loading && !error && project?.status === 'paused' && project.available_actions.includes('resume') && !project.handoff_pending && !command.locked && !command.error && !latest;
  function resume() {
    if (!canResume || !project) return;
    const body = { command_id: newId('command'), expected_version: project.version, action: 'resume' as const, scope: { kind: 'project' as const } };
    command.execute(() => apiRef.current.controlProject(projectId, body), next => { setSnapshot(current => current ? { ...current, project: next } : null); setMessage(`${scope}已恢复推进。`); });
  }
  async function refreshProject() { const next = await apiRef.current.project(projectId); setSnapshot(current => current ? { ...current, project: next } : null); }
  function closeAuthorization() { returnFocus.current = true; setEditing(false); }
  return <><Modal active={!editing} title="授权与推进状态" className="execution-dialog" onClose={onClose} closeDisabled={command.locked || editing}>
    <div className="modal-body">
      {loading && <p className="inline-loading">正在读取授权与任务状态…</p>}
      {error && <ErrorNotice tone="error" role="alert" summary="授权状态没有载入，请重试。" detail={error}><Button disabled={!connected || loading || command.locked} onClick={() => setAttempt(value => value + 1)}>重新读取状态</Button></ErrorNotice>}
      {project && <>
        <p className="form-intro">{project.conversation_name ?? project.name}</p>
        {taskStopped && <Notice tone="warning" title={task.control === 'cancelled' ? '此任务已取消' : '此任务已暂停'}>请返回任务详情处理；改对话授权或恢复对话不会解除此任务的控制状态。</Notice>}
        <section className="execution-access-section"><h3>授权与额度</h3>
          <dl className="configuration-facts"><div><dt>原生配置核查</dt><dd>{project.authorization.native_config ? '已允许' : '尚未授权'}</dd></div><div><dt>模型调用与启动</dt><dd>{project.authorization.model_calls ? '已允许' : '尚未授权'}</dd></div><div><dt>原生轮次</dt><dd>已用 {turnUsage(project.authorization)}</dd></div></dl>
          {turnsExhausted(project.authorization) && <p className="choice-help">原生轮次额度已用完，开始新轮次前需要调整。</p>}
          {budgetReason && <Notice tone="warning">{budgetReason}</Notice>}
          <details><summary>查看已报告用量</summary><ReportedBudgetSummary budget={project.reported_budget}/></details>
          <button ref={opener} type="button" className={`button ${needsAuthorization ? 'primary' : 'secondary'}`} disabled={!connected || loading || !!error || command.locked || !!command.error || !!latest || !project.available_actions.includes('authorize')} onClick={() => setEditing(true)}>调整授权与额度</button>
        </section>
        <section className="execution-section"><h3>推进状态</h3>
          {project.status === 'paused' ? <><p>{scope}已暂停。保存授权后仍保持暂停。</p><p className="choice-help">恢复后，{scope}已有的排队工作也可继续；新任务仍需批准派发。</p>{project.handoff_pending && <Notice tone="warning">主控交接尚未完成，请先恢复原交接。</Notice>}<Button variant={needsAuthorization ? 'secondary' : 'primary'} disabled={!canResume} onClick={resume}>{project.conversation_id ? '恢复此对话推进' : '恢复项目推进'}</Button></>
            : <p>{project.status === 'needs_attention' ? '有运行或会话需要核对，请到待处理事项查看。' : project.status === 'closed' ? '当前项目未打开，请先重新打开项目。' : `${scope}未暂停，仍按现有权限与预算推进。`}</p>}
        </section>
      </>}
      {message && <p className="notice success" role="status">{message}</p>}
      <CommandNotice command={command} connected={connected || command.uncertain} onReview={async () => setLatest(await apiRef.current.project(projectId))}/><CommandAuthentication error={command.error}/>
      {command.error && !command.uncertain && !command.conflict && !latest && <Button disabled={!connected || command.locked} onClick={() => { command.clear(); setAttempt(value => value + 1); }}>重新读取状态</Button>}
      {latest && <section className="conflict-review panel sunken"><h3>当前推进状态 · v{latest.version}</h3><p>{latest.status === 'paused' ? '仍处于暂停' : '已不在暂停状态'} · 已用 {turnUsage(latest.authorization)}</p><Button disabled={!connected || command.locked} onClick={() => { setSnapshot(current => current ? { ...current, project: latest } : null); setLatest(null); command.clear(); }}>按当前状态继续</Button></section>}
    </div><ModalFooter><Button disabled={command.locked} onClick={onClose}>返回派发</Button></ModalFooter>
  </Modal>{editing && project && <AuthorizationDialog api={api} project={project} connected={connected} onClose={closeAuthorization} onSaved={next => { setSnapshot(current => current ? { ...current, project: next } : null); setMessage('授权已保存，推进状态不变。'); closeAuthorization(); }} onFailure={onFailure} onRefresh={refreshProject}/>}</>;
}
