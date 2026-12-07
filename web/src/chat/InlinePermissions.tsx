import { useEffect, useRef, useState, type FormEvent } from 'react';
import { ArrowUpRight, Check, ShieldAlert, X } from 'lucide-react';
import { Button, ErrorDetail, errorDetail } from '../ui';
import { approvalKindLabel, approvalStatusLabel, instanceName } from './labels';
import type { AgentInstance, Approval } from './types';

function isSimpleInlinePermission(item: Approval): boolean {
  const managed = !!(
    item.execution_preview
    || item.proposed_configuration
    || item.dispatch_preview
    || item.proposed_selection
    || item.execution_state
  );
  const requiresReason = !!(
    item.recorded_decision
    || item.deny_reason_command
    || item.requirements
    || item.proposed_plan
    || item.plan_blocker
  );
  return item.allow_available !== false && !managed && !requiresReason;
}

function isEditableTarget(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return !!node.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]');
}

function isInCanvasScope(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  return !!node?.closest('[data-shortcut-scope="canvas"], .ds-canvas-wrap');
}

function hasVisibleDialog(): boolean {
  const hasLayout = document.body.getClientRects().length > 0;
  const dialogs = document.querySelectorAll<HTMLElement>('dialog[open], [role="dialog"]');
  for (const node of dialogs) {
    if (node.closest('[hidden], [inert]')) continue;
    if (node.getClientRects().length > 0 || (!hasLayout && getComputedStyle(node).display !== 'none')) return true;
  }
  return false;
}

/**
 * Native permission requests docked cleanly above the composer. Simple non-managed permissions allow direct inline
 * approve/deny (with optional reason and guarded Y/N hotkeys); complex, managed or governed approvals keep opening the
 * full ApprovalDialog so every server verification contract stays intact.
 */
