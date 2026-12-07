import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ArrowUpRight, Check, Copy, RefreshCw, ShieldCheck } from 'lucide-react';
import { asApiError, newId, type ApiClient, type ApiError, type TaskDetail } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, Field, IconButton, InlineLoading, Notice, StatusChip } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import { instanceName } from '../chat/labels';
import {
  OPTIONAL_RESEARCH_STRATEGY_PACKS,
  formatIndependentReviewPrompt,
  getResearchStrategyPack,
  type IndependentReviewPromptContext,
  type ResearchStrategyPack,
  type ResearchStrategyPackId,
} from '../chat/researchStrategyPacks';
import type { AgentInstance } from '../chat/types';
import { useLabActivity, useLabWork } from '../labActivity';
import type { DispatchRule } from '../execution/types';
import MaterialVersionPreview from '../materials/MaterialVersionPreview';
import type { MaterialRef } from '../materials/types';
import IndependentReviewItem from './IndependentReviewItem';
import type { IndependentReviewItem as ReviewItem, IndependentReviewRequestWrite, IndependentReviews } from './IndependentReviewTypes';

type SettingDraft = { taskVersion: string; settingVersion: string; enabled: boolean; reviewer: string };
type RequestDraft = { taskVersion: string; settingVersion: string; revision: number; submissionId: string; reviewer: string };

function buildReviewPromptContext(task: TaskDetail, request: RequestDraft): IndependentReviewPromptContext {
  const revision = task.revisions?.find(item => item.number === request.revision) ?? task.current_revision;
  const submission = task.submissions?.find(item => item.id === request.submissionId);
  const run = submission ? task.runs?.find(item => item.id === submission.run_id) : undefined;
  return {
    task_id: task.id,
    revision: request.revision,
    submission_id: request.submissionId,
    run_id: submission?.run_id ?? null,
    instance_id: run?.instance_id ?? null,
    requirements: revision?.requirements ?? null,
    summary: submission?.summary ?? null,
    artifacts: submission?.artifacts ?? null,
    checks: submission?.checks ?? null,
    remaining_work: submission?.remaining_work ?? null,
    outcome: submission?.outcome ?? null,
  };
}

function formatStrategyGuidance(pack: ResearchStrategyPack, task: TaskDetail, request: RequestDraft): string {
  const formatted = formatIndependentReviewPrompt(pack, buildReviewPromptContext(task, request));
  if (formatted) return formatted;
  return [
    `策略包：${pack.id} · ${pack.title}`,
    pack.summary,
    '',
    '关注要点：',
    ...pack.skills.map(skill => `- ${skill.title}：${skill.purpose}`),
    '',
    '核查边界：',
    ...pack.guardrails.map(rule => `- ${rule}`),
  ].join('\n');
}

function stripAppliedGuidance(current: string, applied: string): string {
  if (!applied) return current;
  const trimmedCurrent = current.trim();
  const trimmedApplied = applied.trim();
  if (trimmedCurrent === trimmedApplied) return '';
  const suffix = `\n\n${trimmedApplied}`;
  if (current.endsWith(suffix)) return current.slice(0, -suffix.length);
  if (current.startsWith(`${trimmedApplied}\n\n`)) return current.slice(trimmedApplied.length + 2);
  return current;
}

function applyStrategyGuidance(current: string, previousApplied: string, nextGuidance: string): string {
  const base = stripAppliedGuidance(current, previousApplied).trimEnd();
  return base ? `${base}\n\n${nextGuidance}` : nextGuidance;
}

