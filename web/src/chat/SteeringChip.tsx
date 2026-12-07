import { useId, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronUp,
  Clock,
  CornerDownRight,
  RotateCcw,
  X,
  Zap,
} from 'lucide-react';

export type SteeringDeliveryMode = 'next_turn' | 'steer_current_turn';

export type SteeringReceiptState = 'queued' | 'delivered' | 'failed_retained';

export type SteeringChipTone = 'neutral' | 'success' | 'live' | 'warning';

export type SteeringChipMeta = {
  mode: SteeringDeliveryMode;
  state: SteeringReceiptState;
  /** Primary truthful badge text shown directly in the pill. */
  label: string;
  /** Mode label (`下轮送达` vs `当前轮插话`). */
  modeLabel: string;
  /** Receipt status label (`排队等下轮` / `下轮已送达` / `已注入当前轮` / `插话失败，已保留队列`). */
  receiptLabel: string;
  /** Semantic surface tone. */
  tone: SteeringChipTone;
  /** Honest explanatory copy for tooltips and assistive descriptions. */
  honestNotice: string;
  /** ARIA live role: warnings announce as `alert`, normal delivery states use `status`. */
  role: 'status' | 'alert';
};

export type SteeringChipProps = {
  mode: SteeringDeliveryMode;
  state: SteeringReceiptState;
  /** Optional diagnostic reason when steering could not take effect (surfaced honestly in tooltip & SR text). */
  reason?: string | null;
  /** Tighter pill height/padding for inline turn headers or dense rows. */
  compact?: boolean;
  /** Quiet retry button, rendered only when `state === 'failed_retained'`. */
  onRetry?: () => void;
  /** Quiet fallback button to switch a retained failed steer to next-turn delivery. */
  onMoveToNextTurn?: () => void;
  /** Disables quiet recovery buttons. */
  disabled?: boolean;
  /** Optional extra class name. */
  className?: string;
};

export type SteeringTraceItem = {
  id: string;
  text: string;
  /** Whether the message carries attached files, evidence, or resource refs so empty text avoids misleading copy. */
  hasAttachments?: boolean;
  mode: SteeringDeliveryMode;
  state: SteeringReceiptState;
  /** Optional failure or retention detail shown truthfully when `state === 'failed_retained'`. */
  reason?: string | null;
  /** Optional target instance or member label (e.g. `@分析实例`). */
  targetLabel?: string | null;
  /** Optional creation timestamp (epoch ms). */
  createdAtMs?: number | null;
  /** Whether the queued/retained item can be cancelled (defaults to `state !== 'delivered'`). */
  cancellable?: boolean;
};

export type SteeringTraceStripProps = {
  items: readonly SteeringTraceItem[];
  /** Visual placement hint (`'turn'` inside/above a turn block, `'composer'` docked near composer). */
  placement?: 'composer' | 'turn';
  /** Uncontrolled initial expanded state when 2+ items exist (defaults to `false` to prevent layout bloat). */
  defaultExpanded?: boolean;
  /** Controlled expanded state. */
  expanded?: boolean;
  /** Controlled expanded change handler. */
  onExpandedChange?: (expanded: boolean) => void;
  /** Optional cancel handler for queued/retained items. */
  onCancelQueued?: (id: string) => void;
  /** Optional retry handler for failed mid-turn steer items. */
  onRetrySteer?: (id: string) => void;
  /** Optional move-to-next-turn handler for failed mid-turn steer items. */
  onMoveToNextTurn?: (id: string) => void;
  /** Disables interactive buttons. */
  disabled?: boolean;
  /** Accessible landmark label. */
  ariaLabel?: string;
  /** Optional extra class name. */
  className?: string;
};

/**
 * Pure semantic resolver for steering/queue delivery pills.
 * Enforces PrismLab AGENTS.md §2.2 honesty rules: never fabricates delivery,
 * clearly distinguishes next-turn queueing vs mid-turn live steering, and
 * surfaces retained failed steers as an explicit warning without dropping them.
 */
