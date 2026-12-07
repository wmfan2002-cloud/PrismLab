import { useId, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import { Info, Lock, RotateCcw } from 'lucide-react';
import { effortNote, effortVisualTier } from './effortHelpers';

export type ThinkingEffortOption = {
  /** Exact harness-reported effort identifier (never re-sorted). */
  value: string;
  /** Primary display label for the effort level. */
  label: string;
  /** Optional shorter caption for compact step rails (falls back to `label`). */
  shortLabel?: string;
  /** Optional per-level explanation shown live during hover, drag, and selection. */
  description?: string;
  /** Marks the option unavailable; matching Gugu semantics, any locked option locks the axis. */
  disabled?: boolean;
  /** Explicit reason explaining why this option cannot currently be changed. */
  disabledReason?: string;
};

export type ThinkingEffortSliderProps = {
  /** Harness-reported thinking effort options in exact order (never re-sorted). */
  options: readonly ThinkingEffortOption[];
  /** Explicit user-selected effort value, or null/undefined when inheriting model default. */
  value?: string | null;
  /** Model/runtime default effort value used when `value` is unset and for reset-to-default. */
  defaultValue?: string | null;
  /** Fired once when the user commits a level change (pointer release, segment click, or keyboard step). */
  onChange: (value: string) => void;
  /** Optional reset callback invoked when reverting an explicit override back to `defaultValue`. */
  onReset?: () => void;
  /** Optional live preview callback during drag or step hover. */
  onPreviewChange?: (option: ThinkingEffortOption | null, index: number | null) => void;
  /** Optional commit callback fired on pointer/click completion (never on arrow-key stepping). */
  onCommit?: () => void;
  /** Disables interaction across the control. */
  disabled?: boolean;
  /** Explicit lock explanation shown cleanly beneath the header when unavailable. */
  lockedReason?: string | null;
  /** True only when model metadata explicitly marks reasoning as unsupported. */
  unsupported?: boolean;
  /** Optional message shown when `unsupported` is true. */
  unsupportedReason?: string | null;
  /** Accessible label for the slider and segmented radio group. */
  ariaLabel?: string;
  /** Visible heading label rendered on the left of the readout header. */
  title?: string;
  /** Compact density mode for tighter menus. */
  compact?: boolean;
};

const TRACK_GEOMETRY = {
  width: 264,
  viewHeight: 24,
  trackHeight: 12,
  trackRadius: 6,
  padX: 11,
  thumbRadius: 8.5,
  dotRadius: 1.9,
} as const;

const DEFAULT_LOCKED_REASON = '暂不可调整思考深度';
const DEFAULT_UNSUPPORTED_REASON = '当前模型不支持调节思考深度';

function resolveDescription(option: ThinkingEffortOption | null): string {
  if (!option) return '由运行时自动决定思考深度';
  const custom = option.description?.trim();
  if (custom) return custom;
  return effortNote(option.value);
}

/**
 * Tactile discrete thinking effort slider & synchronized segmented rail (Gugu-inspired).
 * Preserves exact harness-reported level order, previews locally during pointer drag/hover,
 * commits once on release/click/keyboard step, and shows clear locked or unsupported states.
 * Strict CSP: zero inline style attributes, zero CSS imports.
 */
export default function ThinkingEffortSlider({
  options,
  value = null,
  defaultValue = null,
  onChange,
  onReset,
  onPreviewChange,
  onCommit,
  disabled = false,
  lockedReason = null,
  unsupported = false,
  unsupportedReason = null,
  ariaLabel = '思考深度',
  title = '思考深度',
  compact = false,
}: ThinkingEffortSliderProps) {
  const uid = useId();
  const hintId = `${uid}-hint`;
  const trackRef = useRef<HTMLDivElement>(null);
  const railRef = useRef<HTMLDivElement>(null);
  const dragPointerId = useRef<number | null>(null);

  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);

  const selectedOption = value != null && value !== ''
    ? (options.find(item => item.value === value) ?? null)
    : null;
  const defaultOption = defaultValue != null && defaultValue !== ''
    ? (options.find(item => item.value === defaultValue) ?? null)
    : null;
  const effectiveOption = selectedOption ?? defaultOption;

  const previewIndex = dragIndex !== null ? dragIndex : hoverIndex;
  const clampedPreviewIndex = previewIndex !== null && previewIndex >= 0 && previewIndex < options.length
    ? previewIndex
    : null;
  const shownOption = (clampedPreviewIndex !== null ? options[clampedPreviewIndex] : undefined) ?? effectiveOption;

  const effectiveIndex = effectiveOption
    ? options.findIndex(item => item.value === effectiveOption.value)
    : -1;
  const shownIndex = shownOption
    ? options.findIndex(item => item.value === shownOption.value)
    : -1;

  // Match Gugu's honest axis-locking contract: a continuous discrete track cannot pretend to
  // "skip" locked steps, so if any advertised option is disabled, lock the axis and surface the reason.
  const lockedOption = options.find(item => item.disabled) ?? null;
  const normalizedLockedReason = lockedReason?.trim() || lockedOption?.disabledReason?.trim() || null;
  const isLocked = Boolean(disabled || normalizedLockedReason || lockedOption);
  const displayLockedReason = isLocked
    ? (normalizedLockedReason ?? (lockedOption ? DEFAULT_LOCKED_REASON : null))
    : null;

  const shownIsUserPick = clampedPreviewIndex !== null || selectedOption !== null;
  const isInherited = !shownIsUserPick && Boolean(shownOption);
  const tier = unsupported
    ? 'off'
    : (effortVisualTier(shownOption?.value) ?? (shownOption ? 'mid' : undefined));

  const canReset = !unsupported
    && !isLocked
    && Boolean(selectedOption && defaultOption && selectedOption.value !== defaultOption.value);

  const count = options.length;
  const usableWidth = TRACK_GEOMETRY.width - TRACK_GEOMETRY.padX * 2;
  const trackY = (TRACK_GEOMETRY.viewHeight - TRACK_GEOMETRY.trackHeight) / 2;
  const cy = TRACK_GEOMETRY.viewHeight / 2;

  function stepX(index: number): number {
    if (count <= 1) return TRACK_GEOMETRY.padX;
    return TRACK_GEOMETRY.padX + (index / (count - 1)) * usableWidth;
  }

  function nearestIndexFromClientX(clientX: number): number {
    const fallback = effectiveIndex >= 0 ? effectiveIndex : 0;
    const node = trackRef.current;
    if (!node || count === 0 || !Number.isFinite(clientX)) return fallback;
    const rect = node.getBoundingClientRect();
    if (rect.width <= 0) return fallback;
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    const svgX = ratio * TRACK_GEOMETRY.width;
    let bestIndex = 0;
    let bestDistance = Number.POSITIVE_INFINITY;
    for (let i = 0; i < count; i += 1) {
      const dist = Math.abs(stepX(i) - svgX);
      if (dist < bestDistance) {
        bestDistance = dist;
        bestIndex = i;
      }
    }
    return bestIndex;
  }

  function updatePreview(nextIndex: number | null) {
    if (nextIndex === null || nextIndex < 0 || nextIndex >= count) {
      onPreviewChange?.(null, null);
      return;
    }
    onPreviewChange?.(options[nextIndex] ?? null, nextIndex);
  }

  function commitIndex(targetIndex: number, notifyCommit: boolean) {
    if (isLocked || unsupported) return;
    const picked = options[targetIndex];
    if (!picked) return;
    if (picked.value !== effectiveOption?.value) {
      onChange(picked.value);
    }
    if (notifyCommit) {
      onCommit?.();
    }
  }

  function handlePointerDown(event: PointerEvent<HTMLDivElement>) {
    if (isLocked || unsupported || count <= 1 || (typeof event.button === 'number' && event.button !== 0)) return;
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    const pid = typeof event.pointerId === 'number' ? event.pointerId : 1;
    try {
      event.currentTarget.setPointerCapture(pid);
    } catch {
      // Synthetic pointer events in jsdom do not register active pointers.
    }
    dragPointerId.current = pid;
    const nextIdx = nearestIndexFromClientX(event.clientX);
    setDragIndex(nextIdx);
    setHoverIndex(nextIdx);
    updatePreview(nextIdx);
  }

  function handlePointerMove(event: PointerEvent<HTMLDivElement>) {
    if (isLocked || unsupported || count <= 1) return;
    const pid = typeof event.pointerId === 'number' ? event.pointerId : 1;
    const nextIdx = nearestIndexFromClientX(event.clientX);
    if (dragPointerId.current === pid) {
      if (nextIdx !== dragIndex) {
        setDragIndex(nextIdx);
        setHoverIndex(nextIdx);
        updatePreview(nextIdx);
      }
      return;
    }
    if (nextIdx !== hoverIndex) {
      setHoverIndex(nextIdx);
      updatePreview(nextIdx);
    }
  }

  function handlePointerLeave() {
    if (dragPointerId.current !== null) return;
    if (hoverIndex !== null) {
      setHoverIndex(null);
      updatePreview(null);
    }
  }

  function finishDrag(event: PointerEvent<HTMLDivElement>, shouldCommit: boolean) {
    const pid = typeof event.pointerId === 'number' ? event.pointerId : 1;
    if (dragPointerId.current !== pid) return;
    try {
      if (event.currentTarget.hasPointerCapture(pid)) {
        event.currentTarget.releasePointerCapture(pid);
      }
    } catch {
      // Ignore synthetic pointer capture cleanup errors.
    }
    dragPointerId.current = null;
    const finalIdx = dragIndex !== null ? dragIndex : nearestIndexFromClientX(event.clientX);
    setDragIndex(null);
    setHoverIndex(null);
    updatePreview(null);
    if (shouldCommit) {
      commitIndex(finalIdx, true);
    }
  }

  function stepByKeyboard(currentBase: number, key: string): number | null {
    if (count <= 1) return null;
    if (key === 'ArrowLeft') return Math.max(0, currentBase - 1);
    if (key === 'ArrowRight') return Math.min(count - 1, currentBase + 1);
    if (key === 'Home') return 0;
    if (key === 'End') return count - 1;
    return null;
  }

  function handleSliderKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (isLocked || unsupported || count <= 1) return;
    if (event.key === 'Enter') {
      event.preventDefault();
      onCommit?.();
      return;
    }
    const base = effectiveIndex >= 0 ? effectiveIndex : 0;
    const nextIdx = stepByKeyboard(base, event.key);
    if (nextIdx === null) return;
    event.preventDefault();
    event.stopPropagation();
    if (nextIdx !== effectiveIndex) {
      commitIndex(nextIdx, false);
    }
  }

  function handleRadioKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (isLocked || unsupported || count <= 1) return;
    const nextIdx = stepByKeyboard(index, event.key);
    if (nextIdx === null) return;
    event.preventDefault();
    event.stopPropagation();
    const radios = railRef.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    radios?.[nextIdx]?.focus({ preventScroll: true });
    if (nextIdx !== effectiveIndex) {
      commitIndex(nextIdx, false);
    }
  }

  if (unsupported) {
    return (
      <div className={`tes-root${compact ? ' is-compact' : ''}`} data-state="unsupported" data-tier="off">
        <header className="tes-head">
          <span className="tes-label">{title}</span>
          <span className="tes-value" data-testid="thinking-effort-value" data-armed="false" data-tier="off">
            无推理
          </span>
        </header>
        <p className="tes-status" role="status" data-state="unsupported">
          <Info size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>{unsupportedReason?.trim() || DEFAULT_UNSUPPORTED_REASON}</span>
        </p>
      </div>
    );
  }

  if (count === 0) {
    return (
      <div className={`tes-root${compact ? ' is-compact' : ''}`} data-state="empty">
        <header className="tes-head">
          <span className="tes-label">{title}</span>
          <span className="tes-value" data-testid="thinking-effort-value" data-armed="false">
            默认
          </span>
        </header>
        <p className="tes-status" role="status" data-state="empty">
          <Info size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>{displayLockedReason ?? '尚未读取可用思考深度选项'}</span>
        </p>
      </div>
    );
  }

  const resolvedThumbIndex = shownIndex >= 0 ? shownIndex : 0;
  const thumbCx = stepX(resolvedThumbIndex);
  const fillWidth = count > 1 && shownIndex > 0 ? thumbCx : 0;
  const hintText = displayLockedReason ?? resolveDescription(shownOption);
  const focusableRadioIndex = effectiveIndex >= 0 ? effectiveIndex : 0;
  const fillGradId = `${uid}-tes-fill`;
  const fillClipId = `${uid}-tes-clip`;
  const shimmerGradId = `${uid}-tes-shimmer`;
  const thumbRimGradId = `${uid}-tes-rim`;
  const showSpectrumAccent = !isLocked && (tier === 'xhigh' || tier === 'peak');

  return (
    <div
      className={`tes-root${compact ? ' is-compact' : ''}`}
      data-locked={isLocked ? 'true' : undefined}
      data-dragging={dragIndex !== null ? 'true' : undefined}
      data-tier={tier}
    >
      <header className="tes-head">
        <span className="tes-label">{title}</span>
        <span
          className="tes-value"
          data-testid="thinking-effort-value"
          data-armed={shownOption ? 'true' : 'false'}
          data-inherited={isInherited ? 'true' : undefined}
          data-preview={clampedPreviewIndex !== null ? 'true' : undefined}
          data-tier={tier}
        >
          {shownOption?.label ?? '默认'}
        </span>
        {isInherited && (
          <span className="tes-default-tag">默认</span>
        )}
        {canReset && defaultOption && (
          <button
            type="button"
            className="tes-reset"
            aria-label="恢复默认思考深度"
            title={`恢复默认（${defaultOption.label}）`}
            onClick={() => {
              if (onReset) {
                onReset();
              } else {
                onChange(defaultOption.value);
              }
              onCommit?.();
            }}
          >
            <RotateCcw size={16} strokeWidth={1.75} aria-hidden="true" />
          </button>
        )}
      </header>

      {/* Only draw the discrete axis when multiple levels exist (avoid a dead 1-stop track). */}
      {count > 1 && (
        <div className="tes-controls">
          <div
            ref={trackRef}
            role="slider"
            tabIndex={isLocked ? -1 : 0}
            aria-label={ariaLabel}
            aria-valuemin={0}
            aria-valuemax={count - 1}
            aria-valuenow={shownIndex >= 0 ? shownIndex : 0}
            aria-valuetext={shownOption?.label ?? '默认'}
            aria-disabled={isLocked || undefined}
            aria-describedby={hintText ? hintId : undefined}
            data-effort-slider="true"
            data-step={shownIndex >= 0 ? shownIndex : 0}
            data-steps={count}
            data-armed={shownOption ? 'true' : 'false'}
            data-dragging={dragIndex !== null ? 'true' : undefined}
            data-locked={isLocked ? 'true' : undefined}
            data-tier={tier}
            className={`tes-slider${dragIndex !== null ? ' is-dragging' : ''}${isLocked ? ' is-locked' : ''}`}
            onPointerDown={handlePointerDown}
            onPointerMove={handlePointerMove}
            onPointerLeave={handlePointerLeave}
            onPointerUp={event => finishDrag(event, true)}
            onPointerCancel={event => finishDrag(event, false)}
            onKeyDown={handleSliderKeyDown}
          >
            <svg
              viewBox={`0 0 ${TRACK_GEOMETRY.width} ${TRACK_GEOMETRY.viewHeight}`}
              className="tes-svg"
              aria-hidden="true"
            >
              <defs>
                <clipPath id={fillClipId}>
                  <rect
                    x={0}
                    y={trackY}
                    width={fillWidth}
                    height={TRACK_GEOMETRY.trackHeight}
                    rx={TRACK_GEOMETRY.trackRadius}
                  />
                </clipPath>
                <linearGradient id={fillGradId} x1="0%" y1="0%" x2="100%" y2="0%">
                  <stop offset="0%" className="tes-stop-0" />
                  <stop offset="36%" className="tes-stop-1" />
                  <stop offset="70%" className="tes-stop-2" />
                  <stop offset="100%" className="tes-stop-3" />
                </linearGradient>
                <linearGradient id={shimmerGradId} x1="0%" y1="0%" x2="100%" y2="25%">
                  <stop offset="0%" className="tes-shimmer-edge" />
                  <stop offset="50%" className="tes-shimmer-peak" />
                  <stop offset="100%" className="tes-shimmer-edge" />
                </linearGradient>
                <linearGradient id={thumbRimGradId} x1="0%" y1="0%" x2="100%" y2="100%">
                  <stop offset="0%" className="tes-stop-0" />
                  <stop offset="55%" className="tes-stop-2" />
                  <stop offset="100%" className="tes-stop-3" />
                </linearGradient>
              </defs>
              <rect
                x={0}
                y={trackY}
                width={TRACK_GEOMETRY.width}
                height={TRACK_GEOMETRY.trackHeight}
                rx={TRACK_GEOMETRY.trackRadius}
                className="tes-track"
              />
              {fillWidth > 0 && (
                <rect
                  x={0}
                  y={trackY}
                  width={fillWidth}
                  height={TRACK_GEOMETRY.trackHeight}
                  rx={TRACK_GEOMETRY.trackRadius}
                  fill={isLocked ? undefined : `url(#${fillGradId})`}
                  className="tes-fill"
                />
              )}
              {fillWidth > 0 && showSpectrumAccent && (
                <g clipPath={`url(#${fillClipId})`} className="tes-shimmer-layer">
                  <rect
                    x={0}
                    y={trackY - 4}
                    width={TRACK_GEOMETRY.width * 0.4}
                    height={TRACK_GEOMETRY.trackHeight + 8}
                    fill={`url(#${shimmerGradId})`}
                    className="tes-shimmer"
                  />
                </g>
              )}
              <rect
                x={0.5}
                y={trackY + 0.5}
                width={TRACK_GEOMETRY.width - 1}
                height={TRACK_GEOMETRY.trackHeight - 1}
                rx={TRACK_GEOMETRY.trackRadius - 0.5}
                className="tes-track-bezel"
              />
              {options.map((option, index) => {
                const cx = stepX(index);
                const isCurrent = index === resolvedThumbIndex && shownIndex >= 0;
                const isFilled = shownIndex >= 0 && index < shownIndex;
                const isHovered = !isLocked && hoverIndex === index && !isCurrent;
                return (
                  <g key={option.value}>
                    {isHovered && (
                      <circle
                        cx={cx}
                        cy={cy}
                        r={TRACK_GEOMETRY.dotRadius + 2.8}
                        className="tes-tick-halo"
                      />
                    )}
                    <circle
                      cx={cx}
                      cy={cy}
                      r={TRACK_GEOMETRY.dotRadius}
                      className={`tes-tick${isFilled ? ' is-filled' : ''}${isCurrent ? ' is-current' : ''}`}
                    />
                  </g>
                );
              })}
              <circle
                cx={thumbCx}
                cy={cy}
                r={TRACK_GEOMETRY.thumbRadius}
                stroke={showSpectrumAccent ? `url(#${thumbRimGradId})` : undefined}
                className="tes-thumb"
              />
              {showSpectrumAccent && (
                <circle
                  cx={thumbCx}
                  cy={cy}
                  r={2.4}
                  className="tes-thumb-core"
                />
              )}
            </svg>
          </div>

          <div
            ref={railRef}
            className="tes-rail"
            role="radiogroup"
            aria-label={`${ariaLabel}档位`}
            aria-describedby={hintText ? hintId : undefined}
            data-steps={count}
          >
            {options.map((option, index) => {
              const isActive = effectiveOption?.value === option.value;
              const isPreview = clampedPreviewIndex === index;
              const isFilled = shownIndex >= 0 && index < shownIndex;
              const isDefault = defaultOption?.value === option.value;
              const caption = option.shortLabel?.trim() || option.label;
              return (
                <button
                  key={option.value}
                  type="button"
                  role="radio"
                  aria-checked={isActive}
                  aria-disabled={isLocked || undefined}
                  aria-label={option.label}
                  disabled={isLocked}
                  tabIndex={isLocked ? -1 : index === focusableRadioIndex ? 0 : -1}
                  data-step={index}
                  data-active={isActive ? 'true' : undefined}
                  data-preview={isPreview ? 'true' : undefined}
                  data-filled={isFilled ? 'true' : undefined}
                  data-default={isDefault ? 'true' : undefined}
                  title={option.label}
                  className={`tes-step-btn effort-slider-tick-btn${isActive ? ' is-active' : ''}${isPreview ? ' is-preview' : ''}`}
                  onMouseEnter={() => {
                    if (isLocked || dragPointerId.current !== null) return;
                    setHoverIndex(index);
                    updatePreview(index);
                  }}
                  onMouseLeave={() => {
                    if (dragPointerId.current !== null) return;
                    setHoverIndex(null);
                    updatePreview(null);
                  }}
                  onClick={() => {
                    if (isLocked) return;
                    commitIndex(index, true);
                  }}
                  onKeyDown={event => handleRadioKeyDown(event, index)}
                >
                  <span className="tes-step-caption">{caption}</span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      {displayLockedReason ? (
        <p id={hintId} className="tes-locked-reason" data-locked="true">
          <Lock size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>{displayLockedReason}</span>
        </p>
      ) : (
        <p id={hintId} className="tes-hint" title={hintText}>
          {hintText}
        </p>
      )}
    </div>
  );
}
