import { memo, useCallback, useMemo, useRef, type ReactNode } from 'react';
import { CircleAlert, LoaderCircle, RotateCw } from 'lucide-react';
import AgentAvatar from '../AgentAvatar';
import { instanceRuntimeLabel } from '../labels';
import { shortModelName } from '../modelPreferences';
import type { AgentInstance, SummaryReport, WorkerCard } from '../types';
import type { TurnItem } from '../feed/feedStore';
import type { ActivitySummary, ContextReground, FeedMessage, TurnError, TurnState, TurnView } from '../feed/types';
import ToolCallGroupSummary, { type ToolCallGroupItem, type ToolCallGroupKind, type ToolCallGroupStatus } from '../ToolCallGroupSummary';
import TurnContent from './TurnContent';
import TurnChangedFilesCard from './TurnChangedFilesCard';
import { useDisclosure, useNow, useTranscript } from './context';
import { activityTitle, formatDuration, isTerminalTurn, kindOf, sessionModelHint, turnEffortSummary, turnErrorDetail, turnErrorSource, turnErrorTitle, turnLabel, usageText } from './presentation';
import { TurnPriceFacts } from '../../pricing/UsagePriceFacts';
import { nonzeroUsd } from '../../pricing/money';
import { CopyErrorButton } from '../../ui';
import NativeHeaderCaptureNotice from '../NativeHeaderCaptureNotice';

export type TurnSlots = {
  renderMessage: (message: FeedMessage) => ReactNode;
  renderSummary?: (report: SummaryReport) => ReactNode;
};

/**
 * One native turn: compact instance/model identity, body (prose, tool rows, groups) and a unified status/actions footer.
 * "正在运行" appears only for `running`; input still being written is distinct from confirmed delivery.
 */
function TurnBlock({
  turn,
  items,
  report,
  live = false,
  retryable = false,
  compactHeader = false,
  isLatestCompleted = false,
  renderMessage,
  renderSummary,
}: TurnSlots & {
  turn: TurnView;
  items: TurnItem[];
  report: SummaryReport | null;
  live?: boolean;
  retryable?: boolean;
  compactHeader?: boolean;
  isLatestCompleted?: boolean;
}) {
  const { instances } = useTranscript();
  const instance = instances.find(item => item.instance_id === turn.instance_id);
  const name = instance?.label ?? (turn.role === 'coordinator' ? '主控' : '执行者');
  if (turn.summary_only || report) return <section className="transcript-turn summary-only" data-transcript-anchor={`turn:${turn.id}`} aria-label={`${name}的自动汇总轮次`}>
    {report && renderSummary ? renderSummary(report) : <TurnStatus turn={turn} live={live} prefix="自动汇总"/>}
    {items.length > 0 && <TurnContent turn={turn} items={items} renderMessage={renderMessage}/>}
    {(turn.usage || turn.cost_reservation) && <details className="turn-summary-usage"><summary>汇总轮次用量与价格</summary><p>{usageText(turn.usage)}</p><TurnPriceFacts reservation={turn.cost_reservation} price={turn.usage?.price_ref} instances={instances}/></details>}
    {turn.error && <TurnFailure error={turn.error} hint={sessionModelHint(turn, instance)}/>}
    {turn.error && <NativeHeaderCaptureNotice value={turn.header_capture}/>}
  </section>;
  return <NativeTurn turn={turn} items={items} live={live} retryable={retryable} compactHeader={compactHeader} isLatestCompleted={isLatestCompleted} name={name} instance={instance} renderMessage={renderMessage}/>;
}