export function steeringChipMeta(
  mode: SteeringDeliveryMode,
  state: SteeringReceiptState,
): SteeringChipMeta {
  if (mode === 'next_turn') {
    if (state === 'queued') {
      return {
        mode,
        state,
        label: '下轮送达 · 排队中',
        modeLabel: '下轮送达',
        receiptLabel: '排队等下轮',
        tone: 'neutral',
        honestNotice: '消息已保存，当前轮结束后按顺序进入下一轮。',
        role: 'status',
      };
    }
    if (state === 'delivered') {
      return {
        mode,
        state,
        label: '下轮已送达',
        modeLabel: '下轮送达',
        receiptLabel: '下轮已送达',
        tone: 'success',
        honestNotice: '消息已按顺序送达下一轮。',
        role: 'status',
      };
    }
    return {
      mode,
      state,
      label: '下轮未送达 · 已保留队列',
      modeLabel: '下轮送达',
      receiptLabel: '未送达，已保留队列',
      tone: 'warning',
      honestNotice: '下轮未送达，消息已保留在队列中。',
      role: 'alert',
    };
  }

  if (state === 'queued') {
    return {
      mode,
      state,
      label: '当前轮插话 · 投递中',
      modeLabel: '当前轮插话',
      receiptLabel: '当前轮投递中',
      tone: 'live',
      honestNotice: '正在投递到当前轮，尚未收到回执。',
      role: 'status',
    };
  }
  if (state === 'delivered') {
    return {
      mode,
      state,
      label: '已注入当前轮',
      modeLabel: '当前轮插话',
      receiptLabel: '已注入当前轮',
      tone: 'live',
      honestNotice: '当前轮已确认收到这条插话。',
      role: 'status',
    };
  }
  return {
    mode,
    state,
    label: '插话未生效 · 已保留队列',
    modeLabel: '当前轮插话',
    receiptLabel: '插话失败，已保留队列',
    tone: 'warning',
    honestNotice: '插话未生效，消息已保留在队列中，不会自动重发。',
    role: 'alert',
  };
}

function renderChipGlyph(mode: SteeringDeliveryMode, state: SteeringReceiptState) {
  if (state === 'failed_retained') {
    return <AlertTriangle className="steering-chip-glyph" size={12} aria-hidden="true" />;
  }
  if (mode === 'next_turn') {
    return state === 'delivered' ? (
      <Check className="steering-chip-glyph" size={12} aria-hidden="true" />
    ) : (
      <Clock className="steering-chip-glyph" size={12} aria-hidden="true" />
    );
  }
  if (state === 'delivered') {
    return <Check className="steering-chip-glyph" size={12} aria-hidden="true" />;
  }
  return <Zap className="steering-chip-glyph" size={12} aria-hidden="true" />;
}

function formatTraceTime(value?: number | null): string | null {
  if (value == null || !Number.isFinite(value)) return null;
  return new Date(value).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });
}

function previewText(text: string, hasAttachments?: boolean): string {
  const normalized = text.replace(/\s+/g, ' ').trim();
  if (normalized.length > 0) return normalized;
  return hasAttachments === false ? '（无文本内容）' : '（仅附件/引用）';
}

function pickLeadItem(items: readonly SteeringTraceItem[]): SteeringTraceItem {
  const failed = items.find(item => item.state === 'failed_retained');
  if (failed) return failed;
  const activeSteer = items.find(item => item.mode === 'steer_current_turn' && item.state === 'queued');
  if (activeSteer) return activeSteer;
  const queued = items.find(item => item.state === 'queued');
  if (queued) return queued;
  return items[items.length - 1];
}

function isCancellable(item: SteeringTraceItem): boolean {
  return item.cancellable ?? item.state !== 'delivered';
}

