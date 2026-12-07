import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
} from 'react';
import { Gauge, RotateCcw, X } from 'lucide-react';
import type { ApiClient } from '../api';
import AgentAvatar from '../chat/AgentAvatar';
import { useLabActivity } from '../labActivity';
import {
  describeQuotaSource,
  extractWindowUsedPercent,
  formatQuotaBucketTitle,
  formatQuotaDuration,
  formatQuotaLocalTimestamp,
  formatQuotaPercent,
  formatQuotaResetLabel,
  formatQuotaStatusLabel,
  quotaPercent,
  resolveQuotaWarnTier,
  type NativeQuotaWarnTier,
} from './quotaFacts';
import type {
  NativeQuotaAttempt,
  NativeQuotaBucket,
  NativeQuotaSource,
  NativeQuotaStatus,
  NativeQuotaView,
  NativeQuotaWindow,
} from './quotaTypes';

export {
  extractWindowUsedPercent,
  formatQuotaPercent,
  formatQuotaResetLabel,
  quotaPercent,
  resolveQuotaWarnTier,
  type NativeQuotaWarnTier,
};

export type NativeQuotaRingPlacement = 'sidebar' | 'inline';
export type NativeQuotaSlot = 'primary' | 'secondary' | 'overage';

export type NativeQuotaRingApi = Partial<Pick<ApiClient, 'coordinatorNativeQuota'>> & {
  conversationId?: string;
  forConversation?: (
    projectId: string,
    conversationId: string,
  ) => ApiClient | NativeQuotaRingApi;
};

export interface NativeQuotaRingProps {
  api?: ApiClient | NativeQuotaRingApi | null;
  projectId?: string | null;
  conversationId?: string | null;
  connected: boolean;
  visible?: boolean;
  refreshKey?: string | number | null;
  placement?: NativeQuotaRingPlacement;
}

export interface NativeQuotaEntry {
  key: string;
  bucketKey: string;
  bucketLabel: string;
  slot: NativeQuotaSlot;
  label: string;
  usedPercent: number | null;
  status: NativeQuotaStatus | null;
  warnTier?: NativeQuotaWarnTier;
  resetAtMs: number | null;
  observedAtMs: number | null;
  retiredAtMs: number | null;
  durationMinutes: number | null;
  overageInUse: boolean | null;
}

export interface NativeQuotaSummary {
  attemptId: string;
  source: NativeQuotaSource;
  sourceLabel: string;
  runtime: 'claude' | 'codex' | null;
  planType: string | null;
  incomplete: boolean;
  observationCurrent: boolean;
  headline: NativeQuotaEntry & { usedPercent: number };
  entries: NativeQuotaEntry[];
  observedAtMs: number | null;
}

const SLOT_RANK: Record<NativeQuotaSlot, number> = {
  primary: 3,
  secondary: 2,
  overage: 1,
};

function buildEntryLabel(
  bucket: NativeQuotaBucket,
  source: NativeQuotaSource,
  slot: NativeQuotaSlot,
  window: NativeQuotaWindow,
  bucketCount: number,
): string {
  const title = formatQuotaBucketTitle(bucket, source, '额度窗口');
  const duration = formatQuotaDuration(window.duration_minutes);

  if (source === 'claude_rate_limit_event') {
    if (slot === 'overage') {
      return bucket.bucket_id === 'overage' ? '额外用量' : `${title} · 额外用量`;
    }
    if (slot === 'secondary') {
      return `${title} · 次窗口`;
    }
    return title;
  }

  const slotName = slot === 'primary' ? '主窗口' : slot === 'secondary' ? '次窗口' : '额外用量';
  const showBucketPrefix = bucketCount > 1 || Boolean(bucket.limit_name);
  const base = showBucketPrefix && title !== slotName ? `${title} · ${slotName}` : slotName;
  return duration && !base.includes(duration) ? `${base} · ${duration}` : base;
}

