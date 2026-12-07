import { useEffect, useId, useRef, useState } from 'react';
import { Check, Info, ShieldAlert, ShieldCheck } from 'lucide-react';
import { ApiClient, ApiError as RequestError, asApiError, newId, type ApiError, type GranularApprovalDomains } from '../api';
import { Field, Modal, Notice, RequirementView, StatusChip, errorDetail } from '../ui';
import TaskIdentity from './TaskIdentity';
import { approvalKindLabel, approvalSummaryBody, instanceName } from './labels';
import { DispatchConfigurationPreview } from '../customization/TaskConfiguration';
import PlanDefinitionView from '../customization/PlanDefinitionView';
import { DispatchPreviewFacts } from '../execution/ExecutionFacts';
import CommandAuthentication from './CommandAuthentication';
import CommandNotice from './CommandNotice';
import { useCommand, useLatest } from './useCommand';
import { useConfirmReadyGate } from './useConfirmReadyGate';
import type { AgentInstance, Approval, ApprovalWrite, ProjectSnapshot } from './types';
import { useApprovalDraft } from './useApprovalDraft';
import { persistDraft, useDraftReady } from '../drafts/store';
import DraftSyncNotice from '../drafts/DraftSyncNotice';
import {
  DEFAULT_PLAN_CONTEXT_ACTION,
  PLAN_CONTEXT_OPTIONS,
  UNSUPPORTED_PLAN_COMPACTION_REASON,
  resolvePlanContextAction,
  type PlanContextAction,
} from './planContextAction';

export type ApprovalRiskTier = 'routine' | 'review' | 'high';
export type ApprovalRiskLabel = '常规操作' | '需核对范围' | '高危执行';

export function approvalRiskTier(
  approval: Pick<
    Approval,
    | 'kind'
    | 'allow_available'
    | 'recorded_decision'
    | 'high_risk'
    | 'risk_warnings'
    | 'dispatch_overlaps'
    | 'dispatch_scope_paths'
    | 'requirements'
    | 'execution_preview'
    | 'proposed_configuration'
    | 'dispatch_preview'
    | 'proposed_selection'
  >,
): { tier: ApprovalRiskTier; label: ApprovalRiskLabel } {
  const hasRiskWarnings = approval.risk_warnings?.some(warning => warning.trim().length > 0) ?? false;
  if (
    approval.high_risk === true
    || hasRiskWarnings
    || approval.kind === 'shell'
    || approval.kind === 'network'
    || (approval.allow_available === false
      && !approval.recorded_decision
      && approval.kind !== 'plan'
      && !approval.execution_preview
      && !approval.dispatch_preview)
  ) {
    return { tier: 'high', label: '高危执行' };
  }
  if (
    approval.kind === 'dispatch'
    || approval.kind === 'revision'
    || approval.kind === 'deliver_revision'
    || approval.kind === 'new_task_rule'
    || approval.kind === 'mcp_call'
    || Boolean(approval.dispatch_overlaps?.length)
    || Boolean(approval.dispatch_scope_paths?.length)
    || Boolean(
      approval.requirements
      || approval.execution_preview
      || approval.proposed_configuration
      || approval.dispatch_preview
      || approval.proposed_selection,
    )
  ) {
    return { tier: 'review', label: '需核对范围' };
  }
  return { tier: 'routine', label: '常规操作' };
}

function sameApprovalCommitment(a: Approval, b: Approval): boolean {
  return a.id === b.id
    && a.kind === b.kind
    && a.instance_id === b.instance_id
    && a.summary === b.summary
    && Boolean(a.high_risk) === Boolean(b.high_risk)
    && JSON.stringify(a.risk_warnings ?? null) === JSON.stringify(b.risk_warnings ?? null)
    && JSON.stringify(a.requirements ?? null) === JSON.stringify(b.requirements ?? null)
    && JSON.stringify(a.proposed_plan ?? null) === JSON.stringify(b.proposed_plan ?? null)
    && JSON.stringify(a.proposed_selection ?? null) === JSON.stringify(b.proposed_selection ?? null)
    && JSON.stringify(a.dispatch_preview ?? null) === JSON.stringify(b.dispatch_preview ?? null);
}

function isTextEntryElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLTextAreaElement || target.isContentEditable) return true;
  if (target instanceof HTMLInputElement) {
    return !['checkbox', 'radio', 'button', 'submit', 'reset'].includes(target.type);
  }
  return false;
}

export default function ApprovalDialog({ api, project, approval, instances, connected, onClose, onSaved, onSnapshot, onFailure, onTaskManagement, onPlanContextAction }: {
  api: ApiClient; project: ProjectSnapshot; approval: Approval; instances: AgentInstance[]; connected: boolean;
  onClose: () => void; onSaved: (project: ProjectSnapshot) => void; onSnapshot: (project: ProjectSnapshot) => void;
  onFailure: (error: ApiError) => void; onTaskManagement: (taskId: string) => void;
  onPlanContextAction?: (action: PlanContextAction) => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure);
  const gate = useConfirmReadyGate(approval.id);
  const draftScope = JSON.stringify([project.project_id, project.conversation_id ?? 'default']);
  const reasonDraft = useApprovalDraft(draftScope, approval.id); const reasonDraftReady = useDraftReady(draftScope, 'approvals', approval.id);
  const [reasonOpen, setReasonOpen] = useState(false); const reasonId = useId();
  const [displayed, setDisplayed] = useState(approval); const [reading, setReading] = useState(false); const [readError, setReadError] = useState('');
  const pending = project.pending_approvals.find(item => item.id === approval.id);
  const [fineDomains, setFineDomains] = useState<GranularApprovalDomains | null>(
    () => approval.fine_domains ?? pending?.fine_domains ?? null,
  );
  const [planContextAction, setPlanContextAction] = useState<PlanContextAction>(DEFAULT_PLAN_CONTEXT_ACTION);
  const compactionSupported = project.coordinator_context?.compaction === true;
  const compactionReason = project.coordinator_context?.compaction_reason ?? null;
  const effectivePlanContextAction = resolvePlanContextAction(planContextAction, compactionSupported);
  useEffect(() => {
    setDisplayed(approval);
    setPlanContextAction(DEFAULT_PLAN_CONTEXT_ACTION);
    setFineDomains(approval.fine_domains ?? project.pending_approvals.find(item => item.id === approval.id)?.fine_domains ?? null);
  }, [approval.id]);
  useEffect(() => {
    if (!compactionSupported && planContextAction === 'compact_context') {
      setPlanContextAction(DEFAULT_PLAN_CONTEXT_ACTION);
    }
  }, [compactionSupported, planContextAction]);
  const [reviewed, setReviewed] = useState(0); const previewRegion = useRef<HTMLDivElement>(null);
  useEffect(() => { if (reviewed) previewRegion.current?.focus(); }, [reviewed]);
  const configured = !!(displayed.execution_preview || displayed.proposed_configuration);
  const planning = displayed.kind === 'plan';
  const planConfirmed = planning && ((pending?.recorded_decision ?? displayed.recorded_decision) === 'allow' || pending?.plan_tasks_created === true);
  const governed = !!(displayed.dispatch_preview || displayed.proposed_selection);
  const managed = configured || governed || !!displayed.execution_state;
  const preview = displayed.execution_preview; const expected = preview?.expected_configuration;
  const dispatchPreview = displayed.dispatch_preview; const expectedSelection = displayed.proposed_selection;
  const currentExpected = pending?.execution_preview?.expected_configuration;
  const changed = managed && !!pending && (expected?.instance_version !== currentExpected?.instance_version || expected?.mode !== currentExpected?.mode
    || preview?.instance_id !== pending.execution_preview?.instance_id || displayed.execution_state !== pending.execution_state
    || Boolean(displayed.high_risk) !== Boolean(pending.high_risk)
    || JSON.stringify(displayed.risk_warnings ?? null) !== JSON.stringify(pending.risk_warnings ?? null)
    || governed && (JSON.stringify(expectedSelection) !== JSON.stringify(pending.proposed_selection) || JSON.stringify(dispatchPreview) !== JSON.stringify(pending.dispatch_preview) || JSON.stringify(displayed.requirements) !== JSON.stringify(pending.requirements)));
  // Silently sync safe instance/version refreshes (e.g. changing an executor's
  // model while the approval dialog is open) whenever the reviewed requirements,
  // target executor, plan and summary are unchanged.
  useEffect(() => {
    if (!pending || !changed || command.locked || reading) return;
    if (!sameApprovalCommitment(displayed, pending)) return;
    setDisplayed(pending);
    if (
      command.error?.code === 'configuration_changed'
      || command.error?.code === 'configuration_confirmation_required'
      || command.error?.code === 'version_conflict'
    ) {
      command.clear();
    }
  }, [pending, changed, displayed, command.locked, command.error?.code, reading]);
  const configurationConflict = command.error?.code === 'configuration_changed' || command.error?.code === 'configuration_confirmation_required';
  const governanceConflict = governed && !!command.error && !command.uncertain;
  const completeSelection = !!expectedSelection && !!dispatchPreview?.selection && JSON.stringify(expectedSelection) === JSON.stringify(dispatchPreview.selection);
  const governanceReady = completeSelection && dispatchPreview?.status === 'selected' && dispatchPreview.blockers.length === 0;
  const needsNewProposal = governed && dispatchPreview?.blockers.some(item => ['configuration_changed', 'version_conflict', 'authorization_revoked'].includes(item.code));
  const committed = pending?.execution_state === 'authorization_committed' || displayed.execution_state === 'authorization_committed';
  const recordedDenial = (pending?.recorded_decision ?? displayed.recorded_decision) === 'deny';
  const recordedReason = (pending ?? displayed).deny_reason ?? '';
  const recordedReasonCommand = (pending ?? displayed).deny_reason_command;
  const originalDenial = recordedDenial || !!recordedReasonCommand && !!recordedReason;
  const reason = originalDenial ? recordedReason : reasonDraft.value.reason.trim();
  const reasonCount = [...reason].length;
  const reasonProblem = reasonCount > 2000 ? '理由最多 2000 个字符，请缩短后再拒绝。' : /[\u0000-\u001f\u007f-\u009f]/.test(reason) ? '理由请写成一段，不含换行或其他控制字符。' : null;
  const reasonBlocked = !originalDenial && !!reason && (!reasonDraftReady || !!reasonProblem);
  useEffect(() => { if (reasonDraft.value.reason || recordedReason) setReasonOpen(true); }, [reasonDraft.value.reason, recordedReason]);
  const blocked = !pending ? '此请求已不再等待批准，请关闭并查看最新状态。'
    : recordedDenial ? '拒绝已保存。重试仅补送原拒绝通知，不会批准或执行此请求。'
    : originalDenial ? '拒绝理由已保存，请重试原拒绝。'
    : planning && !displayed.proposed_plan ? '尚未读到完整计划，请重新读取后确认。'
    : planning && JSON.stringify(displayed.proposed_plan) !== JSON.stringify(pending.proposed_plan) ? '计划已变化，请关闭后重新打开。'
    : planning && pending.plan_blocker ? pending.plan_blocker
    : displayed.kind === 'scheduled_check' && pending.plan_blocker ? pending.plan_blocker
    : managed && (changed || configurationConflict || governanceConflict) ? '配置或授权已变化，请重新预览。'
    : managed && !displayed.requirements ? '任务要求不完整，不能批准。'
    : governed && !completeSelection ? '派发选择不完整，不能批准。'
    : governed && !governanceReady ? dispatchPreview?.blockers[0]?.message ?? '派发候选未通过核对，不能批准。'
    : configured && (!preview || !expected || !displayed.requirements) ? '任务要求或执行配置不完整，不能批准。'
    : configured && !preview?.available ? preview?.blockers[0]?.message ?? '依赖或配置不满足执行条件。'
    : pending.allow_available === false ? configured || governed ? '此请求暂不能批准，请核对配置后重新预览。' : '当前运行状态或上游协议不支持批准此请求，仅可拒绝。'
    : readError ? '请重新预览后再批准。' : null;
  const blockerAlreadyShown = !!blocked && (governed ? dispatchPreview?.blockers.some(item => item.message === blocked) : configured && preview?.blockers.some(item => item.message === blocked));
  async function review() {
    if (!connected || command.locked || reading) return;
    setReading(true); setReadError('');
    try {
      const next = await apiRef.current.project(project.project_id); onSnapshot(next);
      const current = next.pending_approvals.find(item => item.id === approval.id);
      if (current) {
        setDisplayed(current);
        setFineDomains(current.fine_domains ?? null);
      }
      command.clear(); setReviewed(value => value + 1);
    } catch (error) { const next = asApiError(error); setReadError(errorDetail(error) || next.message); onFailure(next); throw error; }
    finally { setReading(false); }
  }
  function decide(decision: 'allow' | 'deny') {
    if (
      !connected
      || reading
      || command.locked
      || !pending
      || (decision === 'allow' ? (command.conflict || !!blocked) : pending.deny_available === false)
    ) return;
    if (decision === 'deny' && reasonBlocked) return;
    if (decision === 'allow') gate.resetSwallowed();
    else if (command.conflict) command.clear();
    const draftAtSubmit = reasonDraft.value.reason;
    const commandId = decision === 'deny' && originalDenial ? recordedReasonCommand ?? newId('command') : newId('command');
    const selectedPlanContextAction = planning ? effectivePlanContextAction : undefined;
    const buildBody = (source: Approval, nextCommandId: string): ApprovalWrite => {
      const sourceConfigured = !!(source.execution_preview || source.proposed_configuration);
      const sourceGoverned = !!(source.dispatch_preview || source.proposed_selection);
      const sourceExpected = source.execution_preview?.expected_configuration;
      const sourceSelection = source.proposed_selection;
      const sourceCommitted = source.execution_state === 'authorization_committed';
      return {
        command_id: nextCommandId,
        decision,
        ...(decision === 'deny' && reason ? { reason } : {}),
        ...(decision === 'allow' && sourceConfigured && sourceExpected ? { expected_configuration: sourceExpected } : {}),
        ...(decision === 'allow' && sourceGoverned && sourceSelection ? { expected_selection: sourceSelection } : {}),
        ...(decision === 'allow' && !planning && fineDomains && source.fine_preapproval !== false && !sourceCommitted ? { fine_domains: fineDomains } : {}),
        ...(decision === 'allow' && planning && selectedPlanContextAction ? { context_action: selectedPlanContextAction } : {}),
      };
    };
    const body = buildBody(displayed, commandId);
    command.execute(async () => {
      if (decision === 'deny' && reason && !originalDenial) {
        if (reasonDraft.current().reason !== draftAtSubmit) throw new RequestError('approval_reason_draft_changed', '理由草稿已变化，请核对当前内容后再拒绝。', 409);
        await persistDraft(draftScope, 'approvals', approval.id);
        if (reasonDraft.current().reason !== draftAtSubmit) throw new RequestError('approval_reason_draft_changed', '理由草稿已变化，请核对当前内容后再拒绝。', 409);
      }
      try {
        return await apiRef.current.decide(project.project_id, approval.id, body);
      } catch (error) {
        const apiError = asApiError(error);
        const retryable = apiError.code === 'version_conflict'
          || apiError.code === 'configuration_changed'
          || apiError.code === 'configuration_confirmation_required';
        if (!retryable) throw error;
        const fresh = await apiRef.current.project(project.project_id);
        onSnapshot(fresh);
        const current = fresh.pending_approvals.find(item => item.id === approval.id);
        if (!current) throw error;
        if (decision === 'deny') {
          if (current.deny_available === false) throw error;
          const retryCommandId = originalDenial ? recordedReasonCommand ?? newId('command') : newId('command');
          return apiRef.current.decide(project.project_id, approval.id, buildBody(current, retryCommandId));
        }
        if (!sameApprovalCommitment(displayed, current) || current.allow_available === false) {
          throw error;
        }
        setDisplayed(current);
        return apiRef.current.decide(project.project_id, approval.id, buildBody(current, newId('command')));
      }
    }, next => { if (reasonDraftReady && (decision === 'allow' || draftAtSubmit.trim() === reason)) reasonDraft.submitted(draftAtSubmit); if (planning && decision === 'allow' && selectedPlanContextAction) onPlanContextAction?.(selectedPlanContextAction); onSaved(next); });
  }
  const footerElementRef = useRef<HTMLElement | null>(null);
  const attachFooterRef = (node: HTMLElement | null) => {
    footerElementRef.current = node;
    gate.guardRef(node);
  };
  const allowDisabled = !connected || reading || command.locked || command.conflict || !!blocked;
  const denyDisabled = !connected || reading || command.locked || !pending || pending.deny_available === false || reasonBlocked;
  const riskWarnings = (
    (pending?.risk_warnings?.length ? pending.risk_warnings : displayed.risk_warnings) ?? []
  ).filter(warning => warning.trim().length > 0);
  const risk = approvalRiskTier({
    ...displayed,
    allow_available: managed ? displayed.allow_available : (pending?.allow_available ?? displayed.allow_available),
    high_risk: pending?.high_risk ?? displayed.high_risk,
    risk_warnings: riskWarnings,
  });
  const allowButtonClassName = risk.tier === 'high' && !planning && !committed && !allowDisabled
    ? 'button primary approval-allow-high-risk'
    : 'button primary';
  const showFiveDomainStrip = !planning
    && Boolean(fineDomains)
    && displayed.fine_preapproval !== false
    && displayed.requirements?.fine_rules?.mode === 'task_approved';
  const fineHasTests = (displayed.requirements?.fine_rules?.mode === 'task_approved'
    ? displayed.requirements.fine_rules.test_commands.length
    : 0) > 0;
  const rulesAllowed = fineDomains?.rules === 'allow_in_scope';
  const sandboxAllowed = fineHasTests && fineDomains?.sandbox === 'allow_in_scope';
  const chordStateRef = useLatest({ gate, allowDisabled, decide });
  useEffect(() => {
    const found = footerElementRef.current?.closest('[role="dialog"]') ?? footerElementRef.current;
    const host = found instanceof HTMLElement ? found : null;
    if (!host) return;
    const onChordKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key !== 'Enter') return;
      if (isTextEntryElement(event.target)) return;
      const current = chordStateRef.current;
      if (!current.gate.armed || event.repeat) {
        current.gate.guardKeyDown({
          key: event.key,
          repeat: event.repeat,
          ctrlKey: event.ctrlKey,
          metaKey: event.metaKey,
          target: host,
          isComposing: event.isComposing,
          keyCode: event.keyCode,
          preventDefault: () => event.preventDefault(),
          stopPropagation: () => event.stopPropagation(),
        });
        return;
      }
      if (current.allowDisabled) return;
      event.preventDefault();
      current.decide('allow');
    };
    host.addEventListener('keydown', onChordKeyDown);
    return () => host.removeEventListener('keydown', onChordKeyDown);
  }, [approval.id]);
  const modalClassName = [
    'approval-dialog',
    governed ? 'execution-dialog' : planning ? 'plan-confirmation-modal' : '',
  ].filter(Boolean).join(' ');
  return <Modal title={planning ? '确认工作计划' : '确认执行请求'} className={modalClassName} onClose={onClose} closeDisabled={command.locked || reading} wide={managed || planning}><div className="modal-body approval-dialog-body" data-risk={risk.tier}>
    <div className="approval-kind approval-meta-bar">
      {!planning && <StatusChip tone="amber">{approvalKindLabel(displayed.kind)}</StatusChip>}
      <span className="approval-risk-pill" data-risk={risk.tier}>
        {risk.tier === 'high' ? <ShieldAlert size={12} strokeWidth={1.75} aria-hidden/> : <ShieldCheck size={12} strokeWidth={1.75} aria-hidden/>}
        <span>{risk.label}</span>
      </span>
      <span className="approval-actor">{planning && '计划来自 '}{instanceName(instances, displayed.instance_id)}</span>
    </div>
    {riskWarnings.length > 0 && (
      <div className="approval-risk-callout" role="note" aria-label="高危原因与潜在风险">
        <div className="approval-risk-callout-head">
          <ShieldAlert size={15} strokeWidth={1.85} aria-hidden />
          <strong>高危提示 · 请核对原因与可能危害后再决定是否批准</strong>
        </div>
        <ul className="approval-risk-callout-list">
          {riskWarnings.map((warning, index) => (
            <li key={index}>{warning}</li>
          ))}
        </ul>
      </div>
    )}
    {!displayed.requirements && !planning && <div className="approval-summary question-text" role="region" tabIndex={0} aria-label="请求内容">{approvalSummaryBody({ kind: displayed.kind, summary: configured || governed ? displayed.summary : pending?.summary ?? displayed.summary })}</div>}
    {planning && displayed.proposed_plan && <PlanDefinitionView plan={displayed.proposed_plan} instances={instances}/>}
    {planning && (
      <fieldset
        className="native-form-question approval-plan-context"
        disabled={command.locked || reading || !pending || planConfirmed || recordedDenial}
      >
        <legend>确认后的上下文处理</legend>
        <div className="native-form-options">
          {PLAN_CONTEXT_OPTIONS.map(option => {
            const isCompact = option.value === 'compact_context';
            const unavailableOption = isCompact && !compactionSupported;
            const description = isCompact
              ? (compactionSupported
                ? (compactionReason?.trim() || option.description)
                : (compactionReason?.trim() || UNSUPPORTED_PLAN_COMPACTION_REASON))
              : option.description;
            return (
              <label key={option.value} className="native-form-option">
                <input
                  type="radio"
                  name={`plan-context-${displayed.id}`}
                  value={option.value}
                  checked={effectivePlanContextAction === option.value}
                  disabled={unavailableOption}
                  onChange={event => {
                    if (unavailableOption) return;
                    setPlanContextAction(resolvePlanContextAction(event.currentTarget.value, compactionSupported));
                  }}
                />
                <span>
                  <strong>
                    {option.label}
                    {option.experimental && <span className="plan-context-experimental">实验性</span>}
                  </strong>
                  <small>{description}</small>
                </span>
              </label>
            );
          })}
        </div>
      </fieldset>
    )}
    {displayed.requirements && <details className="approval-identifiers"><summary>原请求与标识</summary><p>{configured || governed ? displayed.summary : pending?.summary ?? displayed.summary}</p><code>{displayed.id}</code>{displayed.task_id && <p>所属任务：<code>{displayed.task_id}</code></p>}</details>}
    {!displayed.requirements && displayed.task_id && <TaskIdentity api={api} projectId={project.project_id} taskId={displayed.task_id} connected={connected} instances={instances}/>}
    {displayed.requirements && (
      <div className="approval-requirements-group" data-fine-domains={showFiveDomainStrip ? 'active' : undefined}>
        {showFiveDomainStrip && (
          <div className="approval-domain-strip" role="group" aria-label="工具规则概览">
            <div className="approval-domain-editable">
              <span className="approval-domain-pill" data-domain="rules" data-mode={rulesAllowed ? 'allow_in_scope' : 'ask'}>
                <strong>读取与修改</strong>
                <span>{rulesAllowed ? '免确认' : '逐项确认'}</span>
              </span>
              <span className="approval-domain-pill" data-domain="sandbox" data-mode={sandboxAllowed ? 'allow_in_scope' : 'ask'}>
                <strong>测试命令</strong>
                <span>{sandboxAllowed ? '免确认' : '逐项确认'}</span>
              </span>
            </div>
            <span className="approval-domain-pill is-fixed-ask" data-domain="fixed-ask" data-mode="ask">
              <strong>技能、联网、MCP</strong>
              <span className="approval-fixed-ask-badge">始终确认</span>
            </span>
          </div>
        )}
        <RequirementView
          value={displayed.requirements}
          fineDomains={fineDomains}
          finePreapproval={displayed.fine_preapproval}
          fineCommitted={committed}
          fineDisabled={command.locked || reading || !pending || committed || recordedDenial}
          onChangeFineDomains={setFineDomains}
        />
      </div>
    )}
    {displayed.dispatch_scope_paths?.length ? <p className="field-hint approval-scope-paths">声明的改动路径：{displayed.dispatch_scope_paths.join('、')}</p> : null}
    {displayed.dispatch_overlaps?.length ? <div className="notice warning"><Info size={16} strokeWidth={1.75} aria-hidden/><div><strong>可能与进行中的任务改动同一位置</strong><ul>{displayed.dispatch_overlaps.map(overlap => <li key={overlap.task_id}>{overlap.title}（{overlap.executor_id ? instanceName(instances, overlap.executor_id) : overlap.task_id}{overlap.pending_approval ? '，待批准' : ''}）：{overlap.paths.join('、')}</li>)}</ul><p>批准不会锁定文件；同一工作区内的执行者共享文件。</p></div></div> : null}
    <div ref={previewRegion} className="approval-preview-slot" tabIndex={-1}>{governed && dispatchPreview ? <DispatchPreviewFacts value={dispatchPreview} instances={instances}/> : configured && preview && <DispatchConfigurationPreview value={preview} instanceLabel={instances.find(item => item.instance_id === preview.instance_id)?.label}/>}</div>
    {committed && <div className="notice warning"><div><strong>此请求的授权已生效，派发尚待完成</strong><p>{governed ? '继续只恢复原选择；要改派，请先在任务管理撤回这次授权。' : '继续只完成原授权，不能在此拒绝；要暂停推进，请到任务管理。'}</p>{displayed.task_id && <button className="text-button" disabled={command.locked || reading} onClick={() => onTaskManagement(displayed.task_id!)}>查看任务</button>}</div></div>}
    {needsNewProposal && !committed && <p className="notice warning">原选择已失效，请拒绝后让主控重新提案。</p>}
    {!blockerAlreadyShown && <div className={`notice ${planning && !blocked ? 'info' : 'warning'}`}><Info size={16} strokeWidth={1.75} aria-hidden/><p>{blocked ?? (planConfirmed ? '计划和任务已保存，继续仅补送原确认结果。' : planning ? '确认后生成这份计划的任务；每项任务执行前仍需批准派发。' : '批准只对本次请求有效，扩大范围需另行授权。')}</p></div>}
    {readError && <Notice tone="error" role="alert" detail={readError}>预览没有载入，请重试。</Notice>}
    {(!recordedDenial || recordedReason) && <details className="approval-denial-reason" open={reasonOpen} onToggle={event => setReasonOpen(event.currentTarget.open)}><summary>{originalDenial ? '已保存的拒绝理由' : '拒绝理由（可选）'}</summary><Field label={originalDenial ? '原拒绝理由' : '拒绝理由'}><textarea rows={3} maxLength={4000} value={originalDenial ? recordedReason : reasonDraft.value.reason} readOnly={originalDenial} disabled={command.locked || reading || !originalDenial && !reasonDraftReady} aria-invalid={!originalDenial && !!reasonProblem || undefined} aria-describedby={reasonId} onChange={event => reasonDraft.write(event.target.value)} placeholder="说明需要调整的地方…"/></Field><p id={reasonId} className={reasonProblem ? 'approval-reason-problem' : 'approval-reason-count'} role={reasonProblem ? 'alert' : undefined}>{reasonProblem ?? `${reasonCount} / 2000`}</p>{!originalDenial && <DraftSyncNotice scope={draftScope} kinds={['approvals']} draftKey={approval.id}/>}</details>}
    {managed && pending && (changed || configurationConflict || governanceConflict || (governed && !governanceReady) || (configured && (!preview?.available || !expected)) || !displayed.requirements || readError || (command.error && !command.uncertain)) && <button className="button secondary small approval-refresh-btn" onClick={() => void review().catch(() => undefined)} disabled={!connected || command.locked || reading}>{reading ? '正在读取…' : '重新预览'}</button>}
    <CommandNotice command={command} connected={connected || command.uncertain} onReview={configured || governed ? undefined : review}/><CommandAuthentication error={command.error}/>
</div><footer className="modal-footer approval-dialog-footer" ref={attachFooterRef}>{gate.swallowed ? <span className="footer-context approval-guard-notice" role="status">按键已忽略，请核对后再批准。</span> : <span className="footer-context approval-key-hint" data-disabled={allowDisabled ? 'true' : undefined}><kbd>Ctrl+Enter</kbd> 批准 · <kbd>Esc</kbd> 关闭</span>}<button className="button secondary" onClick={() => decide('deny')} disabled={denyDisabled}>{originalDenial ? '重试原拒绝' : planning ? '退回调整' : '拒绝'}</button><button className={allowButtonClassName} onKeyDown={gate.guardKeyDown} onKeyUp={gate.guardKeyUp} onClick={() => decide('allow')} disabled={allowDisabled}><Check size={14} strokeWidth={1.75} aria-hidden/>{committed ? '继续派发' : planConfirmed ? '补送确认结果' : planning ? '确认计划' : '批准此请求'}</button></footer></Modal>;
}