export default function InlinePermissions({
  items,
  instances,
  disabled,
  visible = true,
  onOpen,
  onDecide,
}: {
  items: Approval[];
  instances: AgentInstance[];
  disabled: boolean;
  visible?: boolean;
  onOpen: (approval: Approval) => void;
  onDecide?: (approval: Approval, decision: 'allow' | 'deny', reason?: string) => Promise<void>;
}) {
  const requests = items.filter(item => ['tool', 'shell', 'network', 'mcp_call'].includes(item.kind));
  const [submitting, setSubmitting] = useState<{ id: string; decision: 'allow' | 'deny' } | null>(null);
  const [denyingId, setDenyingId] = useState<string | null>(null);
  const [denyReason, setDenyReason] = useState('');
  const [errorById, setErrorById] = useState<Record<string, string>>({});
  const denyInputRef = useRef<HTMLInputElement>(null);

  const primarySimple = onDecide ? requests.find(isSimpleInlinePermission) ?? null : null;
  const primarySimpleId = primarySimple?.id ?? null;

  useEffect(() => {
    if (denyingId && !requests.some(item => item.id === denyingId)) {
      setDenyingId(null);
      setDenyReason('');
    }
  }, [denyingId, requests]);

  useEffect(() => {
    if (!denyingId) return;
    window.requestAnimationFrame(() => {
      denyInputRef.current?.focus({ preventScroll: true });
    });
  }, [denyingId]);

  const trimmedReason = denyReason.trim();
  const reasonCount = [...trimmedReason].length;
  const reasonProblem = reasonCount > 2000
    ? '理由最多 2000 个字符。'
    : /[\u0000-\u001f\u007f-\u009f]/.test(trimmedReason)
      ? '理由请写成单行，不含控制字符。'
      : null;

  async function submitDecision(item: Approval, decision: 'allow' | 'deny', reason?: string) {
    if (!onDecide || disabled || submitting) return;
    setErrorById(current => {
      if (!current[item.id]) return current;
      const next = { ...current };
      delete next[item.id];
      return next;
    });
    setSubmitting({ id: item.id, decision });
    try {
      await onDecide(item, decision, reason);
      if (denyingId === item.id) {
        setDenyingId(null);
        setDenyReason('');
      }
    } catch (cause) {
      setErrorById(current => ({ ...current, [item.id]: errorDetail(cause) }));
    } finally {
      setSubmitting(null);
    }
  }

  function submitDenyForm(event: FormEvent, item: Approval) {
    event.preventDefault();
    if (reasonProblem) return;
    void submitDecision(item, 'deny', trimmedReason || undefined);
  }

  const latestRef = useRef({ visible, disabled, submitting, denyingId, primarySimple, onDecide, submitDecision });
  latestRef.current = { visible, disabled, submitting, denyingId, primarySimple, onDecide, submitDecision };

  useEffect(() => {
    if (!primarySimpleId || !visible || !onDecide) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const current = latestRef.current;
      if (!current.visible || current.disabled || !current.onDecide || current.submitting || current.denyingId || !current.primarySimple) return;
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
      if (hasVisibleDialog()) return;
      if (isEditableTarget(event.target) || isInCanvasScope(event.target)) return;
      const key = event.key.toLowerCase();
      if (key === 'y') {
        event.preventDefault();
        void current.submitDecision(current.primarySimple, 'allow');
      } else if (key === 'n' && current.primarySimple.deny_available !== false) {
        event.preventDefault();
        setDenyingId(current.primarySimple.id);
        setDenyReason('');
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [primarySimpleId, visible, onDecide]);

  if (!requests.length) return null;

  return <section className="inline-permissions" aria-label="待处理的执行权限">
    {requests.map(item => {
      const simple = !!onDecide && isSimpleInlinePermission(item);
      const isPrimary = simple && item.id === primarySimpleId;
      const busyThis = submitting?.id === item.id;
      const locked = disabled || !!submitting;
      const denyOpen = simple && denyingId === item.id;
      const cardError = errorById[item.id];
      return <article key={item.id} className="inline-permission" data-permission-id={item.id} data-simple={simple || undefined}>
        <ShieldAlert size={16} aria-hidden/>
        <div className="inline-permission-body">
          <header>
            <strong>{approvalStatusLabel(item)}</strong>
            <span>{instanceName(instances, item.instance_id)}</span>
            {isPrimary && !denyOpen && <span className="inline-permission-hotkey-hint" aria-hidden="true">快捷键 Y / N</span>}
          </header>
          <pre>{item.summary}</pre>
          {denyOpen && <form className="inline-permission-deny-form" onSubmit={event => submitDenyForm(event, item)}>
            <input
              ref={denyInputRef}
              type="text"
              className="inline-permission-reason-input"
              value={denyReason}
              maxLength={2000}
              disabled={locked}
              aria-label="拒绝理由（可选）"
              aria-invalid={!!reasonProblem || undefined}
              placeholder="可选：说明拒绝理由（Enter 确认拒绝，Esc 取消）"
              onChange={event => setDenyReason(event.target.value)}
              onKeyDown={event => {
                if (event.key === 'Escape' && !event.nativeEvent.isComposing && event.keyCode !== 229) {
                  event.preventDefault();
                  event.stopPropagation();
                  setDenyingId(null);
                  setDenyReason('');
                }
              }}
            />
            <Button type="submit" size="sm" variant="danger-quiet" busy={busyThis && submitting?.decision === 'deny'} disabled={locked || item.deny_available === false || !!reasonProblem}>确认拒绝</Button>
            <Button type="button" size="sm" variant="quiet" disabled={locked} onClick={() => { setDenyingId(null); setDenyReason(''); }}>取消</Button>
          </form>}
          {denyOpen && reasonProblem && <p className="inline-permission-error" role="alert">{reasonProblem}</p>}
          {cardError && <div className="inline-permission-error" role="alert">审批提交失败，请重试。<ErrorDetail text={cardError}/></div>}
          <div className="inline-permission-actions">
            {simple ? <>
              <Button
                size="sm"
                variant="primary"
                icon={<Check size={14}/>}
                busy={busyThis && submitting?.decision === 'allow'}
                disabled={locked}
                onClick={() => void submitDecision(item, 'allow')}
                aria-label={`批准${approvalKindLabel(item.kind)}权限请求`}
              >
                批准{isPrimary && <kbd className="inline-permission-kbd">Y</kbd>}
              </Button>
              {item.deny_available !== false && <Button
                size="sm"
                variant="secondary"
                icon={<X size={14}/>}
                disabled={locked}
                aria-expanded={denyOpen}
                onClick={() => {
                  if (denyOpen) { setDenyingId(null); setDenyReason(''); }
                  else { setDenyingId(item.id); setDenyReason(''); }
                }}
                aria-label={`拒绝${approvalKindLabel(item.kind)}权限请求`}
              >
                拒绝{isPrimary && <kbd className="inline-permission-kbd">N</kbd>}
              </Button>}
              <Button
                size="sm"
                variant="quiet"
                icon={<ArrowUpRight size={14}/>}
                disabled={locked}
                onClick={() => onOpen(item)}
                aria-label={`查看${approvalKindLabel(item.kind)}权限完整详情`}
              >
                完整详情
              </Button>
            </> : <Button
              size="sm"
              variant="secondary"
              icon={<ArrowUpRight size={14}/>}
              disabled={locked}
              onClick={() => onOpen(item)}
              aria-label={`查看${approvalKindLabel(item.kind)}权限请求`}
            >
              {item.recorded_decision ? '查看原决定与投递状态' : '查看并决定'}
            </Button>}
          </div>
        </div>
      </article>;
    })}
  </section>;
}
