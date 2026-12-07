import { useEffect, useId, useMemo, useRef, useState, type FormEvent, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  ArrowUpRight,
  Check,
  ChevronDown,
  ChevronUp,
  MessageCircleQuestion,
  Paperclip,
  SendHorizontal,
  ShieldAlert,
  ShieldCheck,
  X,
} from 'lucide-react';
import { Button, ErrorDetail, StatusChip, errorDetail } from '../ui';
import AgentAvatar from './AgentAvatar';
import { approvalRiskTier } from './ApprovalDialog';
import ChoiceDecisionCard, { type ChoiceDecisionOption } from './ChoiceDecisionCard';
import { approvalKindLabel, approvalSummaryBody, approvalTitle, instanceName } from './labels';
import { CONFIRM_GUARD_MS, useConfirmReadyGate } from './useConfirmReadyGate';
import type { AgentInstance, Approval, ProjectSnapshot, QuestionRecord, WorkerCard } from './types';

export type PendingQuestion = ProjectSnapshot['pending_questions'][number];
export type BubbledApproval = Approval & { live?: boolean };
export type BubbledQuestion = PendingQuestion & { live?: boolean };

export type BubbledRequestItem =
  | {
      key: string;
      kind: 'approval';
      id: string;
      taskId: string | null;
      instanceId: string | null;
      memberLabel: string;
      taskLabel: string | null;
      runtime?: string;
      live: boolean;
      approval: BubbledApproval;
    }
  | {
      key: string;
      kind: 'question';
      id: string;
      taskId: string | null;
      instanceId: string | null;
      memberLabel: string;
      taskLabel: string | null;
      runtime?: string;
      live: boolean;
      question: BubbledQuestion;
      record?: QuestionRecord;
    };

export type AgentRequestBubbleTrayProps = {
  /** Pending approvals from `ProjectSnapshot.pending_approvals` (optionally annotated with `live`). */
  approvals: readonly BubbledApproval[];
  /** Pending questions from `ProjectSnapshot.pending_questions` (answered/closed entries are ignored). */
  questions: readonly BubbledQuestion[];
  /** Registered agent instances for member labels and runtime icons. */
  instances: readonly AgentInstance[];
  /** Active/recent worker cards used to resolve task labels and worker liveness. */
  workers?: readonly WorkerCard[];
  /** Question history records used to resolve question asker instance and revision. */
  questionHistory?: readonly QuestionRecord[];
  /** Coordinator instance ID fallback for main-conversation questions. */
  coordinatorId?: string | null;
  /** Whether the coordinator process is currently live (defaults to `true`). */
  coordinatorLive?: boolean;
  /** Explicit per-request liveness map keyed by approval or question `id`. */
  liveById?: Readonly<Record<string, boolean>>;
  /** Optional custom liveness resolver (takes precedence over `live`, `liveById`, and worker inference). */
  isItemLive?: (item: BubbledRequestItem) => boolean;
  /** Disables interactive actions (e.g. disconnected or global command lock). */
  disabled?: boolean;
  /** Opening-frame stray-key guard duration in ms for newly focused approvals (never auto-denies). */
  confirmGuardMs?: number;
  /** Quick approve handler from the tray. */
  onApprove?: (approval: Approval) => void | Promise<void>;
  /** Quick deny handler from the tray. */
  onDeny?: (approval: Approval) => void | Promise<void>;
  /** Opens full `ApprovalDialog` (for five-domain fine rules, plan context actions, and full previews). */
  onOpenApprovalDetail: (approval: Approval) => void;
  /** Submits an inline answer (choice or quick text) for a pending question. */
  onAnswerQuestion?: (question: PendingQuestion, answerText: string) => void | Promise<void>;
  /** Opens full `QuestionDialog` (supports attachments, multi-step native forms, and history). */
  onOpenQuestionDetail: (question: PendingQuestion) => void;
};