function hasReportedWindowFact(window: NativeQuotaWindow, usedPercent: number | null): boolean {
  return (
    usedPercent !== null ||
    window.status !== null ||
    (window.reset_at_ms !== null && Number.isFinite(window.reset_at_ms))
  );
}

function extractEntries(attempt: NativeQuotaAttempt): NativeQuotaEntry[] {
  const evidence = attempt.evidence;
  if (!evidence || !Array.isArray(evidence.buckets) || evidence.buckets.length === 0) {
    return [];
  }
  const entries: NativeQuotaEntry[] = [];
  const bucketCount = evidence.buckets.length;

  for (const bucket of evidence.buckets) {
    const title = formatQuotaBucketTitle(bucket, evidence.source, '额度窗口');
    const candidates: Array<{
      slot: NativeQuotaSlot;
      window: NativeQuotaWindow | null;
      overageInUse: boolean | null;
    }> = [
      { slot: 'primary', window: bucket.primary, overageInUse: null },
      { slot: 'secondary', window: bucket.secondary, overageInUse: null },
      {
        slot: 'overage',
        window: bucket.overage ? bucket.overage.window : null,
        overageInUse: bucket.overage ? bucket.overage.in_use : null,
      },
    ];

    for (const candidate of candidates) {
      if (!candidate.window) continue;
      const usedPercent = extractWindowUsedPercent(candidate.window);
      if (!hasReportedWindowFact(candidate.window, usedPercent)) continue;

      entries.push({
        key: `${bucket.bucket_key}:${candidate.slot}`,
        bucketKey: bucket.bucket_key,
        bucketLabel: title,
        slot: candidate.slot,
        label: buildEntryLabel(
          bucket,
          evidence.source,
          candidate.slot,
          candidate.window,
          bucketCount,
        ),
        usedPercent,
        status: candidate.window.status,
        warnTier: resolveQuotaWarnTier(usedPercent, candidate.window.status),
        resetAtMs: candidate.window.reset_at_ms,
        observedAtMs: candidate.window.observed_at_ms ?? bucket.observed_at_ms,
        retiredAtMs: candidate.window.reset_retired_at_ms ?? null,
        durationMinutes: candidate.window.duration_minutes,
        overageInUse: candidate.overageInUse,
      });
    }
  }

  return entries;
}

function severityScore(status: NativeQuotaStatus | null): number {
  if (status === 'rejected') return 2;
  if (status === 'allowed_warning') return 1;
  return 0;
}

function compareHeadlineCandidates(
  left: NativeQuotaEntry & { usedPercent: number },
  right: NativeQuotaEntry & { usedPercent: number },
): number {
  const severityDiff = severityScore(left.status) - severityScore(right.status);
  if (severityDiff !== 0) return severityDiff;

  const leftNonOverage = left.slot !== 'overage' ? 1 : 0;
  const rightNonOverage = right.slot !== 'overage' ? 1 : 0;
  if (leftNonOverage !== rightNonOverage) {
    // Prefer primary/secondary windows over an inactive overage bucket at the same severity.
    const leftPriority = leftNonOverage || left.overageInUse === true ? 1 : 0;
    const rightPriority = rightNonOverage || right.overageInUse === true ? 1 : 0;
    if (leftPriority !== rightPriority) return leftPriority - rightPriority;
  }

  if (left.usedPercent !== right.usedPercent) {
    return left.usedPercent - right.usedPercent;
  }

  return SLOT_RANK[left.slot] - SLOT_RANK[right.slot];
}

function latestObservedMs(entries: NativeQuotaEntry[], buckets: NativeQuotaBucket[]): number | null {
  let latest: number | null = null;
  for (const entry of entries) {
    if (typeof entry.observedAtMs === 'number' && Number.isFinite(entry.observedAtMs)) {
      latest = latest === null ? entry.observedAtMs : Math.max(latest, entry.observedAtMs);
    }
  }
  for (const bucket of buckets) {
    if (typeof bucket.observed_at_ms === 'number' && Number.isFinite(bucket.observed_at_ms)) {
      latest = latest === null ? bucket.observed_at_ms : Math.max(latest, bucket.observed_at_ms);
    }
  }
  return latest;
}