export function SteeringChip({
  mode,
  state,
  reason = null,
  compact = false,
  onRetry,
  onMoveToNextTurn,
  disabled = false,
  className,
}: SteeringChipProps) {
  const reasonId = useId();
  const meta = steeringChipMeta(mode, state);
  const trimmedReason = reason?.trim() || null;
  const tooltip = trimmedReason ? `${meta.label}：${trimmedReason}` : meta.honestNotice;
  const showRecoveryActions = state === 'failed_retained' && (Boolean(onRetry) || Boolean(onMoveToNextTurn));
  const showLiveDot = mode === 'steer_current_turn' && state === 'queued';

  const groupClass = ['steering-chip-group', compact ? 'is-compact' : '', className ?? '']
    .filter(Boolean)
    .join(' ');

  return (
    <span
      className={groupClass}
      data-mode={mode}
      data-state={state}
      data-tone={meta.tone}
    >
      <span
        className="steering-chip"
        role={meta.role}
        title={tooltip}
        aria-describedby={trimmedReason ? reasonId : undefined}
        data-mode={mode}
        data-state={state}
        data-tone={meta.tone}
      >
        {showLiveDot ? (
          <span className="steering-chip-live-dot" aria-hidden="true" />
        ) : (
          renderChipGlyph(mode, state)
        )}
        <span className="steering-chip-label">{meta.label}</span>
      </span>

      {trimmedReason && (
        <span id={reasonId} className="steering-sr-only">
          {trimmedReason}
        </span>
      )}

      {showRecoveryActions && (
        <span className="steering-chip-actions" role="group" aria-label="插话失败后续操作">
          {onRetry && (
            <button
              type="button"
              className="steering-chip-action"
              onClick={onRetry}
              disabled={disabled}
            >
              <RotateCcw size={11} aria-hidden="true" />
              <span>重试插话</span>
            </button>
          )}
          {onMoveToNextTurn && (
            <button
              type="button"
              className="steering-chip-action"
              onClick={onMoveToNextTurn}
              disabled={disabled}
            >
              <CornerDownRight size={11} aria-hidden="true" />
              <span>改送下轮</span>
            </button>
          )}
        </span>
      )}
    </span>
  );
}

