import { useCallback, useEffect, useId, useRef, useState } from 'react';
import {
  Activity,
  Check,
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Clock,
  Coins,
  Copy,
  Cpu,
  Gauge,
  Layers,
  LoaderCircle,
  PauseCircle,
  ShieldCheck,
  Sparkles,
  Tag,
  Wallet,
  X,
} from 'lucide-react';
import AgentAvatar from './AgentAvatar';
import ContextInspectorCard from './ContextInspectorCard';
import NativeHeaderCaptureNotice from './NativeHeaderCaptureNotice';
import { contextPercent } from './contextUsage';
import { instanceRuntimeLabel, runtimeLabel } from './labels';
import type { AgentInstance } from './types';
import type { TurnUsage, TurnView } from './feed/types';
import { useNow } from './transcript/context';
import { canonicalEffortToken } from './modelPreferences';
import {
  formatDuration,
  isTerminalTurn,
  turnEffortText,
  turnLabel,
  usageText,
} from './transcript/presentation';
import { PRICE_FIELDS, type CostReservation, type FrozenUsagePrice } from '../pricing/types';

export type TurnInfoCardProps = {
  turn: TurnView;
  instances: AgentInstance[];
  turnIndex?: number;
  totalTurns?: number;
  onPrevTurn?: () => void;
  onNextTurn?: () => void;
  onClose: () => void;
};

const RESERVATION_STATE_LABEL: Record<CostReservation['state'], string> = {
  held: '预留保留中',
  settled: '已结算',
  released: '预留已释放',
};

const COST_SOURCE_LABEL: Record<NonNullable<CostReservation['settlement_source']>, string> = {
  native: '原生费用报告',
  estimated: '用户单价估算',
  unknown: '来源未知',
};

const RELEASE_REASON_LABEL: Record<NonNullable<CostReservation['release_reason']>, string> = {
  not_written: '输入未写入原生',
  native_refused: '原生拒绝输入',
};

const USAGE_SCOPE_SHORT: Record<NonNullable<TurnUsage['scope']>, string> = {
  turn_total: '本轮合计',
  last_request: '最后请求',
  last_message: '最后消息',
};

function formatTokenCount(value: number | null): string {
  if (value === null) return '未知';
  return value.toLocaleString('en-US');
}

function formatUsd(value: number): string {
  return `$${value.toFixed(value < 0.01 ? 4 : 2)}`;
}

function usageCompactSummary(usage: TurnUsage): { primary: string; details: string[] } {
  const input = formatTokenCount(usage.input_tokens);
  const output = formatTokenCount(usage.output_tokens);
  const primary = `${input} 入 / ${output} 出`;

  const details: string[] = [];
  if (usage.scope && USAGE_SCOPE_SHORT[usage.scope]) {
    details.push(USAGE_SCOPE_SHORT[usage.scope]);
  }
  const cacheRead = usage.metering?.cache_read_tokens;
  const cacheWrite = usage.metering?.cache_write_tokens;
  if (cacheRead !== undefined && cacheRead !== null) {
    details.push(`缓存读 ${cacheRead.toLocaleString('en-US')}`);
  } else if (usage.input_includes_cache === true) {
    details.push('输入含缓存');
  } else if (usage.input_includes_cache === false) {
    details.push('不含缓存读取');
  }
  if (cacheWrite !== undefined && cacheWrite !== null && cacheWrite > 0) {
    details.push(`缓存写 ${cacheWrite.toLocaleString('en-US')}`);
  }

  if (usage.cost_source === 'estimated') {
    details.push(`估算 ${usage.estimated_cost_usd != null ? `$${usage.estimated_cost_usd}` : '未知'}`);
  } else if (usage.cost_usd !== null) {
    details.push(`费用 ${formatUsd(usage.cost_usd)}`);
  } else if (usage.session_cost_usd != null) {
    details.push(`原生会话累计 ${formatUsd(usage.session_cost_usd)}`);
  }

  return { primary, details };
}