/** Selects the most relevant natively reported quota attempt and headline window, or null when absent. */
export function selectQuotaSummary(view: NativeQuotaView | null | undefined): NativeQuotaSummary | null {
  if (!view || view.coverage !== 'reported_only' || !Array.isArray(view.attempts)) {
    return null;
  }

  const candidates: Array<{
    attempt: NativeQuotaAttempt;
    entries: NativeQuotaEntry[];
    scored: Array<NativeQuotaEntry & { usedPercent: number }>;
    observedAtMs: number | null;
  }> = [];

  for (const attempt of view.attempts) {
    if (!attempt.evidence) continue;
    const entries = extractEntries(attempt);
    const scored = entries.filter(
      (entry): entry is NativeQuotaEntry & { usedPercent: number } => entry.usedPercent !== null,
    );
    if (scored.length === 0) continue;
    candidates.push({
      attempt,
      entries,
      scored,
      observedAtMs: latestObservedMs(entries, attempt.evidence.buckets),
    });
  }

  if (candidates.length === 0) return null;

  const currentCandidates = candidates.filter(item => item.attempt.observation_current);
  const pool = currentCandidates.length > 0 ? currentCandidates : candidates;

  let chosen = pool[pool.length - 1];
  for (let index = pool.length - 2; index >= 0; index -= 1) {
    const candidate = pool[index];
    if ((candidate.observedAtMs ?? -1) > (chosen.observedAtMs ?? -1)) {
      chosen = candidate;
    }
  }

  let headline = chosen.scored[0];
  for (let index = 1; index < chosen.scored.length; index += 1) {
    if (compareHeadlineCandidates(chosen.scored[index], headline) > 0) {
      headline = chosen.scored[index];
    }
  }

  const evidence = chosen.attempt.evidence!;
  const presentation = describeQuotaSource(evidence.source);
  const planType =
    evidence.buckets.find(bucket => Boolean(bucket.plan_type?.trim()))?.plan_type?.trim() ?? null;

  return {
    attemptId: chosen.attempt.attempt_id,
    source: evidence.source,
    sourceLabel: presentation.label,
    runtime: presentation.runtime,
    planType,
    incomplete: Boolean(evidence.incomplete),
    observationCurrent: Boolean(chosen.attempt.observation_current),
    headline,
    entries: chosen.entries,
    observedAtMs: chosen.observedAtMs,
  };
}

/**
 * Minimal circular SVG native quota ring with hover/focus/click-pinned breakdown popover.
 * Consumes ONLY natively reported quota facts (`coverage: 'reported_only'`), renders `null`
 * whenever no reported percentage exists, and never polls the service on an interval. While the
 * popover is open a local 30s tick advances the reset countdowns only; the quota itself is read once
 * per mount/`refreshKey`, and the footer states when the evidence was actually observed.
 */