/** Keep a compact identity visible; consecutive unchanged main-scope turns collapse to a subtle actor line. */
function NativeTurn({
  turn,
  items,
  live,
  retryable,
  compactHeader,
  isLatestCompleted,
  name,
  instance,
  renderMessage,
}: {
  turn: TurnView;
  items: TurnItem[];
  live: boolean;
  retryable: boolean;
  compactHeader: boolean;
  isLatestCompleted: boolean;
  name: string;
  instance?: AgentInstance;
  renderMessage: TurnSlots['renderMessage'];
}) {
  const { instances, workers, toggle, onRetryTurn, retryDisabled, inspectedTurnId, onInspectTurnDetails } = useTranscript();
  const turnRef = useRef<HTMLElement>(null);
  const isInspected = inspectedTurnId === turn.id;
  const retry = retryable && onRetryTurn && turn.role === 'coordinator' && turn.state === 'failed' && turn.redeliverable ? () => onRetryTurn(turn.id) : undefined;
  const effort = turnEffortSummary(turn);
  const role = turn.role === 'coordinator' ? '主控' : '执行者';
  const runtime = instance ? instanceRuntimeLabel(instance) : null;
  const displayItems = useMemo(() => withoutRepeatedReason(items, turn.error), [items, turn.error]);
  const toolSummaryItems = useMemo(
    () => buildTurnToolCallItems(displayItems, turn.state, instances, workers),
    [displayItems, turn.state, instances, workers],
  );
  const canMergeFooter = turn.state !== 'running' && displayItems.at(-1)?.kind === 'text';
  const handleToggleDetails = useCallback(() => {
    onInspectTurnDetails?.(turn);
  }, [onInspectTurnDetails, turn]);
  const detailsControl = useMemo(
    () => (onInspectTurnDetails ? { open: isInspected, toggle: handleToggleDetails, panel: 'turn-info-card' } : undefined),
    [onInspectTurnDetails, isInspected, handleToggleDetails],
  );
  const inlineStatus = useMemo(
    () => (canMergeFooter ? <TurnStatus turn={turn} live={live} details={detailsControl} inline/> : undefined),
    [canMergeFooter, turn, live, detailsControl],
  );

  const handleSelectToolItem = useCallback((item: ToolCallGroupItem) => {
    const root = turnRef.current;
    if (!root) return;
    const anchor = [...root.querySelectorAll<HTMLElement>('[data-transcript-anchor]')].find(
      el => el.dataset.transcriptAnchor === `activity:${item.id}`,
    );
    if (!anchor) return;
    const processDetails = anchor.closest<HTMLDetailsElement>('details.turn-process');
    if (processDetails && !processDetails.open) {
      const processKey = processDetails.dataset.transcriptAnchor;
      if (processKey) toggle(processKey, false);
      else processDetails.open = true;
    }
    const groupEl = anchor.closest<HTMLElement>('.activity-group[data-transcript-anchor]');
    if (groupEl) {
      const groupKey = groupEl.dataset.transcriptAnchor;
      const itemsWrap = groupEl.querySelector<HTMLElement>('.activity-group-items');
      if (groupKey && itemsWrap?.hidden) toggle(groupKey, false);
    }
    let parentRow = anchor.parentElement?.closest<HTMLElement>('.activity-row[data-transcript-anchor]') ?? null;
    while (parentRow) {
      const parentId = parentRow.dataset.transcriptAnchor?.slice('activity:'.length);
      const parentTrigger = [...parentRow.children].find(
        (child): child is HTMLButtonElement => child.tagName === 'BUTTON' && child.classList.contains('activity-trigger'),
      );
      if (parentId && parentTrigger?.getAttribute('aria-expanded') === 'false') {
        toggle(parentId, false);
      }
      parentRow = parentRow.parentElement?.closest<HTMLElement>('.activity-row[data-transcript-anchor]') ?? null;
    }
    const trigger = [...anchor.children].find(
      (child): child is HTMLButtonElement => child.tagName === 'BUTTON' && child.classList.contains('activity-trigger'),
    );
    if (trigger) {
      if (trigger.getAttribute('aria-expanded') === 'false') {
        toggle(item.id, false);
      }
      if (typeof trigger.scrollIntoView === 'function') {
        trigger.scrollIntoView({ block: 'nearest' });
      }
      trigger.focus();
      if (document.activeElement !== trigger) {
        window.requestAnimationFrame(() => trigger.focus());
      }
    } else if (typeof anchor.scrollIntoView === 'function') {
      anchor.scrollIntoView({ block: 'nearest' });
    }
  }, [toggle]);

  return <section ref={turnRef} className={`transcript-turn state-${turn.state}${isInspected ? ' details-open' : ''}${isLatestCompleted ? ' is-latest-completed' : ''}${compactHeader ? ' is-compact-header' : ''}`} data-transcript-anchor={`turn:${turn.id}`} data-turn-state={turn.state} data-role={turn.role} data-inspected={isInspected ? 'true' : undefined} aria-label={`${name}的轮次`}>
    <header className={`turn-header${compactHeader ? ' is-compact' : ''}`}>
      <AgentAvatar runtime={instance?.runtime} className="turn-avatar"/>
      <strong title={runtime ? `${role} · ${runtime}` : role}>{name}</strong>
      {!compactHeader && (turn.observed_model || effort) && <span className="turn-model-meta">
        {turn.observed_model && <span className="turn-model" title={turn.observed_model}>{shortModelName(turn.observed_model)}</span>}
        {turn.observed_model && effort && <span className="turn-meta-sep" aria-hidden="true">·</span>}
        {effort && <span className="turn-effort-summary">{effort}</span>}
      </span>}
      {turn.revision !== null && <span className="turn-revision">r{turn.revision}</span>}
    </header>
    {toolSummaryItems.length >= 2 && (
      <ToolCallGroupSummary
        items={toolSummaryItems}
        defaultExpanded={false}
        label={`${name}本轮操作摘要`}
        onSelectItem={handleSelectToolItem}
        className="mb-2"
      />
    )}
    <TurnContent turn={turn} items={displayItems} renderMessage={renderMessage} finalFooterExtra={inlineStatus}/>
    <TurnChangedFilesCard turnId={turn.id} items={displayItems}/>
    {!canMergeFooter && <TurnStatus turn={turn} live={live} details={detailsControl}/>}
    {turn.error && <TurnFailure error={turn.error} hint={sessionModelHint(turn, instance)} onRetry={retry} retryDisabled={retryDisabled}/>}
    {turn.error && <NativeHeaderCaptureNotice value={turn.header_capture}/>}
    {!turn.error && retry && <div className="turn-retry"><button type="button" className="button secondary small" onClick={retry} disabled={retryDisabled}><RotateCw size={14} strokeWidth={1.75} aria-hidden/>重新投递原消息</button></div>}
    {!!turn.redelivered?.length && <p className="turn-redelivered" role="status">原消息已重新投递</p>}
  </section>;
}
export default memo(TurnBlock);