/** An advisory review creates an ordinary Task; its existing dispatch and acceptance controls remain the entry points. */
export default function IndependentReviewPanel({ api, projectId, task, connected: serviceConnected, visible = true, instances = [], onFailure, onPendingChange, onOpenTask, onOpenRun }: {
  api: ApiClient; projectId: string; task: TaskDetail; connected: boolean; visible?: boolean;
  instances?: AgentInstance[]; onFailure: (error: ApiError) => void; onPendingChange?: (pending: boolean) => void;
  onOpenTask?: (taskId: string) => void; onOpenRun?: (taskId: string, runId: string) => void;
}) {
  const active = useLabActivity(); const connected = serviceConnected && active;
  const command = useCommand(onFailure); const apiRef = useLatest(api); const failure = useLatest(onFailure);
  const [data, setData] = useState<IndependentReviews | null>(null); const dataRef = useLatest(data);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [moreError, setMoreError] = useState('');
  const [settings, setSettings] = useState<SettingDraft | null>(null); const [request, setRequest] = useState<RequestDraft | null>(null);
  const [feedback, setFeedback] = useState(''); const [savedTask, setSavedTask] = useState<string | null>(null);
  const [rules, setRules] = useState<DispatchRule[]>([]); const [ruleRequired, setRuleRequired] = useState<boolean | null>(null);
  const [selectedRule, setSelectedRule] = useState<{ rule_id: string; version: string } | null>(null); const [ruleException, setRuleException] = useState(false);
  const [ruleError, setRuleError] = useState(''); const [ruleLoading, setRuleLoading] = useState(false); const [ruleRefresh, setRuleRefresh] = useState(0);
  const [preview, setPreview] = useState<MaterialRef | null>(null); const section = useRef<HTMLElement>(null);
  const [selectedPackId, setSelectedPackId] = useState<ResearchStrategyPackId | null>(null);
  const [reviewGuidance, setReviewGuidance] = useState('');
  const lastAppliedGuidance = useRef('');
  const opener = useRef<HTMLElement | null>(null); const viewport = useRef<HTMLElement | null>(null); const scroll = useRef(0); const returning = useRef(false);
  const generation = useRef(0); const reading = useRef(false); const locked = useLatest(command.locked);
  const pending = command.locked || !!settings || !!request; const pendingChange = useLatest(onPendingChange);
  useLabWork('独立审查设置与请求', 'draft', !!settings || !!request);
  useEffect(() => { pendingChange.current?.(pending); return () => pendingChange.current?.(false); }, [pending, pendingChange]);
  useLayoutEffect(() => {
    if (!visible || preview || !returning.current) return;
    returning.current = false; if (viewport.current) viewport.current.scrollTop = scroll.current;
    if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
  }, [visible, preview]);

  const read = useCallback(async (more = false) => {
    if (!connected || !visible || reading.current || locked.current || more && !dataRef.current?.next_after) return;
    const expected = generation.current; reading.current = true; setLoading(true);
    try {
      const next = await api.independentReview(projectId).read(task.id, more ? dataRef.current?.next_after : null);
      if (generation.current === expected) { setData(previous => mergeReviews(previous, next, more)); if (more) setMoreError(''); else setError(''); }
    } catch (failed) {
      if (generation.current === expected) { const next = asApiError(failed); if (more) setMoreError(next.message); else setError(next.message); failure.current(next); }
    } finally { if (generation.current === expected) { reading.current = false; setLoading(false); } }
  }, [api, projectId, task.id, connected, visible, locked, dataRef, failure]);
  useEffect(() => {
    generation.current++; reading.current = false;
    if (!connected || !visible) { setLoading(false); }
    return () => { generation.current++; reading.current = false; };
  }, [read, connected, visible]);
  usePushDrivenRefresh({
    enabled: connected && visible,
    scopeKey: read,
    onRefresh: () => read(),
    topics: ['conversation'],
    match: (topic, payload) => topic === 'resync' || (topic === 'conversation' && (payload as { project_id: string }).project_id === projectId),
    debounceMs: 500,
    liveFallbackMs: 45_000,
    fallbackMs: 8_000,
    refreshOnFocus: false,
  });

  const requesting = !!request;
  useEffect(() => {
    if (!requesting || !connected) return;
    let current = true; setRuleLoading(true);
    Promise.all([api.ruleEnforcement(projectId), api.dispatchRules(projectId)]).then(([state, list]) => {
      if (current) { setRuleRequired(state.enabled); setRules(list.items); setRuleError(''); }
    }, failed => { if (current) { const next = asApiError(failed); setRuleError(next.message); failure.current(next); } })
      .finally(() => { if (current) setRuleLoading(false); });
    return () => { current = false; };
  }, [api, projectId, connected, requesting, ruleRefresh, failure]);

  async function refresh(): Promise<IndependentReviews> {
    const expected = ++generation.current; reading.current = true; setLoading(true);
    try {
      const next = await apiRef.current.independentReview(projectId).read(task.id);
      if (generation.current === expected) { setData(previous => mergeReviews(previous, next, false)); setError(''); setMoreError(''); } return next;
    } catch (failed) { const next = asApiError(failed); if (generation.current === expected) { setError(next.message); failure.current(next); } throw next; }
    finally { if (generation.current === expected) { reading.current = false; setLoading(false); } }
  }
  function accept(next: IndependentReviews, requestedItem?: ReviewItem) {
    generation.current++; reading.current = false; setLoading(false);
    setData(previous => {
      const merged = mergeReviews(previous, next, false);
      if (!requestedItem) return merged;
      const exact = refreshSourceState(requestedItem, next);
      const included = merged.items.some(item => item.request.id === exact.request.id);
      return { ...merged, items: included ? merged.items.map(item => item.request.id === exact.request.id ? exact : item) : [...merged.items, exact] };
    }); setError(''); setMoreError('');
  }
  async function reviewLatest() {
    const next = await refresh();
    setSettings(previous => previous ? { ...previous, taskVersion: next.task_version, settingVersion: next.setting.version } : null);
    setRequest(null); setSelectedPackId(null); setReviewGuidance(''); lastAppliedGuidance.current = ''; if (request) setFeedback('状态已更新，请重新选择当前提交并核对。');
  }
  function chooseSettings(enabled: boolean) {
    if (!data || data.control === 'cancelled' || error || command.locked) return;
    command.clear(); setFeedback(''); setSavedTask(null); setRequest(null); setSelectedPackId(null); setReviewGuidance(''); lastAppliedGuidance.current = '';
    setSettings({ taskVersion: data.task_version, settingVersion: data.setting.version, enabled, reviewer: data.setting.reviewer_instance_id ?? '' });
  }
  function saveSettings() {
    if (!settings || !connected || data?.control === 'cancelled' || error || command.locked || decisionConflict || settings.enabled && !selectedEligible) return;
    const body = { command_id: newId('independent-review-setting'), expected_task_version: settings.taskVersion,
      expected_setting_version: settings.settingVersion, enabled: settings.enabled, reviewer_instance_id: settings.enabled ? settings.reviewer : null, change_note: '' };
    command.execute(() => apiRef.current.independentReview(projectId).settings(task.id, body), next => {
      accept(next.reviews); setSettings(null); setFeedback(next.setting.enabled ? `已启用，审查者为 ${instanceName(instances, next.setting.reviewer_instance_id)}。` : '已关闭后续独立审查；已有审查记录保留。');
    });
  }
  function chooseRequest() {
    if (!data?.current_submission_id || data.control === 'cancelled' || !data.setting.enabled || !data.setting.reviewer_instance_id || command.locked || error) return;
    command.clear(); setSettings(null); setFeedback(''); setSavedTask(null);
    setSelectedPackId(null); setReviewGuidance(''); lastAppliedGuidance.current = '';
    setSelectedRule(null); setRuleException(false); setRuleRequired(null); setRuleLoading(true); setRuleError('');
    setRequest({ taskVersion: data.task_version, settingVersion: data.setting.version, revision: data.revision, submissionId: data.current_submission_id, reviewer: data.setting.reviewer_instance_id });
  }
  function toggleStrategyPack(pack: ResearchStrategyPack) {
    if (!request || command.locked) return;
    command.clear();
    const previous = lastAppliedGuidance.current;
    if (selectedPackId === pack.id) {
      setSelectedPackId(null);
      setReviewGuidance(current => stripAppliedGuidance(current, previous));
      lastAppliedGuidance.current = '';
      return;
    }
    const nextGuidance = formatStrategyGuidance(pack, task, request);
    setSelectedPackId(pack.id);
    setReviewGuidance(current => applyStrategyGuidance(current, previous, nextGuidance));
    lastAppliedGuidance.current = nextGuidance;
  }
  function saveRequest() {
    if (!request || !connected || data?.control === 'cancelled' || error || requestChanged || !configuredEligible || command.locked || decisionConflict || ruleLoading || ruleRequired === null || ruleError || selectedRule && !selectedRuleEligible || ruleRequired && !selectedRule && !ruleException) return;
    const body: IndependentReviewRequestWrite = { command_id: newId('independent-review-request'), expected_task_version: request.taskVersion,
      expected_setting_version: request.settingVersion, revision: request.revision, submission_id: request.submissionId,
      ...(selectedRule ? { rule_ref: selectedRule } : {}), ...(!selectedRule && ruleException ? { rule_exception: true } : {}) };
    submitRequest(body);
  }
  function submitRequest(body: IndependentReviewRequestWrite) {
    command.execute(() => apiRef.current.independentReview(projectId).request(task.id, body), next => {
      accept(next.reviews, next.item); setRequest(null);
      setSavedTask(next.item.review_task_version ? next.item.request.review_task_id : null);
      setFeedback(next.item.review_task_version ? '审查任务已保存。打开该任务，沿原派发入口选择指定审查者执行。' : '原请求已保留，创建状态见下方记录。');
    });
  }
  function copyGuidance() {
    const text = reviewGuidance.trim();
    if (!text) return;
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(text).then(
        () => setFeedback('已复制可选审查视角指引，可在审查任务派发或对话中粘贴使用。'),
        () => setFeedback('未能访问剪贴板，请直接选中下方参考指引复制。'),
      );
      return;
    }
    setFeedback('当前环境不支持自动复制，请直接选中下方参考指引复制。');
  }
  function resumeSave(item: ReviewItem) {
    if (!connected || command.locked || item.creation_state === 'creation_stopped' || item.request.requested_by.role !== 'user') return;
    const original = item.request;
    submitRequest({ command_id: original.command_id, expected_task_version: original.source.task_version,
      expected_setting_version: original.setting_version, revision: original.source.revision, submission_id: original.source.submission_id,
      rule_ref: original.rule_ref, rule_exception: original.rule_exception });
  }
  function openMaterial(reference: MaterialRef) {
    opener.current = document.activeElement as HTMLElement | null;
    viewport.current = section.current?.closest<HTMLElement>('.detail-body, .worker-detail-body, .modal-body') ?? null;
    scroll.current = viewport.current?.scrollTop ?? 0; setPreview(reference);
  }
  const selectedEligible = !!data?.candidates.some(candidate => candidate.instance_id === settings?.reviewer && candidate.eligible);
  const configuredEligible = !!data?.candidates.some(candidate => candidate.instance_id === data.setting.reviewer_instance_id && candidate.eligible);
  const requestChanged = !!request && !!data && (request.taskVersion !== data.task_version || request.settingVersion !== data.setting.version
    || request.revision !== data.revision || request.submissionId !== data.current_submission_id || request.reviewer !== data.setting.reviewer_instance_id);
  const eligibleRules = rules.filter(rule => rule.definition.primary_instance_id === request?.reviewer || rule.definition.fallback_instance_ids.includes(request?.reviewer ?? ''));
  const selectedRuleEligible = !!selectedRule && eligibleRules.some(rule => rule.rule_id === selectedRule.rule_id && rule.version === selectedRule.version);
  const decisionConflict = command.conflict || !!command.error?.code.startsWith('independent_review_');
  const existing = data?.items.find(item => item.target_current && item.creation_state !== 'rule_exception_denied' && item.creation_state !== 'creation_stopped' && item.request.reviewer_instance_id === data.setting.reviewer_instance_id);
  const selectedPack = getResearchStrategyPack(selectedPackId);
  const unavailable = !connected || !data || !!error || command.locked || task.control === 'cancelled' || data.control === 'cancelled';

  return <section ref={section} className="independent-review-panel" aria-label="独立审查"><div hidden={!!preview} inert={!!preview}>
    <header className="independent-review-heading"><div><h3><ShieldCheck size={16} aria-hidden/>{data?.is_review_task ? '本任务的独立审查目标' : '独立审查'}</h3>
      {!data?.is_review_task && <p>单独核对这份提交，再由原任务主控或用户验收。</p>}</div>
      <div className="independent-review-heading-actions">{data && !data.is_review_task && <StatusChip tone="neutral">{data.setting.enabled ? '已启用' : data.setting.version === '0' ? '默认关闭' : '已关闭'}</StatusChip>}
        <IconButton size="sm" label="刷新独立审查状态" icon={<RefreshCw size={16}/>} disabled={!connected || loading || command.locked} onClick={() => void read()}/></div>
    </header>
    {error && <ErrorNotice compact tone="warning" summary="独立审查读取失败，请重试。" detail={error}><Button size="sm" disabled={!connected || loading || command.locked} onClick={() => void read()}>重新读取</Button></ErrorNotice>}
    {!data && loading && <InlineLoading>正在读取独立审查…</InlineLoading>}
    {!data && !connected && <p className="choice-help">恢复连接后可查看审查设置与记录。</p>}
    {feedback && <div className="independent-review-feedback" role="status"><Check size={14}/><p>{feedback}</p>{savedTask && onOpenTask && <Button size="sm" icon={<ArrowUpRight size={14}/>} disabled={command.locked} onClick={() => onOpenTask(savedTask)}>打开审查任务</Button>}</div>}
    {data && !data.is_review_task && <>
      {!settings ? <div className="independent-review-setting-row"><span>{data.setting.enabled ? <>审查者：<strong>{instanceName(instances, data.setting.reviewer_instance_id)}</strong></> : '需要时选择未参与本修订实现的团队实例。'}</span>
        <Button size="sm" variant="quiet" disabled={unavailable || !!request} onClick={() => chooseSettings(true)}>{data.setting.enabled ? '更改设置' : '启用独立审查'}</Button>
        {data.setting.enabled && <Button size="sm" variant="quiet" disabled={unavailable || !!request} onClick={() => chooseSettings(false)}>关闭</Button>}
      </div> : <form className="independent-review-form" onSubmit={event => { event.preventDefault(); saveSettings(); }}>
        <h4>审查设置</h4><label className="independent-review-checkbox"><input type="checkbox" checked={settings.enabled} disabled={command.locked} onChange={event => { setSettings({ ...settings, enabled: event.target.checked }); command.clear(); }}/><span>启用此任务的独立审查</span></label>
        {settings.enabled && <Field label="指定审查者" hint="同一运行时可选择不同实例。参与过本修订实现的实例不可选。"><select value={settings.reviewer} disabled={command.locked} onChange={event => { setSettings({ ...settings, reviewer: event.target.value }); command.clear(); }}>
          <option value="">请选择团队实例</option>{settings.reviewer && !data.candidates.some(candidate => candidate.instance_id === settings.reviewer) && <option value={settings.reviewer} disabled>已选实例不在当前团队</option>}
          {data.candidates.map(candidate => <option key={candidate.instance_id} value={candidate.instance_id} disabled={!candidate.eligible}>{candidate.label} · {candidate.runtime}{!candidate.eligible ? ' · 参与过本修订实现' : !candidate.available ? ' · 当前不可运行' : ''}</option>)}
        </select></Field>}
        {settings.enabled && !data.candidates.some(candidate => candidate.eligible) && <p className="choice-help">当前团队没有独立候选，请先添加另一个实例。</p>}
        <p className="choice-help">保存设置后，针对准确提交请求审查；已有审查保持原目标和指定实例。</p>
        <div className="independent-review-actions"><Button size="sm" disabled={command.locked} onClick={() => { setSettings(null); command.clear(); }}>取消</Button><Button size="sm" type="submit" variant="primary" busy={command.busy} disabled={unavailable || decisionConflict || settings.enabled && !selectedEligible}>保存设置</Button></div>
      </form>}
      {!settings && !request && data.setting.enabled && <div className="independent-review-request-row">{data.current_submission_id ? <>
        <span>当前提交 · 要求 r{data.revision}</span>{existing?.review_task_version && onOpenTask ? <Button size="sm" disabled={unavailable} onClick={() => onOpenTask(existing.request.review_task_id)}>打开当前审查任务</Button>
          : <Button size="sm" variant="secondary" disabled={unavailable || !configuredEligible} onClick={chooseRequest}>{existing ? '核对当前审查请求' : '请求当前提交审查'}</Button>}
        {!configuredEligible && <p className="choice-help">指定实例已不满足独立性或不在团队，请更改审查者。</p>}
      </> : <p className="choice-help">正式提交后，可对该提交请求独立审查。</p>}</div>}
      {request && <form className="independent-review-form" onSubmit={event => { event.preventDefault(); saveRequest(); }}><h4>确认固定审查目标</h4>
        <p>当前提交 · <strong>要求 r{request.revision}</strong> · 审查者 <strong>{instanceName(instances, request.reviewer)}</strong></p>
        <p className="choice-help">原要求、提交正文、来源运行与材料版本一并保存。该操作创建普通审查任务，派发沿原任务入口。</p>
        <div className="independent-review-strategy">
          <div className="independent-review-strategy-head">
            <span>可选审查视角：默认不启用</span>
            {selectedPack && <span className="independent-review-strategy-active">已选用：{selectedPack.title}</span>}
          </div>
          <div className="independent-review-strategy-chips" role="group" aria-label="可选审查视角">
            {OPTIONAL_RESEARCH_STRATEGY_PACKS.map(pack => (
              <button
                key={pack.id}
                type="button"
                className="independent-review-strategy-chip"
                aria-pressed={selectedPackId === pack.id}
                disabled={command.locked}
                title={pack.useWhen}
                onClick={() => toggleStrategyPack(pack)}
              >
                {pack.title}
              </button>
            ))}
          </div>
          {selectedPack && (
            <p className="independent-review-strategy-summary">
              {selectedPack.summary}
              {selectedPack.review && `（包含 ${selectedPack.review.lenses.map(lens => lens.title).join(' / ')}）`}
            </p>
          )}
          {reviewGuidance.trim() && (
            <Field label="本地审查视角参考（复制使用）" hint="仅作本地参考／复制，保存审查任务时不改写后端审查契约。">
              <textarea
                rows={4}
                readOnly
                value={reviewGuidance}
              />
              <Button size="sm" variant="quiet" icon={<Copy size={14}/>} onClick={copyGuidance}>
                复制审查指引
              </Button>
            </Field>
          )}
        </div>
        {ruleLoading && <InlineLoading>正在读取派工规则…</InlineLoading>}
        {ruleError && <ErrorNotice compact tone="warning" summary="派工规则读取失败，请重试。" detail={ruleError}><Button size="sm" disabled={!connected || ruleLoading || command.locked} onClick={() => setRuleRefresh(value => value + 1)}>重新读取规则</Button></ErrorNotice>}
        {!ruleLoading && !ruleError && ruleRequired !== null && <><Field label={ruleRequired ? '派工规则（必选或确认例外）' : '派工规则（可选）'}><select value={selectedRule ? `${selectedRule.rule_id}:${selectedRule.version}` : ''} disabled={command.locked} onChange={event => {
          const rule = eligibleRules.find(rule => `${rule.rule_id}:${rule.version}` === event.target.value); setSelectedRule(rule ? { rule_id: rule.rule_id, version: rule.version } : null); setRuleException(false); command.clear();
        }}><option value="">{ruleRequired ? '选择获准规则，或确认下方例外' : '普通任务，不引用规则'}</option>{eligibleRules.map(rule => <option key={`${rule.rule_id}:${rule.version}`} value={`${rule.rule_id}:${rule.version}`}>{rule.definition.name} · v{rule.version}</option>)}</select></Field>
          {ruleRequired && !selectedRule && <label className="independent-review-checkbox"><input type="checkbox" checked={ruleException} disabled={command.locked} onChange={event => { setRuleException(event.target.checked); command.clear(); }}/><span>确认这一项规则外审查任务</span></label>}
        </>}
        {requestChanged && <Notice compact tone="warning">目标或审查设置已更新，请重新核对当前提交。<Button size="sm" disabled={!connected || loading || command.locked} onClick={() => void reviewLatest().catch(() => {})}>载入最新状态</Button></Notice>}
        <div className="independent-review-actions"><Button size="sm" disabled={command.locked} onClick={() => { setRequest(null); setSelectedPackId(null); setReviewGuidance(''); lastAppliedGuidance.current = ''; command.clear(); }}>暂不创建</Button><Button size="sm" type="submit" variant="primary" busy={command.busy} disabled={unavailable || requestChanged || !configuredEligible || decisionConflict || ruleLoading || ruleRequired === null || !!ruleError || !!selectedRule && !selectedRuleEligible || !!ruleRequired && !selectedRule && !ruleException}>保存审查任务</Button></div>
      </form>}
    </>}
    <CommandNotice command={{ ...command, conflict: decisionConflict }} connected={connected} onReview={reviewLatest}/>
    {data && data.items.length > 0 && <div className="independent-review-records"><div className="independent-review-records-heading"><h4>{data.is_review_task ? '固定目标与审查报告' : '审查记录'}</h4><span>{data.items.length} / {data.total} 项</span></div>
      {data.items.map(item => <IndependentReviewItem key={item.request.id} item={item} instances={instances} disabled={pending} onOpenTask={onOpenTask} onOpenRun={onOpenRun} onOpenMaterial={openMaterial} onResumeSave={resumeSave}/>)}
      {moreError && <ErrorNotice compact tone="warning" summary="更早审查加载失败，请重试。" detail={moreError}/>}{data.next_after && <Button size="sm" busy={loading} disabled={!connected || loading || pending} onClick={() => void read(true)}>加载更早审查</Button>}
    </div>}
    </div>{preview && <MaterialVersionPreview api={api} projectId={projectId} target={preview} connected={connected && visible} onFailure={onFailure} backLabel="返回独立审查" onBack={() => { returning.current = true; setPreview(null); }}/>}</section>;
}