function StatusIcon({ state }: { state: TurnView['state'] }) {
  if (state === 'running') return <LoaderCircle size={14} className="turn-info-row-icon turn-info-spin" aria-hidden="true"/>;
  if (state === 'completed') return <CircleCheck size={14} className="turn-info-row-icon" aria-hidden="true"/>;
  if (state === 'failed') return <CircleAlert size={14} className="turn-info-row-icon" aria-hidden="true"/>;
  if (state === 'interrupted') return <PauseCircle size={14} className="turn-info-row-icon" aria-hidden="true"/>;
  if (state === 'planned' || state === 'writing' || state === 'accepted') return <Clock size={14} className="turn-info-row-icon" aria-hidden="true"/>;
  return <Activity size={14} className="turn-info-row-icon" aria-hidden="true"/>;
}

function FrozenRatesDetails({ price, instances }: { price: FrozenUsagePrice; instances: AgentInstance[] }) {
  const matchedInstance = instances.find(item => item.instance_id === price.key.instance_id);
  return (
    <details className="turn-info-price-details">
      <summary>冻结单价 · v{price.pricing_version}</summary>
      <div className="turn-info-price-body">
        <div className="turn-info-price-meta">
          <span title={price.key.instance_id}>{matchedInstance?.label ?? price.key.instance_id}</span>
          <span>{price.key.channel_id === null ? '本机来源' : `渠道 ${price.key.channel_id}`}</span>
        </div>
        <dl className="turn-info-price-rates" aria-label="已登记单价（USD / 百万 tokens）">
          {PRICE_FIELDS.map(field => (
            <div key={field.key}>
              <dt>{field.label}</dt>
              <dd>${price.prices[field.key]}</dd>
            </div>
          ))}
        </dl>
      </div>
    </details>
  );
}

