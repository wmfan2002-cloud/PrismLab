import { useId, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { asApiError, newId, type ApiClient, type ApiError, type CommandResponse, type CriterionAssessment, type ReviewOutcome, type TaskDetail } from '../api';
import { Modal, RequirementView } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import RunRevisionFacts from '../RunRevisionFacts';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import { useCommand, useLatest } from '../chat/useCommand';
import { useLabActivity } from '../labActivity';
import { reviewAssessments, reviewIssue, type ReviewIssue } from './reviewFields';
import type { AgentInstance } from '../chat/types';

export default function TaskReviewDialog({ api, projectId, task, instances = [], connected, onClose, onSaved, onFailure }: {
  api: ApiClient; projectId: string; task: TaskDetail; instances?: AgentInstance[]; connected: boolean;
  onClose: () => void; onSaved: (response: CommandResponse) => void; onFailure: (error: ApiError) => void;
}) {
  const active = useLabActivity(); const command = useCommand(onFailure); const apiRef = useLatest(api);
  const [context] = useState({ projectId, taskId: task.id, conversationId: api.conversationId });
  const [base, setBase] = useState(task); const [latest, setLatest] = useState<TaskDetail | null>(null);
  const [submission] = useState(() => task.submissions.find(item => item.id === task.current_review_candidate_id));
  const [requirements] = useState(() => task.revisions.find(item => item.number === submission?.revision)?.requirements);
  const [assessments, setAssessments] = useState<CriterionAssessment[]>(() => (requirements?.acceptance_criteria ?? []).map((_, index) => ({ criterion_index: index, verdict: 'uncertain', evidence: [{ source: 'user_confirmation', detail: '' }] })));
  const [outcome, setOutcome] = useState<ReviewOutcome>('accepted'); const [reason, setReason] = useState('');
  const [issue, setIssue] = useState<ReviewIssue | null>(null); const [criteriaOpen, setCriteriaOpen] = useState(true);
  const [reading, setReading] = useState(false); const [readError, setReadError] = useState('');
  const form = useRef<HTMLFormElement>(null); const id = useId();
  const contextChanged = context.projectId !== projectId || context.taskId !== task.id || context.conversationId !== api.conversationId;
  const liveChanged = !contextChanged && BigInt(task.version) > BigInt(base.version);
  const current = latest && BigInt(latest.version) >= BigInt(task.version) ? latest : task;
  const sameCandidate = !!submission && current.current_review_candidate_id === submission.id && current.current_revision.number === submission.revision;
  const canAdopt = !contextChanged && sameCandidate && !!current.execution_actions?.includes('review');
  const canReview = !!submission && !!requirements && base.current_review_candidate_id === submission.id && base.current_revision.number === submission.revision && !!base.execution_actions?.includes('review');
  const blocked = !active || !connected || contextChanged || !canReview || liveChanged || !!latest || reading || command.locked || command.conflict;
  const complete = assessments.filter(item => item.verdict === 'satisfied' && item.evidence.some(evidence => evidence.detail.trim())).length;
  const entered = reviewAssessments(assessments).length;
  const run = base.runs.find(item => item.id === submission?.run_id);
  useLayoutEffect(() => {
    if (!issue) return;
    const field = form.current?.querySelector<HTMLElement>(`[data-review-field="${issue.field}"]`);
    const details = field?.closest('details');
    if (details) { details.open = true; setCriteriaOpen(true); }
    field?.focus();
  }, [issue]);
  const field = (name: ReviewIssue['field']) => ({ 'data-review-field': name, 'aria-invalid': issue?.field === name || undefined, 'aria-describedby': issue?.field === name ? `${id}-issue` : undefined });
  const errorFor = (name: ReviewIssue['field']) => issue?.field === name ? <p id={`${id}-issue`} className="task-field-issue" role="alert">{issue.message}</p> : null;
  function assess(index: number, change: Partial<CriterionAssessment>) {
    setAssessments(current => current.map((item, position) => position === index ? { ...item, ...change } : item));
    if (issue?.field === `verdict-${index}` || issue?.field === `evidence-${index}`) setIssue(null);
  }
  function submit(event: FormEvent) {
    event.preventDefault(); if (blocked || !submission) return;
    const next = reviewIssue(outcome, assessments, reason); setIssue(next); if (next) return;
    const taskId = base.id;
    const body = { command_id: newId('command'), expected_version: base.version, revision: submission.revision, submission_id: submission.id, outcome, rationale: reason.trim(), assessments: reviewAssessments(assessments) };
    command.execute(() => apiRef.current.forProject(context.projectId).reviewTask(taskId, body), onSaved);
  }
  async function loadLatest() {
    if (!active || !connected || contextChanged || reading || command.locked) return;
    setReading(true); setReadError('');
    try { setLatest(await api.forProject(context.projectId).task(context.taskId)); }
    catch (error) { const next = asApiError(error); setReadError(next.message); onFailure(next); }
    finally { setReading(false); }
  }
  return <Modal title="验收当前提交" className="task-review-dialog" onClose={onClose} closeDisabled={command.locked} wide>
    <form ref={form} className="editor-form" onSubmit={submit} noValidate><div className="modal-body">
      <p className="form-intro">{requirements?.goal ?? base.current_revision.requirements.goal}</p>
      {submission && <section className="review-submission" aria-label="本次验收的提交"><header><h3>本次提交 · r{submission.revision}</h3>{run && <span>第 {base.runs.indexOf(run) + 1} 次尝试</span>}</header><p className="review-submission-summary">{submission.summary}</p>
        <section className="execution-review-facts" aria-label="提交检查与产物"><div><h4>执行者提交的检查</h4>{submission.checks.length ? <ul>{submission.checks.map((item, index) => <li key={index}>{item}</li>)}</ul> : <p>未列出检查记录。</p>}</div><div><h4>产物</h4>{submission.artifacts.length ? <ul>{submission.artifacts.map((item, index) => <li key={index}><code>{item}</code></li>)}</ul> : <p>未列出产物。</p>}</div></section>
        {!!submission.remaining_work.length && <div className="submission-remaining"><strong>执行者报告的未完成项</strong><ul>{submission.remaining_work.map((item, index) => <li key={index}>{item}</li>)}</ul></div>}
        {requirements && <details className="review-reference"><summary>本次完整要求 · r{submission.revision}</summary><RequirementView value={requirements}/></details>}
        {run && <details className="review-reference"><summary>本提交对应运行的送达与采用记录</summary><RunRevisionFacts run={run} instances={instances}/></details>}
      </section>}
      {!canReview && <p className="notice warning">当前提交或对应要求不可验收，请返回任务核对。</p>}
      {base.customization?.review_policy === 'user_required' && <p className="notice warning">此任务设有人工审核点，验收结论由你决定。</p>}
      <fieldset disabled={command.locked} className="form-fields review-decision">
        <label className="field">验收结果<select data-autofocus value={outcome} onChange={event => { const next = event.target.value as ReviewOutcome; setOutcome(next); setIssue(null); setCriteriaOpen(next === 'accepted' || entered > 0); }}><option value="accepted">验收通过</option><option value="needs_evidence">需要补充证据</option><option value="rework">退回返工</option></select></label>
        <p className="review-outcome-help">{outcome === 'accepted' ? '逐项确认已满足并填写依据，保存后完成本任务。' : outcome === 'needs_evidence' ? '说明缺少的证据，保存后保持待验收。' : '说明待改进内容，保存后回到待批准，后续执行仍需授权。'}</p>
        <details className="review-criteria" open={criteriaOpen}><summary onClick={event => { event.preventDefault(); setCriteriaOpen(value => !value); }}><strong>逐项核对{outcome === 'accepted' ? '' : '（可选）'}</strong><span>已满足且有依据 {complete} / {assessments.length} 项</span></summary>
          {outcome !== 'accepted' && <p className="choice-help">可仅填写下方验收说明；已作出的逐项判断需附依据，未判断的条目保持“尚不确定”。</p>}
          {requirements?.acceptance_criteria.map((criterion, index) => <section className="review-criterion" key={index}><h4>{index + 1}. {criterion}</h4><div className="field-columns"><div><label className="field">标准 {index + 1} 的结论<select {...field(`verdict-${index}`)} value={assessments[index].verdict} onChange={event => assess(index, { verdict: event.target.value as CriterionAssessment['verdict'] })}><option value="uncertain">尚不确定</option><option value="satisfied">已满足</option><option value="not_satisfied">未满足</option></select></label>{errorFor(`verdict-${index}`)}</div><label className="field">标准 {index + 1} 的依据来源<select value={assessments[index].evidence[0]?.source ?? 'user_confirmation'} onChange={event => assess(index, { evidence: [{ source: event.target.value as CriterionAssessment['evidence'][number]['source'], detail: assessments[index].evidence[0]?.detail ?? '' }] })}><option value="user_confirmation">用户核实</option><option value="executor_report">执行者报告</option><option value="lab_observation">Lab 观察记录</option></select></label></div><div><label className="field">标准 {index + 1} 的依据<textarea {...field(`evidence-${index}`)} rows={2} value={assessments[index].evidence[0]?.detail ?? ''} onChange={event => assess(index, { evidence: [{ source: assessments[index].evidence[0]?.source ?? 'user_confirmation', detail: event.target.value }] })} placeholder="写明已核对的内容与结果"/></label>{errorFor(`evidence-${index}`)}</div></section>)}
        </details>
        <div><label className="field">验收说明<textarea {...field('rationale')} required rows={3} value={reason} onChange={event => { setReason(event.target.value); if (issue?.field === 'rationale') setIssue(null); }} placeholder={outcome === 'accepted' ? '概括通过的理由与适用范围' : '说明还需补充或改进什么'}/></label>{errorFor('rationale')}</div>
      </fieldset>
      <CommandNotice command={command} connected={active && !contextChanged && (connected || command.uncertain)}/><CommandAuthentication error={command.error}/>
      {(liveChanged || command.conflict) && !latest && !command.uncertain && <div className="notice warning"><div><p>任务记录已变化，先核对当前提交；你的判断与说明保持。</p><button type="button" className="text-button" onClick={() => void loadLatest()} disabled={!active || !connected || reading || contextChanged}>{reading ? '正在读取…' : '载入最新版本'}</button></div></div>}
      {readError && <ErrorNotice tone="error" role="alert" summary="任务没有载入，请重试。" detail={readError}/>}
      {latest && <section className="conflict-review panel sunken" aria-label="核对当前验收对象"><h3>当前已保存要求 · r{current.current_revision.number}</h3><p>{current.current_revision.requirements.goal}</p><p>{canAdopt ? '待验收仍是同一份提交。' : '待验收提交或任务状态已改变，请返回任务重新打开验收。'}</p><details><summary>查看当前完整要求</summary><RequirementView value={current.current_revision.requirements}/></details>{canAdopt && <button type="button" className="button secondary" disabled={!active || !connected || command.locked} onClick={() => { setBase(current); setLatest(null); setReadError(''); command.clear(); }}>保留当前编辑</button>}</section>}
      {contextChanged && <p className="notice warning">当前工作区或任务已切换，请回到原任务继续。</p>}
      {!active && <p className="notice warning">后台退出流程已启动，暂不能提交。</p>}
      {active && !connected && !command.uncertain && <p className="notice warning">连接恢复后可继续保存。</p>}
    </div><footer className="modal-footer"><span className="footer-context">{outcome === 'accepted' ? `已满足且有依据 ${complete} / ${assessments.length} 项` : entered ? `保留 ${entered} 项判断` : '验收决定'}{outcome === 'accepted' && complete < assessments.length && <button type="button" className="text-button" disabled={command.locked} onClick={() => setIssue(reviewIssue(outcome, assessments, reason))}>定位待核对项</button>}</span><button type="button" className="button secondary" onClick={onClose} disabled={command.locked}>返回</button><button className="button primary" disabled={blocked}>{command.busy ? '正在提交…' : '保存验收结论'}</button></footer></form>
  </Modal>;
}