function mapToolKind(activity: ActivitySummary): ToolCallGroupKind {
  switch (kindOf(activity)) {
    case 'read': return 'read';
    case 'file_change': return 'edit';
    case 'command': return 'command';
    case 'search': return 'search';
    case 'mcp': return 'mcp';
    default: return 'other';
  }
}

function mapToolStatus(activity: ActivitySummary, turnState: TurnState): ToolCallGroupStatus {
  if (activity.status === 'failed' || (activity.exit_code !== null && activity.exit_code !== 0)) {
    return 'error';
  }
  if (
    turnState === 'running'
    && (activity.status === 'started' || activity.status === 'pending' || activity.status === 'output_only' || activity.status === 'awaiting_approval')
  ) {
    return 'running';
  }
  return 'done';
}

function observedActivityDurationMs(activity: ActivitySummary): number | undefined {
  if (activity.duration && Number.isFinite(activity.duration.ms) && activity.duration.ms >= 0) {
    return activity.duration.ms;
  }
  if (
    typeof activity.started_at_ms === 'number'
    && typeof activity.ended_at_ms === 'number'
    && Number.isFinite(activity.started_at_ms)
    && Number.isFinite(activity.ended_at_ms)
    && activity.ended_at_ms >= activity.started_at_ms
  ) {
    return activity.ended_at_ms - activity.started_at_ms;
  }
  return undefined;
}

/** Build factual ToolCallGroupItem entries from observed turn tool/command activities (excluding reasoning/plan). */
export function buildTurnToolCallItems(
  items: readonly TurnItem[],
  turnState: TurnState,
  instances: AgentInstance[] = [],
  workers: WorkerCard[] = [],
): ToolCallGroupItem[] {
  const result: ToolCallGroupItem[] = [];
  for (const item of items) {
    if (item.kind !== 'activity') continue;
    const { activity } = item;
    const kind = kindOf(activity);
    if (kind === 'reasoning' || kind === 'plan') continue;
    const title = activityTitle(activity, instances, workers);
    const name = activity.tool_name.trim() || title.verb;
    let rawTarget: string | undefined;
    if (kind === 'file_change') {
      const [first] = activity.files;
      rawTarget = activity.files.length === 1
        ? (first?.path ?? '路径已隐藏')
        : activity.summary.trim() || (activity.files.length > 1 ? `${activity.files.length} 个文件` : undefined);
    } else {
      rawTarget = activity.summary.trim() || undefined;
    }
    const target = rawTarget && rawTarget !== name ? rawTarget : undefined;
    const durationMs = observedActivityDurationMs(activity);
    result.push({
      id: activity.id,
      name,
      kind: mapToolKind(activity),
      ...(target ? { target } : {}),
      status: mapToolStatus(activity, turnState),
      ...(durationMs !== undefined ? { durationMs } : {}),
    });
  }
  return result;
}

const flat = (text?: string | null) => (text ?? '').replace(/\s+/g, ' ').trim();
/**
 * A native API error often arrives twice: as the turn's last assistant text and as its terminal reason. The failure
 * block shows the reason, so a last text that only repeats it is not rendered above it. Any other text stays.
 */
function withoutRepeatedReason(items: TurnItem[], error: TurnError | null | undefined) {
  const reason = flat(error?.message);
  const last = [...items].reverse().find(item => item.kind === 'text');
  if (!reason || last?.kind !== 'text') return items;
  const text = flat(last.message.text);
  const [short, long] = text.length <= reason.length ? [text, reason] : [reason, text];
  const repeated = text === reason || short.length >= 16 && short.length >= long.length * 0.6 && long.includes(short);
  return repeated ? items.filter(item => item !== last) : items;
}