function mergeReviews(current: IndependentReviews | null, next: IndependentReviews, more: boolean): IndependentReviews {
  if (!current || current.task_id !== next.task_id) return next;
  const incoming = new Set(next.items.map(item => item.request.id));
  const items = more ? [...current.items.filter(item => !incoming.has(item.request.id)), ...next.items]
    : [...next.items, ...current.items.filter(item => !incoming.has(item.request.id))];
  return { ...next, items: items.map(item => refreshSourceState(item, next)), next_after: more ? next.next_after : current.next_after ?? (next.total > items.length ? next.next_after : null) };
}

/** Older pages keep their frozen content; source scope comes from each latest page's common Task snapshot. */
function refreshSourceState(item: ReviewItem, source: IndependentReviews): ReviewItem {
  if (item.request.source.task_id !== source.task_id) return item;
  const sameRevision = item.request.source.revision === source.revision;
  const targetCurrent = source.control !== 'cancelled' && sameRevision && item.request.source.submission_id === source.current_submission_id;
  const candidate = sameRevision ? source.candidates.find(candidate => candidate.instance_id === item.request.reviewer_instance_id) : null;
  const independent = candidate?.eligible ?? item.reviewer_independent;
  const sourceHold = ['independent_review_source_changed', 'independent_review_source_paused', 'independent_review_not_independent'];
  const hold = !independent ? 'independent_review_not_independent' : !targetCurrent ? 'independent_review_source_changed'
    : source.control === 'paused' ? 'independent_review_source_paused'
    : item.hold_reason && !sourceHold.includes(item.hold_reason) ? item.hold_reason : null;
  return { ...item, target_current: targetCurrent, reviewer_independent: independent, hold_reason: hold };
}