export default function TurnInfoCard({
  turn,
  instances,
  turnIndex,
  totalTurns,
  onPrevTurn,
  onNextTurn,
  onClose,
}: TurnInfoCardProps) {
  const running = turn.state === 'running';
  const now = useNow(running);
  const [copiedModel, setCopiedModel] = useState(false);
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const snapshotPanelId = useId();
  const snapshotTriggerRef = useRef<HTMLButtonElement>(null);
  const copyTimerRef = useRef<number | undefined>(undefined);

  // Reset copy feedback, timer, and open context snapshot when switching inspected turns or unmounting.
  useEffect(() => {
    window.clearTimeout(copyTimerRef.current);
    copyTimerRef.current = undefined;
    setCopiedModel(false);
    setInspectorOpen(false);
    return () => {
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = undefined;
    };
  }, [turn.id]);

  // Close cleanly on Escape without stealing focus from modal dialogs or IME inputs.
  // The nested context snapshot collapses first; the sheet closes on the next Escape.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (target && (target.matches('input, textarea, select') || target.isContentEditable)) return;
      const openModal = document.querySelector('[role="dialog"][aria-modal="true"], dialog[open]');
      if (openModal && !openModal.closest('[hidden], [inert]')) return;
      event.preventDefault();
      if (inspectorOpen) {
        event.stopPropagation();
        setInspectorOpen(false);
        snapshotTriggerRef.current?.focus({ preventScroll: true });
        return;
      }
      const card = document.getElementById('turn-info-card');
      const focusInsideCard = Boolean(card && card.contains(document.activeElement));
      if (focusInsideCard) {
        const toggle = document.querySelector<HTMLElement>('.transcript-turn[data-inspected="true"] .turn-details-toggle');
        toggle?.focus({ preventScroll: true });
      }
      onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose, inspectorOpen]);

  const handleCopyModel = useCallback(() => {
    const model = turn.observed_model;
    if (!model || typeof navigator === 'undefined' || !navigator.clipboard) return;
    void navigator.clipboard.writeText(model).then(
      () => {
        window.clearTimeout(copyTimerRef.current);
        setCopiedModel(true);
        copyTimerRef.current = window.setTimeout(() => {
          copyTimerRef.current = undefined;
          setCopiedModel(false);
        }, 1600);
      },
      () => undefined,
    );
  }, [turn.observed_model]);

  const instance = instances.find(item => item.instance_id === turn.instance_id);
  const roleLabel = turn.role === 'coordinator' ? '主控' : '执行者';
  const displayName = instance?.label ?? roleLabel;
  const runtimeName = instance
    ? instanceRuntimeLabel(instance)
    : turn.cost_reservation?.runtime
      ? runtimeLabel(turn.cost_reservation.runtime)
      : null;
  const avatarRuntime = instance?.runtime ?? turn.cost_reservation?.runtime ?? undefined;

  const state = turnLabel(turn.state);
  const elapsed = running && turn.started_at_ms !== null
    ? formatDuration(Math.max(0, now - turn.started_at_ms))
    : isTerminalTurn(turn.state) && turn.started_at_ms !== null && turn.ended_at_ms !== null
      ? formatDuration(Math.max(0, turn.ended_at_ms - turn.started_at_ms))
      : null;

  const reservation = turn.cost_reservation ?? null;
  const frozenPrice = turn.usage?.price_ref ?? reservation?.price_ref ?? null;
  const hasBudgetSection = Boolean(reservation || frozenPrice);
  const hasNativeSnapshot = Boolean(turn.usage || turn.context);
  const turnContextPercent = turn.context ? contextPercent(turn.context) : null;
  const snapshotLabel = [
    displayName,
    turn.revision !== null ? `r${turn.revision}` : null,
    typeof turnIndex === 'number' ? `第 ${turnIndex + 1} 轮` : '本轮',
  ].filter((part): part is string => Boolean(part)).join(' · ');
  const showUsageRow = Boolean(turn.usage) || isTerminalTurn(turn.state);
  const usageSummary = turn.usage ? usageCompactSummary(turn.usage) : null;
  const fullUsageTitle = usageText(turn.usage);
  const fullEffortTitle = turnEffortText(turn);
  const showPager = typeof totalTurns === 'number' && totalTurns > 1 && typeof turnIndex === 'number' && turnIndex >= 0;

  return (
    <>
      <div className="turn-info-scrim" aria-hidden="true" onClick={onClose}/>
      <aside id="turn-info-card" className="turn-info-card" aria-label="本轮详情">
        <header className="turn-info-header">
          <div className="turn-info-identity">
            <AgentAvatar runtime={avatarRuntime} className="turn-info-avatar"/>
            <div className="turn-info-title-group">
              <div className="turn-info-title-row">
                <strong className="turn-info-name" title={displayName}>{displayName}</strong>
                <span className="turn-info-role-badge">{roleLabel}</span>
                {turn.revision !== null && <span className="turn-info-rev-badge">r{turn.revision}</span>}
              </div>
              {runtimeName && <span className="turn-info-subtitle" title={runtimeName}>{runtimeName}</span>}
            </div>
          </div>

          <div className="turn-info-header-actions">
            {showPager && (
              <div className="turn-info-nav-group" role="group" aria-label="切换查看轮次">
                <button
                  type="button"
                  className="turn-info-icon-btn"
                  aria-label="上一轮"
                  title="上一轮"
                  disabled={!onPrevTurn}
                  onClick={onPrevTurn}
                >
                  <ChevronLeft size={14} aria-hidden="true"/>
                </button>
                <span className="turn-info-pager" aria-label={`第 ${turnIndex + 1} 轮，共 ${totalTurns} 轮`}>
                  {turnIndex + 1}/{totalTurns}
                </span>
                <button
                  type="button"
                  className="turn-info-icon-btn"
                  aria-label="下一轮"
                  title="下一轮"
                  disabled={!onNextTurn}
                  onClick={onNextTurn}
                >
                  <ChevronRight size={14} aria-hidden="true"/>
                </button>
              </div>
            )}
            <button
              type="button"
              className="turn-info-icon-btn turn-info-close"
              aria-label="关闭本轮详情"
              title="关闭（Esc）"
              onClick={onClose}
            >
              <X size={14} aria-hidden="true"/>
            </button>
          </div>
        </header>

        <section className="turn-info-section" aria-label="执行信息">
          <div className="turn-info-row">
            <StatusIcon state={turn.state}/>
            <span className="turn-info-label">状态</span>
            <span className="turn-info-value turn-info-status-value" data-tone={state.tone}>
              <span className="turn-info-status-dot" aria-hidden="true"/>
              <span>{state.label}</span>
              {elapsed && (
                <span className="turn-info-elapsed">
                  {elapsed}
                </span>
              )}
            </span>
          </div>

          <div className="turn-info-row">
            <Cpu size={14} className="turn-info-row-icon" aria-hidden="true"/>
            <span className="turn-info-label">Agent</span>
            <span
              className={`turn-info-value${runtimeName ? '' : ' is-muted'}`}
              title={runtimeName ?? undefined}
            >
              {runtimeName ?? '未记录'}
            </span>
          </div>

          <div className="turn-info-row">
            <Sparkles size={14} className="turn-info-row-icon" aria-hidden="true"/>
            <span className="turn-info-label">模型</span>
            <span className="turn-info-value turn-info-model-wrap">
              {turn.observed_model ? (
                <>
                  <code className="turn-info-mono-value" title={turn.observed_model}>
                    {turn.observed_model}
                  </code>
                  <button
                    type="button"
                    className={`turn-info-copy-btn${copiedModel ? ' is-copied' : ''}`}
                    aria-label={copiedModel ? '已复制模型名称' : '复制模型名称'}
                    title={copiedModel ? '已复制' : '复制模型名称'}
                    onClick={handleCopyModel}
                  >
                    {copiedModel ? <Check size={12} aria-hidden="true"/> : <Copy size={12} aria-hidden="true"/>}
                  </button>
                </>
              ) : (
                <span className="turn-info-muted-val" title="该轮模型未记录">未记录</span>
              )}
            </span>
          </div>

          <div className="turn-info-row" title={fullEffortTitle}>
            <Gauge size={14} className="turn-info-row-icon" aria-hidden="true"/>
            <span className="turn-info-label">思考深度</span>
            <span className="turn-info-value turn-info-effort-wrap">
              {turn.observed_effort ? (
                <>
                  <code className="turn-info-token">{canonicalEffortToken(turn.observed_effort) ?? turn.observed_effort}</code>
                  <span className="turn-info-hint-pill">原生</span>
                </>
              ) : turn.requested_effort ? (
                <>
                  <code className="turn-info-token">{canonicalEffortToken(turn.requested_effort) ?? turn.requested_effort}</code>
                  <span className="turn-info-hint-pill">请求</span>
                </>
              ) : (
                <span className="turn-info-muted-val">未记录</span>
              )}
            </span>
          </div>
          {turn.observed_effort && turn.requested_effort && turn.requested_effort !== turn.observed_effort && (
            <div className="turn-info-subline">
              请求 {canonicalEffortToken(turn.requested_effort) ?? turn.requested_effort} · 实际 {canonicalEffortToken(turn.observed_effort) ?? turn.observed_effort}
            </div>
          )}

          {showUsageRow && (
            <>
              <div className="turn-info-row" title={fullUsageTitle}>
                <Coins size={14} className="turn-info-row-icon" aria-hidden="true"/>
                <span className="turn-info-label">用量</span>
                <span className={`turn-info-value${usageSummary ? ' turn-info-tabular' : ' is-muted'}`}>
                  {usageSummary ? usageSummary.primary : '用量未知'}
                </span>
              </div>
              {usageSummary && usageSummary.details.length > 0 && (
                <div className="turn-info-subline" title={fullUsageTitle}>
                  {usageSummary.details.join(' · ')}
                </div>
              )}
            </>
          )}

          {hasNativeSnapshot && (
            <>
              <div className="turn-info-row turn-info-snapshot-row">
                <Layers size={14} className="turn-info-row-icon" aria-hidden="true"/>
                <span className="turn-info-label">上下文</span>
                <span className="turn-info-value turn-info-snapshot-value">
                  {turnContextPercent !== null && (
                    <span className="turn-info-snapshot-pct">{turnContextPercent}%</span>
                  )}
                  <button
                    ref={snapshotTriggerRef}
                    type="button"
                    className="turn-info-snapshot-btn"
                    aria-expanded={inspectorOpen}
                    aria-controls={inspectorOpen ? snapshotPanelId : undefined}
                    onClick={() => setInspectorOpen(open => !open)}
                  >
                    上下文快照
                  </button>
                </span>
              </div>
              {inspectorOpen && (
                <div id={snapshotPanelId} className="turn-info-snapshot-slot">
                  <ContextInspectorCard
                    key={turn.id}
                    open={inspectorOpen}
                    context={turn.context ?? null}
                    usage={turn.usage}
                    sessionLabel={snapshotLabel}
                    onClose={() => {
                      setInspectorOpen(false);
                      snapshotTriggerRef.current?.focus({ preventScroll: true });
                    }}
                  />
                </div>
              )}
            </>
          )}

          {turn.header_capture?.gaps.length ? (
            <div className="turn-info-capture-wrap">
              <NativeHeaderCaptureNotice value={turn.header_capture}/>
            </div>
          ) : null}
        </section>

        {hasBudgetSection && (
          <section className="turn-info-section" aria-label="预算与预留">
            <h3 className="turn-info-section-title">预算与预留</h3>
            {reservation && (
              <>
                <div className="turn-info-row">
                  <Wallet size={14} className="turn-info-row-icon" aria-hidden="true"/>
                  <span className="turn-info-label">登记预留</span>
                  <span className="turn-info-value turn-info-mono-value" title={`${reservation.amount_usd} USD`}>
                    ${reservation.amount_usd}
                  </span>
                </div>

                <div className="turn-info-row">
                  <ShieldCheck size={14} className="turn-info-row-icon" aria-hidden="true"/>
                  <span className="turn-info-label">预留状态</span>
                  <span className="turn-info-value turn-info-reservation-state" data-state={reservation.state}>
                    {RESERVATION_STATE_LABEL[reservation.state]}
                  </span>
                </div>

                <div className="turn-info-row">
                  <Tag size={14} className="turn-info-row-icon" aria-hidden="true"/>
                  <span className="turn-info-label">规则版本</span>
                  <span className="turn-info-value turn-info-mono-value">v{reservation.pricing_version}</span>
                </div>

                {reservation.rule_ref && (
                  <div className="turn-info-subline">
                    派工规则 <code>{reservation.rule_ref.rule_id}</code> · v{reservation.rule_ref.version}
                  </div>
                )}

                {reservation.settlement_source && (
                  <div className="turn-info-subline">
                    结算依据：{COST_SOURCE_LABEL[reservation.settlement_source]}
                  </div>
                )}

                {reservation.release_reason && (
                  <div className="turn-info-subline">
                    释放依据：{RELEASE_REASON_LABEL[reservation.release_reason]}
                  </div>
                )}

                {reservation.model_mismatch && (
                  <p className="turn-info-warning" role="status">
                    原生会话报告模型与冻结单价不一致，请核对记录。
                  </p>
                )}
              </>
            )}

            {frozenPrice && <FrozenRatesDetails price={frozenPrice} instances={instances}/>}
          </section>
        )}
      </aside>
    </>
  );
}