export function NativeQuotaRing({
  api = null,
  projectId = null,
  conversationId = null,
  connected,
  visible = true,
  refreshKey = null,
  placement = 'sidebar',
}: NativeQuotaRingProps) {
  const active = useLabActivity();
  const trimmedProjectId = projectId?.trim() ?? '';
  const trimmedConversationId = conversationId?.trim() || null;

  const scopedApi = useMemo<ApiClient | NativeQuotaRingApi | null>(() => {
    if (!api || !trimmedProjectId || !trimmedConversationId) return api;
    if (trimmedConversationId === 'default' && !api.conversationId) return api;
    if (api.conversationId === trimmedConversationId) return api;
    if (typeof api.forConversation === 'function') {
      return api.forConversation(trimmedProjectId, trimmedConversationId);
    }
    return api;
  }, [api, trimmedProjectId, trimmedConversationId]);

  const expectedConversationId = trimmedConversationId ?? scopedApi?.conversationId ?? 'default';
  const bindingKey = `${trimmedProjectId}\0${expectedConversationId}`;

  const [loaded, setLoaded] = useState<{
    key: string;
    api: ApiClient | NativeQuotaRingApi;
    value: NativeQuotaView;
  } | null>(null);
  const [hovered, setHovered] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());

  const popoverId = useId();
  const wrapRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const closeTimerRef = useRef<number | null>(null);
  const suppressFocusPreviewRef = useRef(false);

  const open = hovered || pinned;

  useEffect(() => () => {
    if (closeTimerRef.current !== null) window.clearTimeout(closeTimerRef.current);
  }, []);

  // Reset open state when project, conversation, connection, or visibility changes.
  useEffect(() => {
    setHovered(false);
    setPinned(false);
  }, [bindingKey, connected, visible]);

  // Quiet single fetch on mount / dependency change with AbortController (zero background polling).
  useEffect(() => {
    if (
      !active ||
      !connected ||
      !visible ||
      !trimmedProjectId ||
      !scopedApi ||
      typeof scopedApi.coordinatorNativeQuota !== 'function'
    ) {
      return;
    }

    let alive = true;
    const abort = new AbortController();

    void (async () => {
      try {
        const value = await scopedApi.coordinatorNativeQuota!(trimmedProjectId, abort.signal);
        if (!alive) return;
        if (
          !value ||
          value.coverage !== 'reported_only' ||
          value.project_id !== trimmedProjectId ||
          value.conversation_id !== expectedConversationId ||
          value.scope?.kind !== 'coordinator' ||
          !Array.isArray(value.attempts)
        ) {
          return;
        }
        setLoaded({ key: bindingKey, api: scopedApi, value });
        setNowMs(Date.now());
      } catch {
        // Optional native telemetry: swallow aborts and transient errors silently.
      }
    })();

    return () => {
      alive = false;
      abort.abort();
    };
  }, [scopedApi, trimmedProjectId, expectedConversationId, bindingKey, connected, visible, active, refreshKey]);

  const currentView =
    connected && visible && active && trimmedProjectId && loaded?.key === bindingKey && loaded.api === scopedApi
      ? loaded.value
      : null;

  const summary = useMemo(() => selectQuotaSummary(currentView), [currentView]);

  // Dismiss on outside pointerdown or Escape while open.
  useEffect(() => {
    if (!open || !summary) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (target && wrapRef.current?.contains(target)) return;
      setPinned(false);
      setHovered(false);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return;
      event.preventDefault();
      event.stopPropagation();
      suppressFocusPreviewRef.current = true;
      setPinned(false);
      setHovered(false);
      triggerRef.current?.focus({ preventScroll: true });
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open, summary]);

  // Local countdown only: an open breakdown advances `nowMs` every 30s while visible so the reset countdowns do not
  // freeze, with zero network traffic. Paused while hidden and cleared on close and unmount.
  useEffect(() => {
    if (!open) return;
    let timer: number | undefined;
    const clear = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const start = () => {
      clear();
      if (document.visibilityState === 'hidden' || document.hidden) return;
      timer = window.setInterval(() => {
        if (document.visibilityState !== 'hidden' && !document.hidden) {
          setNowMs(Date.now());
        }
      }, 30_000);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) {
        clear();
      } else {
        setNowMs(Date.now());
        start();
      }
    };
    start();
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      clear();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [open]);

  if (!summary) {
    return null;
  }

  function cancelCloseTimer() {
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  }

  function handleMouseEnter() {
    cancelCloseTimer();
    setNowMs(Date.now());
    setHovered(true);
  }

  function handleMouseLeave() {
    cancelCloseTimer();
    closeTimerRef.current = window.setTimeout(() => {
      closeTimerRef.current = null;
      setHovered(false);
    }, 140);
  }

  function handleFocus(event: FocusEvent<HTMLDivElement>) {
    if (suppressFocusPreviewRef.current) {
      suppressFocusPreviewRef.current = false;
      return;
    }
    const trigger = triggerRef.current;
    if (trigger && (event.target as EventTarget | null) === trigger && typeof trigger.matches === 'function') {
      try {
        if (trigger.matches(':focus-visible')) {
          cancelCloseTimer();
          setNowMs(Date.now());
          setHovered(true);
        }
      } catch {
        // Ignore environments without :focus-visible support.
      }
    }
  }

  function handleBlur(event: FocusEvent<HTMLDivElement>) {
    const next = event.relatedTarget as Node | null;
    if (next && wrapRef.current?.contains(next)) return;
    setHovered(false);
  }

  const headline = summary.headline;
  const clampedPercent = Math.max(0, Math.min(100, headline.usedPercent));
  const headlinePercentText = formatQuotaPercent(headline.usedPercent);
  const headlineReset = formatQuotaResetLabel(headline.resetAtMs, nowMs);
  const warnTier = headline.warnTier;
  const ringSize = placement === 'inline' ? 20 : 22;
  const observedLabel = formatQuotaLocalTimestamp(summary.observedAtMs);

  const triggerSummary = [
    `${summary.sourceLabel} 原生额度`,
    `${headline.label} 已用 ${headlinePercentText}`,
    headlineReset,
    summary.observationCurrent ? null : observedLabel ? `上次原生观测 ${observedLabel}` : '上次原生观测',
  ]
    .filter(Boolean)
    .join(' · ');

  return (
    <div
      ref={wrapRef}
      className="native-quota-ring-wrap"
      data-placement={placement}
      data-open={open ? 'true' : undefined}
      onMouseEnter={handleMouseEnter}
      onMouseLeave={handleMouseLeave}
      onFocus={handleFocus}
      onBlur={handleBlur}
    >
      <button
        ref={triggerRef}
        type="button"
        className="native-quota-ring-btn"
        data-placement={placement}
        data-warn={warnTier}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? popoverId : undefined}
        aria-label={triggerSummary}
        title={triggerSummary}
        onClick={() => {
          cancelCloseTimer();
          setNowMs(Date.now());
          setPinned(value => {
            const next = !value;
            if (!next) setHovered(false);
            return next;
          });
        }}
      >
        <span className="native-quota-ring-visual" aria-hidden="true">
          <svg
            className="native-quota-ring-svg"
            viewBox="0 0 24 24"
            width={ringSize}
            height={ringSize}
            aria-hidden="true"
            focusable="false"
          >
            <circle className="native-quota-ring-track" cx={12} cy={12} r={10} />
            <circle
              className="native-quota-ring-fill"
              data-empty={clampedPercent <= 0 ? 'true' : undefined}
              cx={12}
              cy={12}
              r={10}
              pathLength={100}
              strokeDasharray={`${clampedPercent} 100`}
            />
          </svg>
          <span className="native-quota-ring-center">
            {summary.runtime ? (
              <AgentAvatar runtime={summary.runtime} className="native-quota-ring-avatar" />
            ) : (
              <Gauge size={11} strokeWidth={1.75} aria-hidden="true" />
            )}
          </span>
        </span>
      </button>

      {open && (
        <div
          id={popoverId}
          className="native-quota-popover"
          data-placement={placement}
          data-mode={pinned ? 'pinned' : 'preview'}
          role={pinned ? 'dialog' : 'tooltip'}
          aria-modal={pinned ? 'false' : undefined}
          aria-label={`${summary.sourceLabel} 原生已报告额度明细`}
        >
          <header className="native-quota-popover-head">
            <div className="native-quota-popover-title">
              {summary.runtime ? (
                <AgentAvatar runtime={summary.runtime} className="native-quota-source-avatar" />
              ) : (
                <Gauge size={14} strokeWidth={1.75} aria-hidden="true" />
              )}
              <span className="native-quota-source-name">{summary.sourceLabel}</span>
              {!summary.observationCurrent && (
                <span className="native-quota-stale-tag">上次报告</span>
              )}
            </div>
            <div className="native-quota-popover-head-right">
              {summary.planType && (
                <span className="native-quota-plan-badge">{summary.planType.toUpperCase()}</span>
              )}
              {pinned && (
                <button
                  type="button"
                  className="native-quota-popover-close"
                  aria-label="关闭原生额度明细"
                  onClick={() => {
                    suppressFocusPreviewRef.current = true;
                    setPinned(false);
                    setHovered(false);
                    triggerRef.current?.focus({ preventScroll: true });
                  }}
                >
                  <X size={13} strokeWidth={1.75} aria-hidden="true" />
                </button>
              )}
            </div>
          </header>

          <ul className="native-quota-list" aria-label="原生额度窗口列表">
            {summary.entries.map(entry => {
              const entryPct =
                entry.usedPercent !== null ? Math.max(0, Math.min(100, entry.usedPercent)) : null;
              const entryPctText =
                entry.usedPercent !== null ? formatQuotaPercent(entry.usedPercent) : '尚未报告';
              const entryReset = formatQuotaResetLabel(entry.resetAtMs, nowMs);
              const resetTitle = formatQuotaLocalTimestamp(entry.resetAtMs) ?? undefined;

              return (
                <li
                  key={entry.key}
                  className="native-quota-row"
                  data-slot={entry.slot}
                  data-warn={entry.warnTier}
                >
                  <div className="native-quota-row-main">
                    <span className="native-quota-row-label" title={entry.label}>
                      {entry.label}
                    </span>
                    <div className="native-quota-row-meter-col">
                      {entryPct !== null && (
                        <svg
                          className="native-quota-bar-svg"
                          viewBox="0 0 100 4"
                          preserveAspectRatio="none"
                          width="100%"
                          height={4}
                          role="meter"
                          aria-label={`${entry.label}已用比例`}
                          aria-valuemin={0}
                          aria-valuemax={100}
                          aria-valuenow={entryPct}
                          aria-valuetext={entryPctText}
                          focusable="false"
                        >
                          <rect
                            className="native-quota-bar-track"
                            x={0}
                            y={0}
                            width={100}
                            height={4}
                            rx={2}
                          />
                          {entryPct > 0 && (
                            <rect
                              className="native-quota-bar-fill"
                              x={0}
                              y={0}
                              width={entryPct}
                              height={4}
                              rx={2}
                            />
                          )}
                        </svg>
                      )}
                    </div>
                    <span className="native-quota-row-pct">{entryPctText}</span>
                  </div>

                  <div className="native-quota-row-meta">
                    <span className="native-quota-row-status-group">
                      {entry.status && (
                        <span className="native-quota-status-pill" data-status={entry.status}>
                          {formatQuotaStatusLabel(entry.status, 'compact')}
                        </span>
                      )}
                      {entry.overageInUse === true && (
                        <span className="native-quota-overage-note">使用中</span>
                      )}
                    </span>
                    <span className="native-quota-row-reset" title={resetTitle}>
                      {entryReset ? (
                        <>
                          <RotateCcw size={11} strokeWidth={1.75} aria-hidden="true" />
                          <span>{entryReset}</span>
                        </>
                      ) : (
                        <span>重置时间未报告</span>
                      )}
                    </span>
                  </div>
                </li>
              );
            })}
          </ul>

          {summary.incomplete && (
            <p className="native-quota-incomplete-note">
              部分原生额度字段未能完整取得，仅展示已报告事实。
            </p>
          )}

          <footer className="native-quota-popover-foot">
            <span>{observedLabel ? `原生观测于 ${observedLabel}` : '原生观测时间未报告'}</span>
            <span>仅显示原生已报告额度事实</span>
          </footer>
        </div>
      )}
    </div>
  );
}

export default NativeQuotaRing;