type ExtractedQuestionChoices =
  | {
      mode: 'choices';
      options: ChoiceDecisionOption[];
      allowCustom: boolean;
      formQuestionId?: string;
    }
  | {
      mode: 'multi_form';
      questionCount: number;
    }
  | {
      mode: 'open_text';
      placeholder?: string;
      formQuestionId?: string;
    };

function isImeComposing(event: ReactKeyboardEvent): boolean {
  return event.nativeEvent.isComposing || event.keyCode === 229;
}

/** A failed tray action: one sentence for the card, the raw error behind 「详情」. */
type RequestError = { summary: string; detail: string };

/**
 * Resolves whether the backing agent process for a bubbled request is still live.
 * An exited or cancelled worker sets `live = false` unless explicitly overridden.
 */
export function resolveRequestLive({
  id,
  taskId,
  explicitLive,
  liveById,
  workers,
  coordinatorLive = true,
}: {
  id: string;
  taskId: string | null;
  explicitLive?: boolean;
  liveById?: Readonly<Record<string, boolean>>;
  workers?: readonly WorkerCard[];
  coordinatorLive?: boolean;
}): boolean {
  if (typeof explicitLive === 'boolean') return explicitLive;
  if (liveById && typeof liveById[id] === 'boolean') return liveById[id];
  if (taskId && workers?.length) {
    const matched = workers.find(worker => worker.task_id === taskId);
    if (matched) {
      if (matched.exit !== null || matched.control === 'cancelled') return false;
      return true;
    }
  }
  if (!taskId) return coordinatorLive;
  return true;
}

function extractQuestionChoices(question: PendingQuestion, record?: QuestionRecord): ExtractedQuestionChoices {
  const native = record?.native ?? question.native;
  const input = native?.input;
  if (input?.kind === 'select') {
    return {
      mode: 'choices',
      options: input.options.map(label => ({ label })),
      allowCustom: false,
    };
  }
  if (input?.kind === 'form') {
    if (input.questions.length > 1) {
      return { mode: 'multi_form', questionCount: input.questions.length };
    }
    const single = input.questions[0];
    if (single?.options?.length) {
      return {
        mode: 'choices',
        options: single.options.map(opt => ({ label: opt.label, description: opt.description || undefined })),
        allowCustom: single.allow_other,
        formQuestionId: single.id,
      };
    }
    return {
      mode: 'open_text',
      formQuestionId: single?.id,
    };
  }
  if (input?.kind === 'input') {
    return {
      mode: 'open_text',
      placeholder: input.placeholder ?? undefined,
    };
  }
  const options = record?.options ?? question.options;
  if (options?.length) {
    return {
      mode: 'choices',
      options: options.map(opt => ({ label: opt.label, description: opt.description })),
      allowCustom: record?.allow_custom ?? question.allow_custom ?? true,
    };
  }
  return { mode: 'open_text' };
}

/** Why quick approval is off (the approve button's hint); the detail line below the request says the same. */
function trayApprovalBlocker(approval: Approval): string | null {
  if (approval.allow_available === false) {
    return '不能直接批准，请在详情中处理';
  }
  if (approval.plan_blocker) {
    return approval.plan_blocker;
  }
  const previewBlocker = approval.execution_preview?.blockers?.[0]?.message;
  if (approval.execution_preview?.available === false || (approval.execution_preview?.blockers?.length ?? 0) > 0) {
    return previewBlocker ? `前置检查未通过：${previewBlocker}` : '执行条件未满足，请在详情中核对';
  }
  const dispatchBlocker = approval.dispatch_preview?.blockers?.[0]?.message;
  if (dispatchBlocker) {
    return `派发检查未通过：${dispatchBlocker}`;
  }
  if (approval.kind === 'plan' || Boolean(approval.proposed_plan)) {
    return '请在详情中确认计划';
  }
  if (Boolean(approval.fine_domains) || Boolean(approval.fine_preapproval) || approval.requirements?.fine_rules?.mode === 'task_approved') {
    return '请在详情中确认工具规则';
  }
  return null;
}

