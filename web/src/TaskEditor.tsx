import { useEffect, useId, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { ArrowRight, LoaderCircle, LockKeyhole, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError, newId, type Action, type CommandResponse, type CreateTask, type Requirements, type TaskCommand, type TaskDetail } from './api';
import { EMPTY_REQUIREMENTS, Modal, RequirementView, TextButton, errorText, splitLines } from './ui';
import { useLabActivity, useLabWork } from './labActivity';
import { defaultFineRules, FineRulesEditor } from './customization/FineRules';
import { fineRuleIssue, fineRuleSummary, normalizeFineRules, type FineRuleIssue } from './customization/fineRuleFields';
import type { DispatchRule } from './execution/types';
import { ErrorNotice } from './settings/ErrorNotice';

export type EditorMode =
  | { kind: 'create'; preset?: Requirements }
  | { kind: 'revise'; task: TaskDetail }
  | { kind: 'control'; task: TaskDetail; action: Exclude<Action, 'revise'> };
type FrozenRequest = { kind: 'create'; body: CreateTask } | { kind: 'command'; taskId: string; body: TaskCommand };
type RequirementField = 'goal' | 'scope' | 'deliverables' | 'criteria' | 'reason';
type FieldIssue = { field: RequirementField; message: string } | FineRuleIssue;
type Props = {
  mode: EditorMode; api: ApiClient; connected: boolean; authenticationRequired: boolean; workspaceChanged?: boolean;
  onSaved: (response: CommandResponse) => void; onClose: () => void;
  onFailure: (error: ApiError) => void; onRefresh: () => Promise<void>; onReconnect: (token: string) => void;
};
const CONTROL_LABEL = { pause: '暂停任务', resume: '恢复任务', cancel: '取消任务', reopen: '重新打开任务' };

export default function TaskEditor({ mode, api, connected, authenticationRequired, workspaceChanged = false, onSaved, onClose, onFailure, onRefresh, onReconnect }: Props) {
  const labActive = useLabActivity();
  const initial = mode.kind === 'create' ? mode.preset ?? EMPTY_REQUIREMENTS : mode.task.current_revision.requirements;
  const [goal, setGoal] = useState(initial.goal);
  const [scope, setScope] = useState(initial.work_scope);
  const [deliverables, setDeliverables] = useState(initial.deliverables.join('\n'));
  const [criteria, setCriteria] = useState(initial.acceptance_criteria.join('\n'));
  const [fineRules, setFineRules] = useState(initial.fine_rules ?? (mode.kind === 'create' ? defaultFineRules() : { mode: 'all_ask' as const }));
  const [reason, setReason] = useState('');
  const [destination, setDestination] = useState<'review' | 'rework'>('rework');
  const [base, setBase] = useState(mode.kind === 'create' ? null : mode.task);
  const [latest, setLatest] = useState<TaskDetail | null>(null);
  const [frozen, setFrozen] = useState<FrozenRequest | null>(null);
  const [unresolved, setUnresolved] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const [busy, setBusy] = useState(false);
  const [checking, setChecking] = useState(false);
  const [token, setToken] = useState('');
  const [rules, setRules] = useState<DispatchRule[]>([]);
  const [ruleRequired, setRuleRequired] = useState<boolean | null>(null);
  const [selectedRule, setSelectedRule] = useState<{ rule_id: string; version: string } | null>(null);
  const [ruleException, setRuleException] = useState(false);
  const [ruleError, setRuleError] = useState('');
  const [ruleReadError, setRuleReadError] = useState('');
  const [ruleRefresh, setRuleRefresh] = useState(0);
  const [issue, setIssue] = useState<FieldIssue | null>(null);
  const form = useRef<HTMLFormElement>(null); const issueId = useId();
  const uncertain = !!frozen && unresolved;
  const locked = busy || uncertain;
  const conflict = error?.code === 'version_conflict' || error?.code === 'invalid_transition';
  const title = mode.kind === 'create' ? '新建任务' : mode.kind === 'revise' ? '修订任务要求' : CONTROL_LABEL[mode.action];
  const editRequirements = mode.kind !== 'control';
  useLabWork('任务表单提交正在处理', 'pending', busy);
  useLabWork('任务表单提交结果尚未确认', 'uncertain', uncertain);
  useEffect(() => {
    let current = true;
    if (mode.kind === 'create' && connected) void api.workspace().then(workspace => Promise.all([
      api.ruleEnforcement(workspace.project_id), api.dispatchRules(workspace.project_id),
    ])).then(([state, list]) => {
      if (current) { setRuleRequired(state.enabled); setRules(list.items); setRuleReadError(''); }
    }, failure => { if (current) setRuleReadError(asApiError(failure).message); });
    return () => { current = false; };
  }, [api, connected, mode.kind, ruleRefresh]);
  useLayoutEffect(() => {
    if (!issue) return;
    const input = form.current?.querySelector<HTMLElement>(`[data-task-field="${issue.field}"]`);
    const details = input?.closest('details'); if (details) details.open = true;
    input?.focus();
  }, [issue]);
  const field = (name: RequirementField) => ({ 'data-task-field': name, 'aria-invalid': issue?.field === name || undefined, 'aria-describedby': issue?.field === name ? issueId : undefined });
  const errorFor = (name: RequirementField) => issue?.field === name ? <p id={issueId} className="task-field-issue" role="alert">{issue.message}</p> : null;
  function edited(name: RequirementField) { if (issue?.field === name) setIssue(null); }

  function request(): FrozenRequest {
    const fine_rules = normalizeFineRules(fineRules);
    const requirements = { goal: goal.trim(), work_scope: scope.trim(), deliverables: splitLines(deliverables), acceptance_criteria: splitLines(criteria), fine_rules };
    if (mode.kind === 'create') return { kind: 'create', body: { command_id: newId('command'), task_id: newId('task'), requirements,
      ...(selectedRule ? { rule_ref: selectedRule } : {}), ...(ruleException && !selectedRule ? { rule_exception: true } : {}) } };
    const action: TaskCommand['action'] = mode.kind === 'revise'
      ? { type: 'revise', expected_revision: base!.current_revision.number, reason: reason.trim(), requirements }
      : mode.action === 'resume' ? { type: 'resume' }
      : mode.action === 'reopen' ? { type: 'reopen', destination, reason: reason.trim() }
      : { type: mode.action, reason: reason.trim() };
    return { kind: 'command', taskId: base!.id, body: { command_id: newId('command'), expected_version: base!.version, action } };
  }
  async function execute(payload: FrozenRequest) {
    setBusy(true); setError(null); setFrozen(payload);
    try { onSaved(await (payload.kind === 'create' ? api.create(payload.body) : api.command(payload.taskId, payload.body))); }
    catch (failure) {
      const next = asApiError(failure); setError(next); onFailure(next);
      const stillUnresolved = next.uncertain || (unresolved && (next.status === 401 || next.status === 403));
      setUnresolved(stillUnresolved);
      if (!stillUnresolved) setFrozen(null);
    }
    finally { setBusy(false); }
  }
  function submit(event: FormEvent) {
    event.preventDefault();
    if (!connected || !labActive || workspaceChanged || busy || conflict || unavailable) return;
    if (frozen) { void execute(frozen); return; }
    if (mode.kind === 'create' && ruleRequired && !selectedRule && !ruleException) { setRuleError('请选择派工规则，或明确确认这一项规则外任务。'); return; }
    const fields: [RequirementField, string, string][] = editRequirements ? [
      ['goal', goal, '请填写任务目标。'], ['scope', scope, '请说明工作范围与边界。'],
      ['deliverables', deliverables, '请填写至少一项交付内容，每行一项。'], ['criteria', criteria, '请填写至少一项可检查的完成标准，每行一项。'],
    ] : [];
    if (mode.kind !== 'create' && !(mode.kind === 'control' && mode.action === 'resume')) fields.push(['reason', reason, '请说明这次变更的原因。']);
    for (const [name, value, message] of fields) {
      if (!value.trim() || value.length > 16000) { setError(null); setIssue({ field: name, message: value.trim() ? '此项最多填写 16000 个字符。' : message }); return; }
    }
    const nextIssue = editRequirements ? fineRuleIssue(fineRules) : null;
    setIssue(nextIssue);
    if (nextIssue) { setError(null); return; }
    void execute(request());
  }
  async function loadLatest() {
    if (!base) return;
    setChecking(true);
    try { setLatest(await api.task(base.id)); }
    catch (failure) { const next = asApiError(failure); onFailure(next); setError(next); }
    finally { setChecking(false); }
  }
  function acceptLatest() {
    setBase(latest); setLatest(null); setFrozen(null); setUnresolved(false); setError(null);
  }
  const action = mode.kind === 'revise' ? 'revise' : mode.kind === 'control' ? mode.action : null;
  const unavailable = !!base && !!action && !base.available_actions.includes(action);

  return <Modal title={title} onClose={onClose} closeDisabled={locked} wide={editRequirements}>
    <form ref={form} onSubmit={submit} noValidate className="editor-form">
      <div className="modal-body">
        {mode.kind === 'create' ? null
          : <div className="editing-context panel sunken"><span className="eyebrow">{mode.kind === 'revise' ? `基于修订 r${base!.current_revision.number}` : '操作对象'}</span><p>{base!.current_revision.requirements.goal}</p></div>}
        {mode.kind === 'control' && <div className={`control-explanation ${mode.action === 'cancel' ? 'warning' : ''}`}>
          {mode.action === 'pause' && '暂停后续推进，已有要求与运行记录保留。'}
          {mode.action === 'resume' && '恢复任务控制，不会启动 Agent。'}
          {mode.action === 'cancel' && '取消后任务只读，要求、修订与结果保留。'}
          {mode.action === 'reopen' && '保留已完成记录，重新开启验收或返工。'}
        </div>}
        <fieldset disabled={locked} className="form-fields">
          {editRequirements && <>
            <div><label className="field"><span className="task-field-label">目标</span><textarea {...field('goal')} data-autofocus rows={2} required maxLength={16000} value={goal} onChange={event => { setGoal(event.target.value); edited('goal'); }} placeholder="例如：评估新的检索方法能否改善长文档问答" /></label>{errorFor('goal')}</div>
            <div><label className="field"><span className="task-field-label">工作范围</span><textarea {...field('scope')} rows={2} required maxLength={16000} value={scope} onChange={event => { setScope(event.target.value); edited('scope'); }} placeholder="约定可使用的材料、方法与边界" /></label>{errorFor('scope')}</div>
            <div className="field-columns"><div><label className="field"><span className="task-field-label">交付内容 <span className="field-hint">每行一项</span></span><textarea {...field('deliverables')} rows={3} required maxLength={16000} value={deliverables} onChange={event => { setDeliverables(event.target.value); edited('deliverables'); }} placeholder={'方法比较报告\n可复现的实验记录'} /></label>{errorFor('deliverables')}</div>
              <div><label className="field"><span className="task-field-label">完成标准 <span className="field-hint">每行一项</span></span><textarea {...field('criteria')} rows={3} required maxLength={16000} value={criteria} onChange={event => { setCriteria(event.target.value); edited('criteria'); }} placeholder={'结论有数据或来源支撑\n记录实验设置和局限'} /></label>{errorFor('criteria')}</div></div>
          </>}
          {mode.kind === 'control' && mode.action === 'reopen' && <label className="field">重新打开到<select value={destination} onChange={event => setDestination(event.target.value as 'review' | 'rework')}><option value="rework">返工 · 继续完善要求或结果</option><option value="review">验收 · 重新审查已有结果</option></select></label>}
          {mode.kind !== 'create' && !(mode.kind === 'control' && mode.action === 'resume') && <div><label className="field">{mode.kind === 'revise' ? '修订原因' : '操作原因'}<textarea {...field('reason')} data-autofocus={mode.kind === 'control' || undefined} rows={2} required maxLength={16000} value={reason} onChange={event => { setReason(event.target.value); edited('reason'); }} placeholder={mode.kind === 'revise' ? '说明为什么调整' : '说明这次操作的原因'} /></label>{errorFor('reason')}</div>}
          {mode.kind === 'create' && <section className="execution-rules"><label className="field">派工规则{!ruleRequired && <span className="field-hint">可选</span>}<select value={selectedRule ? JSON.stringify(selectedRule) : ''} onChange={event => { setSelectedRule(event.target.value ? JSON.parse(event.target.value) : null); setRuleException(false); setRuleError(''); }}><option value="">{ruleRequired ? '选择规则或确认本任务例外' : '普通任务 · 不引用规则'}</option>{selectedRule && !rules.some(rule => rule.rule_id === selectedRule.rule_id && rule.version === selectedRule.version) && <option value={JSON.stringify(selectedRule)}>已选规则 {selectedRule.rule_id} · v{selectedRule.version}</option>}{rules.map(rule => <option key={rule.rule_id} value={JSON.stringify({ rule_id: rule.rule_id, version: rule.version })}>{rule.definition.name} · v{rule.version}</option>)}</select></label>
            {ruleRequired && !selectedRule && <label className="execution-checkbox"><input type="checkbox" checked={ruleException} onChange={event => { setRuleException(event.target.checked); setRuleError(''); }}/><span>我确认创建这一项规则外任务，实际派工仍按原成员、权限和预算</span></label>}
            {ruleReadError && <ErrorNotice tone="warning" summary="派工规则没有载入，请重试。" detail={ruleReadError} action={<TextButton disabled={!connected} onClick={() => setRuleRefresh(value => value + 1)}>重新读取</TextButton>}/>}{ruleError && <p className="notice error" role="alert">{ruleError}</p>}
          </section>}
          {editRequirements && <details className="task-tool-rules"><summary><strong>精细模式的工具规则</strong><span>{fineRuleSummary(fineRules)}</span></summary><FineRulesEditor value={fineRules} onChange={value => { setFineRules(value); if (issue && !['goal', 'scope', 'deliverables', 'criteria', 'reason'].includes(issue.field)) setIssue(null); }} issue={issue}/></details>}
        </fieldset>
        {error && <ErrorNotice role="alert" title={uncertain ? '尚未确认是否保存成功' : '暂未保存'} summary={errorText(error.code, error.message)} detail={error.message} action={conflict && !latest ? <TextButton onClick={() => void loadLatest()} disabled={checking || !connected}>{checking ? '正在读取…' : '载入最新版本'} <ArrowRight size={14}/></TextButton> : undefined}>{uncertain && <p>输入已锁定，重试同一请求不会重复创建或执行。</p>}</ErrorNotice>}
        {latest && <section className="conflict-review panel sunken"><h3>当前已保存的修订 r{latest.current_revision.number}</h3><p>上方保留了你的输入，请核对后继续。</p><RequirementView value={latest.current_revision.requirements}/>
          {action && latest.available_actions.includes(action) ? <button type="button" className="button secondary" onClick={acceptLatest}>保留当前编辑</button> : <p className="notice warning">最新状态不再允许此操作，你的输入仍保留。</p>}
        </section>}
        {workspaceChanged && <div className="notice warning" role="alert">服务已切换到另一个工作区；草稿仍保留。</div>}
        {!labActive && <p className="notice warning">后台正在退出，表单不能提交，当前输入已保留。</p>}
        {labActive && !connected && !workspaceChanged && <div className="notice warning"><LockKeyhole size={16}/><div><strong>{authenticationRequired ? '重新连接工作区' : '连接已中断，输入已保留'}</strong>
          {authenticationRequired ? <div className="inline-connect"><label className="sr-only" htmlFor="editor-token">启动密钥</label><input id="editor-token" type="password" autoComplete="off" value={token} onChange={event => setToken(event.target.value)} placeholder="粘贴本次启动密钥"/><button type="button" className="button secondary" disabled={!token.trim()} onClick={() => { onReconnect(token.trim()); setToken(''); }}>连接</button></div>
            : <button type="button" className="text-button" onClick={() => void onRefresh()}><RefreshCw size={14}/>重新检查连接</button>}
        </div></div>}
        {unavailable && <p className="notice warning">最新状态不再允许此操作，请关闭并查看任务。</p>}
      </div>
      <footer className="modal-footer">{mode.kind === 'revise' && <span className="footer-context">旧要求与结果会保留</span>}
        <button type="button" className="button secondary" onClick={onClose} disabled={locked}>返回</button>
        <button type="submit" className={`button ${mode.kind === 'control' && mode.action === 'cancel' ? 'danger' : 'primary'}`} disabled={!connected || !labActive || workspaceChanged || busy || !!conflict || unavailable}>
          {busy && <LoaderCircle size={14} className="spin"/>}{busy ? '正在保存…' : uncertain ? '重试原请求' : mode.kind === 'create' ? '创建任务' : mode.kind === 'revise' ? '保存新修订' : CONTROL_LABEL[mode.action]}
        </button>
      </footer>
    </form>
  </Modal>;
}
