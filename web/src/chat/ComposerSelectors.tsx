import { useEffect, useId, useMemo, useRef, useState, type FocusEvent, type KeyboardEvent } from 'react';
import { ChevronDown, ChevronRight, Gauge, Info, Workflow, X } from 'lucide-react';
import type { AgentInstance } from './types';
import { instanceRuntimeLabel } from './labels';
import AgentAvatar from './AgentAvatar';
import ModelBrandIcon from './ModelBrandIcon';
import { effectiveInstanceModel, modelDefault, modelTerm } from './runtimeModel';
import { shortModelName } from './modelPreferences';
import type { ContextReading, TurnUsage } from './feed/types';
import { compactTokens, contextLabel, contextTitle } from './contextUsage';
import ContextInspectorCard from './ContextInspectorCard';
import { EffortGlyph, FastBolt } from './EffortGlyph';
import { effortVisualTier, formatEffortDisplay, shortEffortCaption } from './effortHelpers';
import type { NativeModelControls } from './nativeModels';
import {
  effectiveFastMode,
  effectiveServiceTier,
  effectiveUltracode,
  serviceTierDisplayLabel,
  serviceTierSpeedKind,
} from './runtimeControls';
import ThinkingEffortSlider, { type ThinkingEffortOption } from './ThinkingEffortSlider';

export { shortEffortCaption };
export type { ThinkingEffortOption };

export type ReadyRuntimeOption = {
  runtime: string;
  label: string;
  installed: boolean;
  experimental?: boolean;
};

/** Offline heuristic token estimate for CJK + Latin text (explicitly labeled as heuristic, never native billing). */
export function estimateTokensOffline(text: string): { tokens: number; chars: number; cjkChars: number } {
  if (!text) return { tokens: 0, chars: 0, cjkChars: 0 };
  const chars = [...text].length;
  const cjkMatches = text.match(/[\u3000-\u303F\u3400-\u4DBF\u4E00-\u9FFF\uF900-\uFAFF\uFF00-\uFFEF]/g);
  const cjkChars = cjkMatches ? cjkMatches.length : 0;
  const otherChars = Math.max(0, chars - cjkChars);
  const raw = cjkChars * 0.68 + otherChars / 3.8;
  return { tokens: chars > 0 ? Math.max(1, Math.ceil(raw)) : 0, chars, cjkChars };
}

function formatCount(value: number | null | undefined): string {
  return typeof value === 'number' && Number.isFinite(value) ? value.toLocaleString('en-US') : '—';
}

function formatRingPercent(pct: number): string {
  if (pct > 0 && pct < 10) return `${pct.toFixed(1)}%`;
  return `${Math.round(pct)}%`;
}

function computeCacheHitRatio(usage: TurnUsage | null | undefined): { ratio: number | null; note: string | null } {
  if (!usage) return { ratio: null, note: null };
  const cacheRead = usage.metering?.cache_read_tokens ?? null;
  const input = usage.input_tokens;
  if (cacheRead === null || input === null) return { ratio: null, note: null };
  if (usage.input_includes_cache === null) {
    return { ratio: null, note: '未报告' };
  }
  const denom = usage.input_includes_cache ? Math.max(input, cacheRead) : input + cacheRead;
  if (denom <= 0) return { ratio: 0, note: null };
  return { ratio: Math.min(100, Math.round((cacheRead / denom) * 100)), note: null };
}

export type ComposerContextIndicatorProps = {
  context?: ContextReading | null;
  usage?: TurnUsage | null;
  sessionLabel?: string | null;
  showIdle?: boolean;
};

/**
 * Circular SVG context progress ring with hover/focus breakdown preview and click-to-pin
 * dialog revealing the offline heuristic token estimator and read-only frozen context snapshot.
 */