function approvalDetailHint(approval: Approval): string | null {
  if (approval.plan_blocker) {
    return approval.plan_blocker;
  }
  const previewBlocker = approval.execution_preview?.blockers?.[0]?.message;
  if (approval.execution_preview?.available === false || (approval.execution_preview?.blockers?.length ?? 0) > 0) {
    return previewBlocker ? `前置检查未通过：${previewBlocker}` : '执行条件未满足，请在详情中核对';
  }
  const dispatchBlocker = approval.dispatch_preview?.blockers?.[0]?.message;
  if (dispatchBlocker) {
    return `派发检查未通过：${dispatchBlocker}`;
  }
  if (approval.kind === 'plan' || approval.proposed_plan) {
    return '含工作计划，请在详情中确认';
  }
  if (approval.fine_domains || approval.fine_preapproval || approval.requirements?.fine_rules?.mode === 'task_approved') {
    return '含工具规则，请在详情中确认';
  }
  if (approval.execution_preview || approval.dispatch_preview) {
    return '含派发配置，可在详情中核对';
  }
  return null;
}

/**
 * Compact cross-layer request bubbling tray rendered above the main chat composer whenever
 * 1+ subagent/worker or coordinator approvals or questions await user action.
 * Returns `null` when empty (zero idle clutter) and never uses auto-deny countdowns.
 */