/** State and delivery labels are live; the ticking elapsed time stays outside those regions. */
const TurnStatus = memo(function TurnStatus({ turn, live, prefix, details, inline = false }: { turn: TurnView; live: boolean; prefix?: string; details?: { open: boolean; toggle: () => void; panel: string }; inline?: boolean }) {
  const running = turn.state === 'running'; const now = useNow(running);
  const [usageOpen, toggleUsage] = useDisclosure(`turn-usage:${turn.id}`);
  const state = turnLabel(turn.state);
  const completedQuiet = !prefix && turn.state === 'completed';
  const elapsed = running && turn.started_at_ms !== null
    ? `已用 ${formatDuration(Math.max(0, now - turn.started_at_ms))}`
    : isTerminalTurn(turn.state) && turn.started_at_ms !== null && turn.ended_at_ms !== null
      ? formatDuration(Math.max(0, turn.ended_at_ms - turn.started_at_ms))
      : null;
  const fallbackUsage = !details && !prefix && isTerminalTurn(turn.state) && turn.usage;
  const content = <>
    {!completedQuiet && (running ? <LoaderCircle className="turn-spinner" size={14} strokeWidth={1.75} aria-hidden/> : <span className="activity-dot" aria-hidden/>)}
    {!completedQuiet && <span aria-live={live ? 'polite' : undefined}>{prefix ? `${prefix} · ` : ''}{state.label}</span>}
    {elapsed && <span className="turn-elapsed">{elapsed}</span>}
    {turn.context_reground && <RegroundStatus value={turn.context_reground} live={live}/>}
    {turn.cost_reservation?.state === 'held' && nonzeroUsd(turn.cost_reservation.amount_usd) && <span className="turn-reservation">登记预留 {turn.cost_reservation.amount_usd} USD</span>}
    {fallbackUsage && <>
      <button type="button" className="text-button turn-details-toggle" aria-expanded={usageOpen} onClick={toggleUsage}>{usageOpen ? '收起用量' : '用量'}</button>
      {usageOpen && <span className="turn-usage">{usageText(turn.usage)}</span>}
    </>}
    {details && <button type="button" className="text-button turn-details-toggle" aria-expanded={details.open} aria-controls={details.open ? details.panel : undefined} onClick={details.toggle}>{details.open ? '收起本轮详情' : '本轮详情'}</button>}
  </>;
  if (inline) {
    return <span className={`turn-status turn-status-inline tone-${state.tone}`} aria-label={completedQuiet ? state.label : undefined}>{content}</span>;
  }
  return <footer className={`turn-status tone-${state.tone}`} aria-label={completedQuiet ? state.label : undefined}>{content}</footer>;
});

const REGROUND_REASON: Record<ContextReground['reason'], string> = {
  compacted: '压缩后', resumed: '会话恢复后', new_coordinator_session: '主控会话重建后',
};
function RegroundStatus({ value, live }: { value: ContextReground; live: boolean }) {
  const delivered = value.delivered === true;
  const reason = REGROUND_REASON[value.reason];
  return <span className={`turn-reground tone-${delivered ? 'muted' : 'pending'}`} aria-live={live ? 'polite' : undefined}>
    {delivered ? '工作上下文已补回' : '工作上下文待送达'}{reason && <span className="turn-reground-reason"> · {reason}</span>}
  </span>;
}

/**
 * The failure category sits where the turn failed, with the next step when one is known; the redacted reason, its
 * source and the error code stay folded under 「详情」.
 */
function TurnFailure({ error, hint = null, onRetry, retryDisabled = false }: { error: TurnError; hint?: string | null; onRetry?: () => void; retryDisabled?: boolean }) {
  return <div className="turn-error"><CircleAlert size={14} strokeWidth={1.75} aria-hidden/><div className="turn-error-body">
    <strong className="turn-error-title">{turnErrorTitle(error)}</strong>
    {hint && <p className="turn-error-hint">{hint}</p>}
    {onRetry && <button type="button" className="button secondary small turn-error-retry" onClick={onRetry} disabled={retryDisabled}><RotateCw size={14} strokeWidth={1.75} aria-hidden/>重新投递原消息</button>}
    <details className="error-notice-detail"><summary>详情</summary>
      {error.message ? <pre>{error.message}</pre> : <p>原生未提供更多说明。</p>}
      {error.truncated && <p>原因过长，只保留了前一部分。</p>}
      <p className="turn-error-code">错误码 <code>{error.code}</code> · 来源：{turnErrorSource(error.source)}</p>
      <CopyErrorButton text={turnErrorDetail(error)}/>
    </details>
  </div></div>;
}