export function ComposerContextIndicator({ context, usage, sessionLabel }: ComposerContextIndicatorProps) {
  const [hovered, setHovered] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const [sampleText, setSampleText] = useState('');
  const popoverId = useId();
  const wrapRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const snapshotBtnRef = useRef<HTMLButtonElement>(null);
  const closeTimerRef = useRef<number | null>(null);
  const suppressFocusPreviewRef = useRef(false);

  const open = hovered || pinned;
  const hasReading = Boolean(context && context.used_tokens !== null);

  // A conversation that loses its native reading must not keep pinned/hover/snapshot state armed
  // for whichever reading arrives next.
  useEffect(() => {
    if (hasReading) return;
    setPinned(false);
    setHovered(false);
    setInspectorOpen(false);
  }, [hasReading]);

  const exactPct = context && context.used_tokens !== null && context.window_tokens
    ? (context.used_tokens / context.window_tokens) * 100
    : null;
  const clampedPercent = exactPct !== null ? Math.max(0, Math.min(100, exactPct)) : 0;
  const warnTier: 'mid' | 'high' | undefined = exactPct !== null
    ? (exactPct >= 90 ? 'high' : exactPct >= 75 ? 'mid' : undefined)
    : undefined;
  const headroom = context && context.used_tokens !== null && context.window_tokens
    ? Math.max(0, context.window_tokens - context.used_tokens)
    : null;

  const cacheHit = useMemo(() => computeCacheHitRatio(usage), [usage]);
  const estimate = useMemo(() => estimateTokensOffline(sampleText), [sampleText]);
  const reasoningTokens = (usage?.metering as { reasoning_tokens?: number | null } | undefined)?.reasoning_tokens ?? null;

  useEffect(() => () => {
    if (closeTimerRef.current !== null) window.clearTimeout(closeTimerRef.current);
  }, []);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!pinned) return;
      const target = event.target as Node | null;
      if (
        (target && wrapRef.current?.contains(target))
        || (wrapRef.current && typeof event.composedPath === 'function' && event.composedPath().includes(wrapRef.current))
      ) {
        return;
      }
      setInspectorOpen(false);
      setPinned(false);
      setHovered(false);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return;
      // A real modal owns Escape: never dismiss the context preview behind it.
      const modal = document.querySelector<HTMLElement>(
        '[role="dialog"][aria-modal="true"]:not([hidden]):not([inert]), dialog[open]',
      );
      if (modal && !modal.closest('[hidden], [inert]')) return;
      const focusInside = Boolean(wrapRef.current?.contains(document.activeElement));
      if (!pinned) {
        // Hover-only preview: dismiss it, but leave Escape to whatever has focus (composer autocomplete, IME).
        if (!focusInside) {
          setHovered(false);
          return;
        }
        event.preventDefault();
        event.stopPropagation();
        suppressFocusPreviewRef.current = true;
        setHovered(false);
        triggerRef.current?.focus({ preventScroll: true });
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      suppressFocusPreviewRef.current = true;
      setInspectorOpen(false);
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
  }, [open, pinned]);

  if (!context || context.used_tokens === null) {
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
          setHovered(true);
        }
      } catch {
        // Fallback when :focus-visible selector is unsupported.
      }
    }
  }

  function handleBlur(event: FocusEvent<HTMLDivElement>) {
    const next = event.relatedTarget as Node | null;
    if (next && wrapRef.current?.contains(next)) return;
    setHovered(false);
  }

  const ringPctText = exactPct !== null ? formatRingPercent(exactPct) : null;
  const estimateWindowPct = context?.window_tokens && estimate.tokens > 0
    ? ((estimate.tokens / context.window_tokens) * 100).toFixed(estimate.tokens / context.window_tokens < 0.01 ? 2 : 1)
    : null;
  const ariaLabel = contextLabel(context);

  return (
    <div
      ref={wrapRef}
      className="composer-context-wrap"
      onMouseEnter={handleMouseEnter}
      onMouseLeave={handleMouseLeave}
      onFocus={handleFocus}
      onBlur={handleBlur}
    >
      <button
        ref={triggerRef}
        type="button"
        className={`composer-context composer-context-ring-btn${warnTier === 'high' ? ' warn' : ''}`}
        data-warn={warnTier}
        aria-haspopup="dialog"
        aria-expanded={pinned}
        aria-controls={open ? popoverId : undefined}
        aria-label={ariaLabel}
        onClick={() => {
          cancelCloseTimer();
          setPinned(value => {
            const next = !value;
            if (!next) {
              setInspectorOpen(false);
              setHovered(false);
            }
            return next;
          });
        }}
      >
        {exactPct !== null ? (
          <>
            <svg className="context-ring-svg" viewBox="0 0 20 20" width={15} height={15} aria-hidden="true">
              <circle className="context-ring-track" cx={10} cy={10} r={7}/>
              <circle
                className="context-ring-fill"
                cx={10}
                cy={10}
                r={7}
                pathLength={100}
                strokeDasharray={`${clampedPercent} 100`}
              />
            </svg>
            <span>{ringPctText}</span>
          </>
        ) : (
          <>
            <Gauge size={12} aria-hidden="true"/>
            <span>{compactTokens(context.used_tokens).toUpperCase()}</span>
          </>
        )}
      </button>

      {open && (
        <div
          id={popoverId}
          className="composer-context-popover"
          data-mode={pinned ? 'pinned' : 'preview'}
          data-view={pinned && inspectorOpen ? 'snapshot' : 'overview'}
          role={pinned ? 'dialog' : 'tooltip'}
          aria-modal={pinned ? 'false' : undefined}
          aria-label={pinned ? '上下文与 Token 明细' : '上下文窗口预览'}
        >
          <header className="composer-context-popover-head">
            <span className="composer-context-popover-title">
              <Gauge size={12} aria-hidden="true"/>
              <span>上下文窗口</span>
            </span>
            {pinned ? (
              <div className="composer-context-popover-actions">
                <div className="composer-context-view-switch" role="group" aria-label="上下文视图">
                  <button
                    type="button"
                    className="composer-context-view-btn"
                    aria-pressed={!inspectorOpen}
                    onClick={() => setInspectorOpen(false)}
                  >
                    实时概览
                  </button>
                  <button
                    ref={snapshotBtnRef}
                    type="button"
                    className="composer-context-view-btn"
                    aria-pressed={inspectorOpen}
                    onClick={() => setInspectorOpen(true)}
                  >
                    冻结快照
                  </button>
                </div>
                <button
                  type="button"
                  className="composer-context-popover-close"
                  aria-label="关闭上下文明细"
                  onClick={() => {
                    suppressFocusPreviewRef.current = true;
                    setInspectorOpen(false);
                    setPinned(false);
                    setHovered(false);
                    triggerRef.current?.focus({ preventScroll: true });
                  }}
                >
                  <X size={14} aria-hidden="true"/>
                </button>
              </div>
            ) : ringPctText ? (
              <span className="composer-context-preview-pct">{ringPctText}</span>
            ) : null}
          </header>

          {pinned && inspectorOpen ? (
            <div className="composer-context-inspector-slot">
              <ContextInspectorCard
                open={inspectorOpen}
                context={context}
                usage={usage}
                sessionLabel={sessionLabel ?? '当前对话'}
                onClose={() => {
                  setInspectorOpen(false);
                  snapshotBtnRef.current?.focus({ preventScroll: true });
                }}
              />
            </div>
          ) : (
            <>
              <section className="composer-context-section" aria-label="上下文窗口占用">
                <div className="composer-context-bar-head">
                  <strong>
                    {context && context.used_tokens !== null
                      ? `${formatCount(context.used_tokens)} tokens`
                      : context
                        ? '压缩后待更新'
                        : '尚无原生读数'}
                  </strong>
                  <span>
                    {context?.window_tokens
                      ? `${ringPctText ?? '0%'} · 窗口 ${compactTokens(context.window_tokens)}`
                      : '未报告窗口上限'}
                  </span>
                </div>
                {context?.window_tokens ? (
                  <div
                    className="composer-context-bar-track"
                    data-warn={warnTier ?? (exactPct !== null && exactPct >= 90 ? 'true' : undefined)}
                  >
                    <svg
                      className="composer-context-svg"
                      viewBox="0 0 100 6"
                      preserveAspectRatio="none"
                      role="img"
                      aria-label={`上下文已用 ${ringPctText ?? '0%'}`}
                    >
                      <rect className="composer-context-svg-track" x={0} y={0} width={100} height={6} rx={3}/>
                      {clampedPercent > 0 && (
                        <rect className="composer-context-svg-fill" x={0} y={0} width={clampedPercent} height={6} rx={3}/>
                      )}
                    </svg>
                  </div>
                ) : null}
                <p className="composer-context-headroom">
                  {headroom !== null
                    ? `剩余约 ${formatCount(headroom)} tokens`
                    : context
                      ? contextTitle(context)
                      : '尚无原生读数'}
                </p>
              </section>

              <section className="composer-context-section" aria-label="最近一轮 Token 分项">
                <div className="composer-context-subhead">
                  <span>最近一轮原生分项</span>
                  {cacheHit.ratio !== null && (
                    <span className="composer-context-cache-pill">缓存命中 {cacheHit.ratio}%</span>
                  )}
                </div>
                <dl className="composer-context-grid">
                  <div><dt>输入</dt><dd>{formatCount(usage?.input_tokens)}</dd></div>
                  <div><dt>输出</dt><dd>{formatCount(usage?.output_tokens)}</dd></div>
                  <div><dt>缓存读取</dt><dd>{formatCount(usage?.metering?.cache_read_tokens)}</dd></div>
                  <div><dt>缓存写入</dt><dd>{formatCount(usage?.metering?.cache_write_tokens)}</dd></div>
                  <div><dt>推理</dt><dd>{formatCount(reasoningTokens)}</dd></div>
                  <div><dt>缓存命中率</dt><dd>{cacheHit.ratio !== null ? `${cacheHit.ratio}%` : cacheHit.note ?? '—'}</dd></div>
                </dl>
                {!usage && <p className="composer-context-note">尚无分项报告。</p>}
              </section>

              {pinned ? (
                <section className="composer-context-section composer-token-estimator" aria-label="离线 Token 估算器">
                  <div className="composer-context-subhead">
                    <label htmlFor={`${popoverId}-est`}>离线 Token 估算器</label>
                    <span className="composer-estimator-tag">粗估 · 非计费</span>
                  </div>
                  <textarea
                    id={`${popoverId}-est`}
                    rows={2}
                    value={sampleText}
                    placeholder="粘贴文本…"
                    onChange={event => setSampleText(event.target.value)}
                  />
                  <div className="composer-estimator-result">
                    <span>≈ <strong>{estimate.tokens.toLocaleString('en-US')}</strong> tokens</span>
                    <span>{estimate.chars.toLocaleString('en-US')} 字符{estimateWindowPct ? ` · 约占窗口 ${estimateWindowPct}%` : ''}</span>
                  </div>
                </section>
              ) : (
                <p className="composer-context-preview-cue">点击查看明细</p>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * Keys typed while an input method is composing belong to the IME: they must not choose, move or dismiss.
 * Returns true when the caller should ignore the event; Escape/Enter/arrows are kept away from the dialog listener.
 */
export function composingKey(event: KeyboardEvent<HTMLElement>, composing: boolean) {
  if (!composing && !event.nativeEvent.isComposing && event.keyCode !== 229) return false;
  if (event.key === 'Enter') event.preventDefault();
  if (['Enter', 'Escape', 'ArrowDown', 'ArrowUp'].includes(event.key)) event.stopPropagation();
  return true;
}

/** Options of a composer choice list; disabled options stay focusable so their reason is announced. */
export function choiceOptions(list: HTMLElement | null) {
  return Array.from(list?.querySelectorAll<HTMLElement>('[role="option"]') ?? []);
}

/** ↑ ↓ Home End move between options; ↑ on the first option returns to the search field. */
export function navigateChoices(event: KeyboardEvent<HTMLElement>, search: HTMLElement | null) {
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
  const options = choiceOptions(event.currentTarget);
  const index = options.indexOf(event.target as HTMLElement);
  if (index < 0) return;
  event.preventDefault();
  if (event.key === 'ArrowUp' && index === 0 && search) { search.focus(); return; }
  const next = event.key === 'Home' ? 0 : event.key === 'End' ? options.length - 1 : (index + (event.key === 'ArrowDown' ? 1 : options.length - 1)) % options.length;
  options[next].focus();
}

/** From the search field, ↓ enters at the selected option (or the first) and ↑ at the last one. */
export function enterChoices(event: KeyboardEvent<HTMLElement>, list: HTMLElement | null) {
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return false;
  const options = choiceOptions(list);
  if (!options.length) return false;
  event.preventDefault();
  const target = event.key === 'ArrowUp' ? options.at(-1) : options.find(option => option.getAttribute('aria-selected') === 'true') ?? options[0];
  target?.focus();
  return true;
}

export type ComposerSelectorsProps = {
  instance?: AgentInstance;
  disabled: boolean;
  initializing?: boolean;
  pendingModel?: boolean;
  /** True when `reasoning_effort` itself is waiting on a session restart. */
  pendingEffort?: boolean;
  /** Concrete default model reported by the Agent's own config/session when instance.model is null. */
  defaultModel?: string | null;
  /** The level the Agent's own configuration sets, shown while the instance names none. */
  nativeThinking?: string | null;
  /** The coordinator session's latest native context reading; nothing is shown without one. */
  context?: ContextReading | null;
  /** Latest reported turn usage for detailed token breakdown inside the context popover. */
  usage?: TurnUsage | null;
  /** When true, omits the inline context reading so ChatComposer can place it in the right toolbar group. */
  hideInlineContext?: boolean;
  /** Number of explicitly assigned executor instances; >0 displays a quiet `+N` micro-badge on the Agent pill. */
  executorCount?: number;
  /** Optional local installed runtimes metadata (accepted for selector parity with ChatAgentPicker). */
  readyRuntimes?: ReadyRuntimeOption[];
  /** Optional quick-enable callback (accepted for selector parity with ChatAgentPicker). */
  onQuickAddRuntime?: (runtime: string) => void;
  /** No assistant chosen yet and the first message picks one: the choice is optional. */
  automatic?: boolean;
  onAgent: () => void;
  onModel: () => void;
  /** Unified cascading popover entry; when supplied, Agent+Model opens the full picker. */
  onUnified?: (focus: 'agent' | 'model', anchor: HTMLElement) => void;
  /** Opens the compact ChatGPT-style Effort Popover directly beside the Send button. */
  onEffort?: (anchor: HTMLElement, modelAnchor?: HTMLElement | null) => void;
  /** Reflects open state of the unified Agent/Model popover on its trigger pill. */
  expanded?: boolean;
  /** Reflects open state of the floating Effort popover on the Effort trigger pill. */
  effortExpanded?: boolean;
  /** True only when model metadata explicitly marks `reasoning === false` (§2.3). */
  effortUnsupported?: boolean;
  /** Optional harness-ordered effort options rendered in the built-in discrete effort slider menu. */
  effortOptions?: readonly ThinkingEffortOption[];
  /** Callback when a user picks or resets a thinking effort level inside the inline slider menu. */
  onSelectEffort?: (value: string | null) => void;
  /** Explicit lock explanation displayed inside the inline effort slider menu when locked. */
  effortLockedReason?: string | null;
  /** Explicit unsupported explanation displayed inside the inline effort slider menu. */
  effortUnsupportedReason?: string | null;
  /** Optional fallback status text when effort options are still loading or not yet integrated. */
  effortStatusMessage?: string | null;
  /** Model controls metadata (speed tiers, fast mode, ultracode) for the active coordinator model. */
  controls?: NativeModelControls;
};

/** These labels describe the saved instance configuration, not a running session's effective model. */
export default function ComposerSelectors({
  instance,
  disabled,
  initializing = false,
  pendingModel = false,
  pendingEffort = false,
  automatic = false,
  defaultModel,
  nativeThinking,
  context,
  usage,
  hideInlineContext = false,
  executorCount,
  readyRuntimes: _readyRuntimes,
  onQuickAddRuntime: _onQuickAddRuntime,
  onAgent,
  onModel,
  onUnified,
  onEffort,
  expanded,
  effortExpanded = false,
  effortUnsupported = false,
  effortOptions,
  onSelectEffort,
  effortLockedReason,
  effortUnsupportedReason,
  effortStatusMessage,
  controls,
}: ComposerSelectorsProps) {
  const effortMenuId = useId();
  const pillRef = useRef<HTMLDivElement>(null);
  const effortWrapRef = useRef<HTMLDivElement>(null);
  const effortPillRef = useRef<HTMLButtonElement>(null);
  const emptyRef = useRef<HTMLButtonElement>(null);
  const [inlineEffortOpen, setInlineEffortOpen] = useState(false);

  const hasInlineEffortMenu = !onEffort && Boolean(
    onSelectEffort
    || effortOptions !== undefined
    || effortLockedReason
    || effortStatusMessage,
  );
  const isEffortMenuOpen = hasInlineEffortMenu ? inlineEffortOpen : effortExpanded;

  useEffect(() => {
    if (!hasInlineEffortMenu || disabled) {
      setInlineEffortOpen(false);
    }
  }, [hasInlineEffortMenu, disabled, instance?.instance_id]);

  useEffect(() => {
    if (!inlineEffortOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (
        (target && effortWrapRef.current?.contains(target))
        || (effortWrapRef.current && typeof event.composedPath === 'function' && event.composedPath().includes(effortWrapRef.current))
      ) {
        return;
      }
      setInlineEffortOpen(false);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return;
      const modal = document.querySelector<HTMLElement>(
        '[role="dialog"][aria-modal="true"]:not([hidden]):not([inert]), dialog[open]',
      );
      if (modal && !modal.closest('[hidden], [inert]')) return;
      event.preventDefault();
      event.stopPropagation();
      setInlineEffortOpen(false);
      effortPillRef.current?.focus({ preventScroll: true });
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [inlineEffortOpen]);

  const effort = instance?.reasoning_effort;
  const teamBadgeCount = executorCount && executorCount > 0 ? executorCount : 0;
  const resolvedModelId = effectiveInstanceModel(instance, defaultModel);
  const effectiveEffort = effort ?? nativeThinking ?? null;
  const effortCaption = effectiveEffort && effectiveEffort.trim()
    ? shortEffortCaption(effectiveEffort)
    : null;
  const effortTier = effortUnsupported && !effort
    ? 'off'
    : effortVisualTier(effectiveEffort);
  const modelDisplay = instance
    ? (resolvedModelId ? shortModelName(resolvedModelId) : modelDefault(instance.runtime))
    : '';

  const effortDisplay = effectiveEffort && effectiveEffort.trim()
    ? formatEffortDisplay(effectiveEffort)
    : null;
  const agentTitle = instance ? `${instance.label} · ${instanceRuntimeLabel(instance)}` : undefined;
  const modelTitle = instance
    ? `${modelTerm(instance.runtime)}：${resolvedModelId ?? modelDefault(instance.runtime)}`
    : '';
  const effortTriggerLabel = effortUnsupported && !effort
    ? '无推理'
    : effortCaption || '思考深度';
  const activeServiceTier = effectiveServiceTier(instance, controls);
  const activeFastMode = effectiveFastMode(instance, controls);
  const activeUltracode = effectiveUltracode(instance, controls);
  const speedKind = serviceTierSpeedKind(activeServiceTier) ?? (activeFastMode ? 'fast' : null);
  const speedLabel = speedKind === 'ultrafast'
    ? '极速模式'
    : activeServiceTier && speedKind === 'fast'
      ? `速度：${serviceTierDisplayLabel(activeServiceTier, controls?.service_tiers)}`
      : activeFastMode
        ? '快速模式'
        : null;
  const effortTriggerTitle = effortUnsupported && !effort
    ? '思考深度：无推理'
    : effortDisplay
      ? `思考深度：${effortDisplay}`
      : '思考深度';
  const effortAriaLabel = `${effortUnsupported && !effort ? '思考深度：无推理' : effortDisplay ? `思考深度：${effortDisplay}` : '思考深度'}${speedLabel ? `，${speedLabel}` : ''}${activeUltracode ? '，已开启 Ultracode' : ''}`;

  return (
    <div className="composer-selectors composer-unified-trigger" role="group" aria-label="主控、模型与思考深度">
      {instance ? (
        <>
          <div
            ref={pillRef}
            className="composer-unified-pill composer-agent-model-pill"
            data-expanded={expanded ? 'true' : undefined}
            data-disabled={disabled ? 'true' : undefined}
          >
            <button
              type="button"
              className={`composer-unified-seg composer-unified-agent${!resolvedModelId ? ' has-label' : ''}`}
              disabled={disabled}
              aria-haspopup="dialog"
              aria-expanded={expanded}
              aria-label={`选择主控（当前 ${instance.label}）`}
              title={agentTitle}
              onClick={() => (onUnified && pillRef.current ? onUnified('agent', pillRef.current) : onAgent())}
            >
              <AgentAvatar runtime={instance.runtime}/>
              {!resolvedModelId && (
                <span className="composer-agent-name">{initializing ? '正在载入…' : instance.label}</span>
              )}
              {teamBadgeCount > 0 && (
                <small className="composer-team-count" aria-label={`另有 ${teamBadgeCount} 位执行者`}>+{teamBadgeCount}</small>
              )}
            </button>
            <span className="composer-unified-divider" aria-hidden="true"/>
            <button
              type="button"
              className="composer-unified-seg composer-unified-model"
              disabled={disabled}
              aria-haspopup="dialog"
              aria-expanded={expanded}
              aria-label={`选择${modelTerm(instance.runtime)}配置（当前 ${modelDisplay}）`}
              title={modelTitle}
              onClick={() => (onUnified && pillRef.current ? onUnified('model', pillRef.current) : onModel())}
            >
              {resolvedModelId && <ModelBrandIcon model={resolvedModelId} size={14} fallback="none" />}
              <span className="composer-model-name">{modelDisplay}</span>
              {pendingModel && (
                <span className="composer-model-pending-dot" title="重启后生效">
                  <span className="sr-only">待重启</span>
                </span>
              )}
              <ChevronDown size={12} className="composer-unified-chevron" aria-hidden="true"/>
            </button>
          </div>
          <div ref={effortWrapRef} className="composer-effort-wrap">
            <button
              ref={effortPillRef}
              type="button"
              className="composer-effort-pill"
              data-expanded={isEffortMenuOpen ? 'true' : undefined}
              data-effort={effortUnsupported && !effort ? 'unsupported' : effort ? 'set' : effectiveEffort ? 'default-known' : 'unset'}
              data-tier={effortTier}
              data-speed={speedKind ?? undefined}
              data-ultracode={activeUltracode ? 'true' : undefined}
              disabled={disabled}
              aria-haspopup="dialog"
              aria-expanded={isEffortMenuOpen}
              aria-controls={hasInlineEffortMenu && inlineEffortOpen ? effortMenuId : undefined}
              aria-label={effortAriaLabel}
              title={effortTriggerTitle}
              onClick={() => {
                if (onEffort && effortPillRef.current) {
                  onEffort(effortPillRef.current, pillRef.current);
                } else if (hasInlineEffortMenu) {
                  setInlineEffortOpen(open => !open);
                } else if (onUnified && pillRef.current) {
                  onUnified('model', pillRef.current);
                } else {
                  onModel();
                }
              }}
            >
              <EffortGlyph value={effortUnsupported && !effort ? 'none' : (effectiveEffort ?? 'native')}/>
              <span className="composer-effort-pill-caption">{effortTriggerLabel}</span>
              {speedKind && (
                <span className="composer-pill-speed-badge" data-speed={speedKind} title={speedLabel ?? undefined}>
                  <FastBolt ultra={speedKind === 'ultrafast'}/>
                </span>
              )}
              {activeUltracode && (
                <span className="composer-pill-workflow-badge" title="Ultracode">
                  <Workflow size={11} aria-hidden="true"/>
                </span>
              )}
              {pendingEffort && (
                <span className="composer-model-pending-dot" title="重启后生效">
                  <span className="sr-only">待重启</span>
                </span>
              )}
              <ChevronDown size={12} className="composer-unified-chevron" aria-hidden="true"/>
            </button>

            {hasInlineEffortMenu && inlineEffortOpen && (
              <div
                id={effortMenuId}
                className="composer-effort-menu effort-popover"
                role="dialog"
                aria-modal="false"
                aria-label={`${instance.label} 思考深度`}
              >
                <header className="composer-effort-menu-head">
                  <button
                    type="button"
                    className="composer-effort-menu-model"
                    disabled={disabled}
                    title={`切换${modelTerm(instance.runtime)}`}
                    onClick={() => {
                      setInlineEffortOpen(false);
                      if (onUnified && pillRef.current) onUnified('model', pillRef.current);
                      else onModel();
                    }}
                  >
                    <AgentAvatar runtime={instance.runtime}/>
                    <span className="composer-effort-menu-model-name">{modelDisplay}</span>
                    <ChevronRight size={12} aria-hidden="true"/>
                  </button>
                  <button
                    type="button"
                    className="composer-effort-menu-close"
                    aria-label="关闭思考深度菜单"
                    onClick={() => {
                      setInlineEffortOpen(false);
                      effortPillRef.current?.focus({ preventScroll: true });
                    }}
                  >
                    <X size={16} aria-hidden="true"/>
                  </button>
                </header>

                {effortStatusMessage && (!effortOptions || effortOptions.length === 0) && !effortUnsupported ? (
                  <p className="composer-effort-menu-status" role="status">
                    <Info size={12} aria-hidden="true"/>
                    <span>{effortStatusMessage}</span>
                  </p>
                ) : (
                  <ThinkingEffortSlider
                    options={effortOptions ?? []}
                    value={effort ?? null}
                    defaultValue={nativeThinking ?? null}
                    disabled={disabled}
                    lockedReason={effortLockedReason}
                    unsupported={effortUnsupported}
                    unsupportedReason={effortUnsupportedReason}
                    ariaLabel={`${instance.label} 思考深度`}
                    onChange={nextValue => onSelectEffort?.(nextValue)}
                    onReset={onSelectEffort ? () => onSelectEffort(null) : undefined}
                    onCommit={() => setInlineEffortOpen(false)}
                  />
                )}
              </div>
            )}
          </div>
        </>
      ) : (
        <button
          ref={emptyRef}
          type="button"
          className="composer-unified-pill composer-unified-empty"
          data-expanded={expanded ? 'true' : undefined}
          disabled={disabled}
          aria-haspopup="dialog"
          aria-expanded={expanded}
          aria-label="选择主控"
          onClick={() => (onUnified && emptyRef.current ? onUnified('agent', emptyRef.current) : onAgent())}
        >
          <AgentAvatar/>
          <span className="composer-agent-name">
            {initializing ? '正在载入…' : automatic ? '自动选择主控' : '选择主控'}
          </span>
          <ChevronDown size={12} className="composer-unified-chevron" aria-hidden="true"/>
        </button>
      )}
      {!hideInlineContext && instance && context && <ComposerContextIndicator context={context} usage={usage}/>}
    </div>
  );
}