export function AgentRequestBubbleTray({
  approvals,
  questions,
  instances,
  workers = [],
  questionHistory = [],
  coordinatorId = null,
  coordinatorLive = true,
  liveById,
  isItemLive,
  disabled = false,
  confirmGuardMs = CONFIRM_GUARD_MS,
  onApprove,
  onDeny,
  onOpenApprovalDetail,
  onAnswerQuestion,
  onOpenQuestionDetail,
}: AgentRequestBubbleTrayProps) {
  const baseId = useId();
  const mountedRef = useRef(true);
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const [selection, setSelection] = useState<{ key: string | null; index: number }>({ key: null, index: 0 });
  const [collapsed, setCollapsed] = useState(false);
  const [busyAction, setBusyAction] = useState<{ key: string; action: 'approve' | 'deny' | 'answer' } | null>(null);
  const [errorByKey, setErrorByKey] = useState<Record<string, RequestError>>({});
  const [replyDrafts, setReplyDrafts] = useState<Record<string, string>>({});

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const items = useMemo<BubbledRequestItem[]>(() => {
    const instanceList = instances as AgentInstance[];
    const workerByTask = new Map(workers.map(worker => [worker.task_id, worker]));
    const historyById = new Map(questionHistory.map(record => [record.id, record]));

    const approvalItems: BubbledRequestItem[] = approvals.map(approval => {
      const worker = approval.task_id ? workerByTask.get(approval.task_id) : undefined;
      const inst = instances.find(item => item.instance_id === approval.instance_id);
      const memberLabel = instanceName(instanceList, approval.instance_id, worker?.label || '执行者');
      const taskLabel = worker?.current_goal || worker?.goal || null;
      const baseLive = resolveRequestLive({
        id: approval.id,
        taskId: approval.task_id,
        explicitLive: approval.live,
        liveById,
        workers,
        coordinatorLive,
      });
      const entry: BubbledRequestItem = {
        key: `approval:${approval.id}`,
        kind: 'approval',
        id: approval.id,
        taskId: approval.task_id,
        instanceId: approval.instance_id,
        memberLabel,
        taskLabel,
        runtime: inst?.runtime,
        live: baseLive,
        approval,
      };
      return isItemLive ? { ...entry, live: isItemLive(entry) } : entry;
    });

    const openQuestions = questions.filter(question => question.answer === null && !question.closed_reason);
    const questionItems: BubbledRequestItem[] = openQuestions.map(question => {
      const record = historyById.get(question.id);
      const worker = question.task_id ? workerByTask.get(question.task_id) : undefined;
      const resolvedInstanceId = record?.instance_id ?? worker?.instance_id ?? (!question.task_id ? coordinatorId : null);
      const inst = resolvedInstanceId ? instances.find(item => item.instance_id === resolvedInstanceId) : undefined;
      const fallbackName = question.task_id ? (worker?.label || '执行者') : '主控';
      const memberLabel = instanceName(instanceList, resolvedInstanceId, fallbackName);
      const taskLabel = worker?.current_goal || worker?.goal || null;
      const baseLive = resolveRequestLive({
        id: question.id,
        taskId: question.task_id,
        explicitLive: question.live,
        liveById,
        workers,
        coordinatorLive,
      });
      const entry: BubbledRequestItem = {
        key: `question:${question.id}`,
        kind: 'question',
        id: question.id,
        taskId: question.task_id,
        instanceId: resolvedInstanceId,
        memberLabel,
        taskLabel,
        runtime: inst?.runtime,
        live: baseLive,
        question,
        record,
      };
      return isItemLive ? { ...entry, live: isItemLive(entry) } : entry;
    });

    return [...approvalItems, ...questionItems];
  }, [approvals, questions, instances, workers, questionHistory, coordinatorId, coordinatorLive, liveById, isItemLive]);

  const foundIndex = selection.key ? items.findIndex(item => item.key === selection.key) : -1;
  const activeIndex = foundIndex >= 0
    ? foundIndex
    : items.length > 0
      ? Math.min(selection.index, items.length - 1)
      : -1;
  const activeItem = activeIndex >= 0 ? items[activeIndex] : null;
  const activeKey = activeItem?.key ?? '';
  const gateKey = activeItem?.kind === 'approval' ? activeItem.key : 'idle';
  const confirmGate = useConfirmReadyGate(gateKey, confirmGuardMs);

  // Keep selection synchronized after auto-advancing on resolve or clearing when empty.
  useEffect(() => {
    if (!activeItem) {
      if (selection.key !== null || selection.index !== 0) {
        setSelection({ key: null, index: 0 });
      }
      if (collapsed) setCollapsed(false);
      return;
    }
    if (selection.key !== activeItem.key || selection.index !== activeIndex) {
      setSelection({ key: activeItem.key, index: activeIndex });
    }
  }, [activeItem, activeIndex, selection.key, selection.index, collapsed]);

  // Clean up inline drafts and error entries for items that have already resolved.
  useEffect(() => {
    const activeQuestionIds = new Set(items.filter(item => item.kind === 'question').map(item => item.id));
    setReplyDrafts(current => {
      const keys = Object.keys(current);
      if (keys.every(id => activeQuestionIds.has(id))) return current;
      const next: Record<string, string> = {};
      for (const id of keys) {
        if (activeQuestionIds.has(id)) next[id] = current[id];
      }
      return next;
    });
    const activeKeys = new Set(items.map(item => item.key));
    setErrorByKey(current => {
      const keys = Object.keys(current);
      if (keys.every(key => activeKeys.has(key))) return current;
      const next: Record<string, RequestError> = {};
      for (const key of keys) {
        if (activeKeys.has(key)) next[key] = current[key];
      }
      return next;
    });
  }, [items]);

  if (!activeItem) return null;

  const isBusy = busyAction !== null;
  const activeBusyAction = busyAction?.key === activeItem.key ? busyAction.action : null;
  const activeError = errorByKey[activeItem.key] ?? null;
  const panelId = `${baseId}-panel`;
  const activeTabId = `${baseId}-tab-${activeIndex}`;

  function clearError(key: string) {
    setErrorByKey(current => {
      if (!current[key]) return current;
      const next = { ...current };
      delete next[key];
      return next;
    });
  }

  async function handleApprovalDecision(item: Extract<BubbledRequestItem, { kind: 'approval' }>, decision: 'allow' | 'deny') {
    const handler = decision === 'allow' ? onApprove : onDeny;
    if (!handler || disabled || isBusy || !item.live) return;
    if (decision === 'allow' && trayApprovalBlocker(item.approval) !== null) return;
    if (decision === 'deny' && item.approval.deny_available === false) return;
    confirmGate.resetSwallowed();
    clearError(item.key);
    setBusyAction({ key: item.key, action: decision === 'allow' ? 'approve' : 'deny' });
    try {
      await handler(item.approval);
    } catch (cause) {
      if (mountedRef.current) {
        const summary = decision === 'allow' ? '批准失败，请重试。' : '拒绝失败，请重试。';
        setErrorByKey(current => ({ ...current, [item.key]: { summary, detail: errorDetail(cause) } }));
      }
    } finally {
      if (mountedRef.current) setBusyAction(null);
    }
  }

  async function handleQuestionAnswer(item: Extract<BubbledRequestItem, { kind: 'question' }>, answerText: string, formQuestionId?: string) {
    if (!onAnswerQuestion || disabled || isBusy || !item.live) return;
    const trimmed = answerText.trim();
    if (!trimmed) return;
    const payload = formQuestionId ? JSON.stringify({ [formQuestionId]: [trimmed] }) : trimmed;
    clearError(item.key);
    setBusyAction({ key: item.key, action: 'answer' });
    try {
      await onAnswerQuestion(item.question, payload);
      if (mountedRef.current) {
        setReplyDrafts(current => {
          if (!(item.id in current)) return current;
          const next = { ...current };
          delete next[item.id];
          return next;
        });
      }
    } catch (cause) {
      if (mountedRef.current) {
        setErrorByKey(current => ({ ...current, [item.key]: { summary: '答复发送失败，请重试。', detail: errorDetail(cause) } }));
      }
      throw cause;
    } finally {
      if (mountedRef.current) setBusyAction(null);
    }
  }

  function handleTabKeyDown(event: ReactKeyboardEvent<HTMLButtonElement>, index: number) {
    if (isImeComposing(event) || items.length < 2) return;
    let nextIndex: number | null = null;
    if (event.key === 'ArrowRight') nextIndex = (index + 1) % items.length;
    else if (event.key === 'ArrowLeft') nextIndex = (index - 1 + items.length) % items.length;
    else if (event.key === 'Home') nextIndex = 0;
    else if (event.key === 'End') nextIndex = items.length - 1;
    if (nextIndex === null) return;
    event.preventDefault();
    const target = items[nextIndex];
    if (!target) return;
    setSelection({ key: target.key, index: nextIndex });
    tabRefs.current[nextIndex]?.focus();
  }

  function renderApprovalBody(item: Extract<BubbledRequestItem, { kind: 'approval' }>) {
    const { approval } = item;
    const risk = approvalRiskTier(approval);
    const riskWarnings = (approval.risk_warnings ?? []).filter(warning => warning.trim().length > 0);
    const primaryRiskWarning = riskWarnings[0] ?? null;
    const extraRiskWarningCount = Math.max(0, riskWarnings.length - 1);
    const title = approvalTitle(approval, item.taskLabel ?? undefined);
    const summary = approvalSummaryBody(approval);
    const showDistinctSummary = summary.trim() !== '' && summary.trim() !== title.trim();
    const detailHint = approvalDetailHint(approval);
    const approveBlocker = trayApprovalBlocker(approval);
    const allowBlocked = !item.live || disabled || isBusy || !onApprove || approveBlocker !== null;
    const denyBlocked = !item.live || disabled || isBusy || !onDeny || approval.deny_available === false;
    // The title falls back to the task name; the meta line then names only the member.
    const showTask = !!item.taskLabel && item.taskLabel.trim() !== title.trim();

    return (
      <div className="agent-request-panel-body" data-request-type="approval" data-risk={risk.tier}>
        <div className="agent-request-meta">
          <span className="agent-request-actor">
            {item.runtime && <AgentAvatar runtime={item.runtime} className="agent-request-avatar" />}
            <span className="agent-request-member">{item.memberLabel}</span>
            {showTask && (
              <>
                <span className="agent-request-sep" aria-hidden="true">·</span>
                <span className="agent-request-task" title={item.taskLabel ?? undefined}>{item.taskLabel}</span>
              </>
            )}
          </span>
          <span className="agent-request-chips">
            <StatusChip tone="amber">{approvalKindLabel(approval.kind)}</StatusChip>
            <span className="agent-request-risk-chip" data-risk={risk.tier}>
              {risk.tier === 'high' ? <ShieldAlert size={12} strokeWidth={1.75} aria-hidden="true" /> : <ShieldCheck size={12} strokeWidth={1.75} aria-hidden="true" />}
              <span>{risk.label}</span>
            </span>
          </span>
        </div>

        <div className="agent-request-summary-block">
          <p className="agent-request-summary-title">{title}</p>
          {showDistinctSummary && <p className="agent-request-summary-detail">{summary}</p>}
          {primaryRiskWarning && (
            <p className="agent-request-risk-hint" role="note" aria-label="高危风险提示">
              <ShieldAlert size={13} strokeWidth={1.8} aria-hidden="true" />
              <span>
                {primaryRiskWarning}
                {extraRiskWarningCount > 0 ? `（另有 ${extraRiskWarningCount} 项风险提示，详见「查看详情」）` : ''}
              </span>
            </p>
          )}
          {detailHint && <p className="agent-request-detail-hint">{detailHint}</p>}
        </div>

        {!item.live && (
          <p className="agent-request-dead-notice" role="status" data-dead-process="true">
            执行进程已结束，无法直接审批。
          </p>
        )}

        {confirmGate.swallowed && (
          <p className="agent-request-guard-hint" role="status">
            按键已忽略，请核对后再确认。
          </p>
        )}

        {activeError && (
          <div className="agent-request-tray-error" role="alert">
            {activeError.summary}
            <ErrorDetail text={activeError.detail} summary={activeError.summary} />
          </div>
        )}

        <div className="agent-request-actions" ref={confirmGate.guardRef}>
          <div className="agent-request-actions-primary">
            <Button
              type="button"
              size="sm"
              variant={risk.tier === 'high' && !allowBlocked ? 'danger' : 'primary'}
              icon={<Check size={14} strokeWidth={1.75} aria-hidden="true" />}
              busy={activeBusyAction === 'approve'}
              disabled={allowBlocked}
              onKeyDown={confirmGate.guardKeyDown}
              onKeyUp={confirmGate.guardKeyUp}
              onClick={() => void handleApprovalDecision(item, 'allow')}
              title={!item.live ? '执行进程已结束' : approveBlocker ?? undefined}
            >
              批准
            </Button>
            <Button
              type="button"
              size="sm"
              variant="secondary"
              icon={<X size={14} strokeWidth={1.75} aria-hidden="true" />}
              busy={activeBusyAction === 'deny'}
              disabled={denyBlocked}
              onKeyDown={confirmGate.guardKeyDown}
              onKeyUp={confirmGate.guardKeyUp}
              onClick={() => void handleApprovalDecision(item, 'deny')}
              title={!item.live ? '执行进程已结束' : approval.deny_available === false ? '授权已生效，不能拒绝' : undefined}
            >
              拒绝
            </Button>
          </div>
          <Button
            type="button"
            size="sm"
            variant="quiet"
            icon={<ArrowUpRight size={14} strokeWidth={1.75} aria-hidden="true" />}
            disabled={disabled || isBusy}
            onClick={() => onOpenApprovalDetail(approval)}
          >
            查看详情
          </Button>
        </div>
      </div>
    );
  }

  function renderQuestionBody(item: Extract<BubbledRequestItem, { kind: 'question' }>) {
    const { question, record } = item;
    const extracted = extractQuestionChoices(question, record);
    const openDetailButton = (
      <Button
        type="button"
        size="sm"
        variant="quiet"
        icon={<Paperclip size={14} strokeWidth={1.75} aria-hidden="true" />}
        disabled={disabled || isBusy}
        onClick={() => onOpenQuestionDetail(question)}
      >
        打开完整回复（支持附件）
      </Button>
    );
    const currentDraft = replyDrafts[question.id] ?? '';
    const canSendText = item.live && !disabled && !isBusy && Boolean(onAnswerQuestion) && currentDraft.trim().length > 0;

    function handleTextSubmit(event: FormEvent<HTMLFormElement>) {
      event.preventDefault();
      if (!canSendText) return;
      void handleQuestionAnswer(
        item,
        currentDraft,
        extracted.mode === 'open_text' ? extracted.formQuestionId : undefined,
      ).catch(() => undefined);
    }

    return (
      <div className="agent-request-panel-body" data-request-type="question">
        <div className="agent-request-meta">
          <span className="agent-request-actor">
            {item.runtime && <AgentAvatar runtime={item.runtime} className="agent-request-avatar" />}
            <span className="agent-request-member">{item.memberLabel}</span>
            {item.taskLabel && (
              <>
                <span className="agent-request-sep" aria-hidden="true">·</span>
                <span className="agent-request-task" title={item.taskLabel}>{item.taskLabel}</span>
              </>
            )}
          </span>
          <span className="agent-request-chips">
            <StatusChip tone="blue">待代答</StatusChip>
          </span>
        </div>

        <p className="agent-request-question-text">{question.question}</p>

        {!item.live && (
          <p className="agent-request-dead-notice" role="status" data-dead-process="true">
            执行进程已结束，无法直接答复。
          </p>
        )}

        {extracted.mode === 'choices' ? (
          <ChoiceDecisionCard
            key={question.id}
            compact
            options={extracted.options}
            allowCustom={extracted.allowCustom}
            disabled={!item.live || disabled || !onAnswerQuestion}
            busy={activeBusyAction === 'answer'}
            error={activeError?.summary ?? null}
            errorDetail={activeError?.detail ?? null}
            footerStart={openDetailButton}
            onSubmit={submission => handleQuestionAnswer(item, submission.answerText, extracted.formQuestionId)}
          />
        ) : extracted.mode === 'multi_form' ? (
          <>
            <p className="agent-request-detail-hint">
              共 {extracted.questionCount} 个问题，请在完整回复中作答。
            </p>
            {activeError && (
              <div className="agent-request-tray-error" role="alert">
                {activeError.summary}
                <ErrorDetail text={activeError.detail} summary={activeError.summary} />
              </div>
            )}
            <div className="agent-request-actions">
              {openDetailButton}
            </div>
          </>
        ) : (
          <form className="agent-request-reply-form" onSubmit={handleTextSubmit}>
            <div className="agent-request-reply-row">
              <input
                type="text"
                className="agent-request-reply-input"
                aria-label="快捷回复"
                value={currentDraft}
                disabled={!item.live || disabled || isBusy || !onAnswerQuestion}
                maxLength={16000}
                placeholder={extracted.placeholder ?? '输入答复…'}
                onChange={event => {
                  const nextValue = event.target.value;
                  setReplyDrafts(current => ({ ...current, [question.id]: nextValue }));
                }}
                onKeyDown={event => {
                  if (isImeComposing(event) && event.key === 'Enter') {
                    event.preventDefault();
                  }
                }}
              />
              <Button
                type="submit"
                size="sm"
                variant="primary"
                icon={<SendHorizontal size={14} strokeWidth={1.75} aria-hidden="true" />}
                busy={activeBusyAction === 'answer'}
                disabled={!canSendText}
              >
                发送答复
              </Button>
            </div>
            {activeError && (
              <div className="agent-request-tray-error" role="alert">
                {activeError.summary}
                <ErrorDetail text={activeError.detail} summary={activeError.summary} />
              </div>
            )}
            <div className="agent-request-reply-foot">
              {openDetailButton}
            </div>
          </form>
        )}
      </div>
    );
  }

  return (
    <section
      className="agent-request-tray"
      aria-label="待处理协作请求"
      data-count={items.length}
      data-active-kind={activeItem.kind}
      data-collapsed={collapsed ? 'true' : undefined}
    >
      <header className="agent-request-tray-head">
        <div className="agent-request-tray-head-lead">
          <span className="agent-request-tray-emblem" data-kind={activeItem.kind} aria-hidden="true">
            {activeItem.kind === 'approval'
              ? <ShieldAlert size={14} strokeWidth={1.75} />
              : <MessageCircleQuestion size={14} strokeWidth={1.75} />}
          </span>
          <span className="agent-request-tray-count" data-count-badge="true">
            {items.length} 项待处理
          </span>
          {collapsed && (
            <span className="agent-request-tray-collapsed-preview">
              {activeItem.memberLabel} · {activeItem.kind === 'approval' ? '待审批' : '待代答'}
            </span>
          )}
        </div>
        <button
          type="button"
          className="agent-request-tray-collapse"
          aria-expanded={!collapsed}
          aria-label={collapsed ? '展开待处理请求' : '收起待处理请求'}
          onClick={() => setCollapsed(value => !value)}
        >
          {collapsed ? <ChevronUp size={12} strokeWidth={1.75} aria-hidden="true" /> : <ChevronDown size={12} strokeWidth={1.75} aria-hidden="true" />}
          <span>{collapsed ? '展开' : '收起'}</span>
        </button>
      </header>

      {!collapsed && items.length >= 2 && (
        <div
          className="agent-request-tray-tabs"
          role="tablist"
          aria-label="切换待处理请求"
        >
          {items.map((item, index) => {
            const isSelected = item.key === activeKey;
            const kindText = item.kind === 'approval' ? '待审批' : '待代答';
            return (
              <button
                key={item.key}
                ref={node => {
                  tabRefs.current[index] = node;
                }}
                type="button"
                role="tab"
                id={`${baseId}-tab-${index}`}
                aria-selected={isSelected}
                aria-controls={panelId}
                tabIndex={isSelected ? 0 : -1}
                className="agent-request-tray-tab"
                data-kind={item.kind}
                data-live={item.live ? 'true' : 'false'}
                onClick={() => setSelection({ key: item.key, index })}
                onKeyDown={event => handleTabKeyDown(event, index)}
              >
                <span className="agent-request-tray-tab-icon" aria-hidden="true">
                  {item.kind === 'approval' ? <ShieldAlert size={12} strokeWidth={1.75} /> : <MessageCircleQuestion size={12} strokeWidth={1.75} />}
                </span>
                <span className="agent-request-tray-tab-label">
                  {item.taskLabel ? `${item.memberLabel} · ${item.taskLabel}` : item.memberLabel}
                </span>
                <span className="agent-request-tray-tab-kind">
                  {item.live ? kindText : `${kindText} · 已结束`}
                </span>
              </button>
            );
          })}
        </div>
      )}

      {!collapsed && (
        <div
          id={panelId}
          role={items.length >= 2 ? 'tabpanel' : undefined}
          aria-labelledby={items.length >= 2 ? activeTabId : undefined}
          className="agent-request-tray-panel"
        >
          {activeItem.kind === 'approval'
            ? renderApprovalBody(activeItem)
            : renderQuestionBody(activeItem)}
        </div>
      )}
    </section>
  );
}

export default AgentRequestBubbleTray;