export function SteeringTraceStrip({
  items,
  placement = 'turn',
  defaultExpanded = false,
  expanded,
  onExpandedChange,
  onCancelQueued,
  onRetrySteer,
  onMoveToNextTurn,
  disabled = false,
  ariaLabel = '插话与排队投递追踪',
  className,
}: SteeringTraceStripProps) {
  const listId = useId();
  const [uncontrolledExpanded, setUncontrolledExpanded] = useState(defaultExpanded);

  if (items.length === 0) return null;

  const isControlled = typeof expanded === 'boolean';
  const isExpanded = isControlled ? expanded : uncontrolledExpanded;

  function setExpanded(next: boolean) {
    if (!isControlled) setUncontrolledExpanded(next);
    onExpandedChange?.(next);
  }

  function handleRegionKeyDown(event: ReactKeyboardEvent<HTMLElement>) {
    if (event.key === 'Escape' && items.length > 1 && isExpanded) {
      event.preventDefault();
      setExpanded(false);
    }
  }

  const rootClass = ['steering-trace-strip', `is-${placement}`, className ?? '']
    .filter(Boolean)
    .join(' ');

  if (items.length === 1) {
    const item = items[0];
    const textPreview = previewText(item.text, item.hasAttachments);
    const reasonText = item.state === 'failed_retained' ? item.reason?.trim() || null : null;
    const canCancel = Boolean(onCancelQueued) && isCancellable(item);
    const timeLabel = formatTraceTime(item.createdAtMs);

    return (
      <section
        className={rootClass}
        role="region"
        aria-label={ariaLabel}
        data-count="1"
        data-has-warning={item.state === 'failed_retained' ? 'true' : undefined}
      >
        <div className="steering-trace-single">
          <div className="steering-trace-single-main">
            <SteeringChip
              mode={item.mode}
              state={item.state}
              reason={item.reason}
              compact
              onRetry={
                item.state === 'failed_retained' && onRetrySteer
                  ? () => onRetrySteer(item.id)
                  : undefined
              }
              onMoveToNextTurn={
                item.state === 'failed_retained' && onMoveToNextTurn
                  ? () => onMoveToNextTurn(item.id)
                  : undefined
              }
              disabled={disabled}
            />
            {item.targetLabel && <span className="steering-trace-target">{item.targetLabel}</span>}
            <span className="steering-trace-preview" title={item.text}>
              {textPreview}
            </span>
          </div>

          <div className="steering-trace-row-end">
            {timeLabel && <span className="steering-trace-time">{timeLabel}</span>}
            {canCancel && onCancelQueued && (
              <button
                type="button"
                className="steering-trace-cancel"
                aria-label={`取消排队：${textPreview}`}
                title="取消排队"
                disabled={disabled}
                onClick={() => onCancelQueued(item.id)}
              >
                <X size={12} aria-hidden="true" />
                <span>取消</span>
              </button>
            )}
          </div>
        </div>

        {reasonText && (
          <p className="steering-trace-reason" role="note">
            {reasonText}
          </p>
        )}
      </section>
    );
  }

  const lead = pickLeadItem(items);
  const failedCount = items.filter(item => item.state === 'failed_retained').length;
  const queuedCount = items.filter(item => item.state === 'queued').length;
  const deliveredCount = items.filter(item => item.state === 'delivered').length;
  const summaryParts: string[] = [];
  if (failedCount > 0) summaryParts.push(`${failedCount} 条未生效`);
  if (queuedCount > 0) summaryParts.push(`${queuedCount} 条待送达`);
  if (deliveredCount > 0) summaryParts.push(`${deliveredCount} 条已确认`);

  return (
    <section
      className={rootClass}
      role="region"
      aria-label={ariaLabel}
      data-count={String(items.length)}
      data-expanded={isExpanded ? 'true' : 'false'}
      data-has-warning={failedCount > 0 ? 'true' : undefined}
      onKeyDown={handleRegionKeyDown}
    >
      <button
        type="button"
        className="steering-trace-summary"
        aria-expanded={isExpanded}
        aria-controls={listId}
        onClick={() => setExpanded(!isExpanded)}
      >
        <span className="steering-trace-summary-left">
          <SteeringChip mode={lead.mode} state={lead.state} reason={lead.reason} compact />
          <span className="steering-trace-count">{items.length} 条追踪</span>
          {summaryParts.length > 0 && (
            <span className="steering-trace-breakdown">{summaryParts.join(' · ')}</span>
          )}
          <span className="steering-trace-preview">{previewText(lead.text, lead.hasAttachments)}</span>
        </span>
        <span className="steering-trace-chevron" aria-hidden="true">
          {isExpanded ? <ChevronUp size={12} /> : <ChevronDown size={12} />}
        </span>
      </button>

      {isExpanded && (
        <ol id={listId} className="steering-trace-list">
          {items.map(item => {
            const textPreview = previewText(item.text, item.hasAttachments);
            const reasonText = item.state === 'failed_retained' ? item.reason?.trim() || null : null;
            const canCancel = Boolean(onCancelQueued) && isCancellable(item);
            const timeLabel = formatTraceTime(item.createdAtMs);

            return (
              <li
                key={item.id}
                className="steering-trace-item"
                data-mode={item.mode}
                data-state={item.state}
              >
                <div className="steering-trace-item-head">
                  <SteeringChip
                    mode={item.mode}
                    state={item.state}
                    reason={item.reason}
                    compact
                    onRetry={
                      item.state === 'failed_retained' && onRetrySteer
                        ? () => onRetrySteer(item.id)
                        : undefined
                    }
                    onMoveToNextTurn={
                      item.state === 'failed_retained' && onMoveToNextTurn
                        ? () => onMoveToNextTurn(item.id)
                        : undefined
                    }
                    disabled={disabled}
                  />
                  {item.targetLabel && <span className="steering-trace-target">{item.targetLabel}</span>}
                  <span className="steering-trace-row-end">
                    {timeLabel && <span className="steering-trace-time">{timeLabel}</span>}
                    {canCancel && onCancelQueued && (
                      <button
                        type="button"
                        className="steering-trace-cancel"
                        aria-label={`取消排队：${textPreview}`}
                        title="取消排队"
                        disabled={disabled}
                        onClick={() => onCancelQueued(item.id)}
                      >
                        <X size={12} aria-hidden="true" />
                        <span>取消</span>
                      </button>
                    )}
                  </span>
                </div>

                <p className="steering-trace-item-text">{textPreview}</p>

                {reasonText && (
                  <p className="steering-trace-reason" role="note">
                    {reasonText}
                  </p>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
}

export default SteeringChip;
