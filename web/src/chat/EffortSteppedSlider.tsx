import { useId, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import { effortVisualTier, shortEffortCaption } from './effortHelpers';
import { canonicalEffortToken } from './modelPreferences';

const HAS_CJK_EFFORT_TEXT = /[\u3400-\u9fff\uf900-\ufaff]/;

function normalizeStepLabel(step: EffortSteppedSliderStep): string {
  if (step.value == null || !step.value.trim()) {
    if (!step.label || HAS_CJK_EFFORT_TEXT.test(step.label)) return 'default';
    return step.label;
  }
  const canonical = canonicalEffortToken(step.value);
  if (canonical) return canonical;
  if (step.label && !HAS_CJK_EFFORT_TEXT.test(step.label)) return step.label;
  return step.value.trim();
}

function normalizeStepTick(step: EffortSteppedSliderStep): string {
  if (step.value == null || !step.value.trim()) {
    const raw = step.shortLabel || step.label;
    if (!raw || HAS_CJK_EFFORT_TEXT.test(raw)) return 'default';
    return raw;
  }
  const canonical = canonicalEffortToken(step.value);
  if (canonical) return canonical;
  const raw = step.shortLabel || step.label;
  if (raw && !HAS_CJK_EFFORT_TEXT.test(raw)) return raw;
  return shortEffortCaption(step.value) || step.value.trim();
}

export type EffortSteppedSliderStep = {
  value: string | null;
  label: string;
  /** Compact caption for the micro tick rail beneath the default slider. */
  shortLabel?: string;
  title?: string;
  disabled?: boolean;
};

export type EffortSteppedSliderProps = {
  steps: EffortSteppedSliderStep[];
  activeIndex: number;
  disabled?: boolean;
  variant?: 'default' | 'compact';
  ariaLabel: string;
  onSelect: (step: EffortSteppedSliderStep, index: number) => void;
  onPreviewChange?: (step: EffortSteppedSliderStep | null, index: number | null) => void;
  /** Optional Escape/Up navigation hook (e.g., jumping back up to model list rows inside docked bar). */
  onExitUp?: () => void;
};

const GEOMETRY = {
  default: {
    width: 256,
    viewHeight: 38,
    trackHeight: 30,
    radius: 15,
    padX: 18,
    thumbRadius: 16.5,
    dotRadius: 2.35,
  },
  compact: {
    width: 204,
    viewHeight: 32,
    trackHeight: 24,
    radius: 12,
    padX: 14,
    thumbRadius: 13,
    dotRadius: 1.9,
  },
} as const;

/**
 * Reusable discrete stepped pill slider with multi-stop luminous gradient fill,
 * specular sheen, protruding pearl-white sculpted knob, and micro step-label rail.
 * Strict-CSP safe (zero inline CSS style props; pure SVG coordinates + CSS classes).
 */
export default function EffortSteppedSlider({
  steps,
  activeIndex,
  disabled = false,
  variant = 'default',
  ariaLabel,
  onSelect,
  onPreviewChange,
  onExitUp,
}: EffortSteppedSliderProps) {
  const uid = useId();
  const clipId = `${uid}-clip`;
  const fillClipId = `${uid}-fill-clip`;
  const fillGradId = `${uid}-fill`;
  const sheenGradId = `${uid}-sheen`;
  const shimmerGradId = `${uid}-shimmer`;
  const thumbGradId = `${uid}-thumb`;
  const thumbRimGradId = `${uid}-thumb-rim`;

  const trackRef = useRef<HTMLDivElement>(null);
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);
  const dragPointerId = useRef<number | null>(null);

  const dims = GEOMETRY[variant];
  const trackY = (dims.viewHeight - dims.trackHeight) / 2;
  const cy = dims.viewHeight / 2;
  const count = Math.max(steps.length, 1);
  const usableWidth = dims.width - dims.padX * 2;
  const clampedActive = steps.length > 0 ? Math.min(Math.max(activeIndex, 0), steps.length - 1) : 0;
  const visualIndex = dragIndex !== null ? Math.min(Math.max(dragIndex, 0), count - 1) : clampedActive;

  function stepX(index: number): number {
    if (count <= 1) return dims.width - dims.padX;
    return dims.padX + (index / (count - 1)) * usableWidth;
  }

  function nearestEnabledIndex(clientX: number): number {
    const el = trackRef.current;
    if (!el || !steps.length) return clampedActive;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return clampedActive;
    const svgX = ((clientX - rect.left) / rect.width) * dims.width;
    let bestIndex = clampedActive;
    let bestDistance = Number.POSITIVE_INFINITY;
    for (let i = 0; i < steps.length; i++) {
      if (steps[i]?.disabled) continue;
      const dist = Math.abs(stepX(i) - svgX);
      if (dist < bestDistance) {
        bestDistance = dist;
        bestIndex = i;
      }
    }
    return bestIndex;
  }

  function handlePointerDown(event: PointerEvent<HTMLDivElement>) {
    if (disabled || !steps.length || event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
    } catch {
      // Synthetic events in jsdom do not register active pointers.
    }
    dragPointerId.current = event.pointerId;
    const nextIdx = nearestEnabledIndex(event.clientX);
    setDragIndex(nextIdx);
    setHoverIndex(nextIdx);
    onPreviewChange?.(steps[nextIdx] ?? null, nextIdx);
  }

  function handlePointerMove(event: PointerEvent<HTMLDivElement>) {
    if (disabled || !steps.length) return;
    const nextIdx = nearestEnabledIndex(event.clientX);
    if (nextIdx !== hoverIndex) {
      setHoverIndex(nextIdx);
    }
    if (dragPointerId.current === event.pointerId && nextIdx !== dragIndex) {
      setDragIndex(nextIdx);
      onPreviewChange?.(steps[nextIdx] ?? null, nextIdx);
    }
  }

  function handlePointerLeave() {
    if (dragPointerId.current === null) {
      setHoverIndex(null);
    }
  }

  function releaseDrag(event: PointerEvent<HTMLDivElement>, commit: boolean) {
    if (dragPointerId.current !== event.pointerId) return;
    try {
      if (event.currentTarget.hasPointerCapture(event.pointerId)) {
        event.currentTarget.releasePointerCapture(event.pointerId);
      }
    } catch {
      // Ignore synthetic pointer capture cleanup errors.
    }
    dragPointerId.current = null;
    const finalIdx = nearestEnabledIndex(event.clientX);
    setDragIndex(null);
    setHoverIndex(null);
    onPreviewChange?.(null, null);
    const chosen = steps[finalIdx];
    if (commit && chosen && !chosen.disabled && finalIdx !== clampedActive) {
      onSelect(chosen, finalIdx);
    }
  }

  function findStepInDirection(start: number, delta: -1 | 1): number | null {
    for (let cursor = start + delta; cursor >= 0 && cursor < steps.length; cursor += delta) {
      if (!steps[cursor]?.disabled) return cursor;
    }
    return null;
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (disabled || !steps.length) return;
    if (event.key === 'ArrowUp' && onExitUp) {
      event.preventDefault();
      onExitUp();
      return;
    }
    let nextIdx: number | null = null;
    if (event.key === 'ArrowLeft' || event.key === 'ArrowDown') {
      nextIdx = findStepInDirection(clampedActive, -1);
    } else if (event.key === 'ArrowRight' || (!onExitUp && event.key === 'ArrowUp')) {
      nextIdx = findStepInDirection(clampedActive, 1);
    } else if (event.key === 'Home') {
      nextIdx = steps.findIndex(step => !step.disabled);
      if (nextIdx < 0) nextIdx = null;
    } else if (event.key === 'End') {
      for (let i = steps.length - 1; i >= 0; i--) {
        if (!steps[i]?.disabled) {
          nextIdx = i;
          break;
        }
      }
    }
    if (nextIdx === null || nextIdx === clampedActive) return;
    event.preventDefault();
    const chosen = steps[nextIdx];
    if (chosen && !chosen.disabled) {
      onSelect(chosen, nextIdx);
    }
  }

  const currentStep = steps[visualIndex];
  const currentStepLabel = currentStep ? normalizeStepLabel(currentStep) : '';
  const sliderTier = effortVisualTier(currentStep?.value) ?? 'mid';
  const thumbCx = stepX(visualIndex);
  const fillWidth = count <= 1 || visualIndex >= count - 1
    ? dims.width
    : Math.min(dims.width, Math.max(dims.trackHeight, thumbCx + dims.padX));

  const showShimmer = sliderTier === 'xhigh' || sliderTier === 'peak';
  const showThumbCore = sliderTier === 'xhigh' || sliderTier === 'peak';

  return (
    <div className={`effort-slider-stack is-${variant}`} data-tier={sliderTier}>
      <div
        ref={trackRef}
        role="slider"
        tabIndex={disabled ? -1 : 0}
        aria-label={ariaLabel}
        aria-valuemin={0}
        aria-valuemax={Math.max(0, steps.length - 1)}
        aria-valuenow={visualIndex}
        aria-valuetext={currentStepLabel}
        aria-disabled={disabled || undefined}
        title={currentStep?.title ?? (currentStepLabel || undefined)}
        data-effort-slider="true"
        data-variant={variant}
        data-tier={sliderTier}
        data-dragging={dragIndex !== null ? 'true' : undefined}
        className={`effort-slider-control is-${variant}${dragIndex !== null ? ' is-dragging' : ''}${disabled ? ' is-disabled' : ''}`}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerLeave={handlePointerLeave}
        onPointerUp={event => releaseDrag(event, true)}
        onPointerCancel={event => releaseDrag(event, false)}
        onKeyDown={handleKeyDown}
      >
        <svg
          viewBox={`0 0 ${dims.width} ${dims.viewHeight}`}
          className="effort-slider-svg"
          aria-hidden="true"
        >
          <defs>
            <clipPath id={clipId}>
              <rect x={0} y={trackY} width={dims.width} height={dims.trackHeight} rx={dims.radius}/>
            </clipPath>
            <clipPath id={fillClipId}>
              <rect x={0} y={trackY} width={fillWidth} height={dims.trackHeight} rx={dims.radius}/>
            </clipPath>
            <linearGradient id={fillGradId} x1="0%" y1="0%" x2="100%" y2="0%">
              <stop offset="0%" className="effort-slider-stop-0"/>
              <stop offset="36%" className="effort-slider-stop-1"/>
              <stop offset="70%" className="effort-slider-stop-2"/>
              <stop offset="100%" className="effort-slider-stop-3"/>
            </linearGradient>
            <linearGradient id={sheenGradId} x1="0%" y1="0%" x2="0%" y2="100%">
              <stop offset="0%" className="effort-slider-sheen-top"/>
              <stop offset="100%" className="effort-slider-sheen-bottom"/>
            </linearGradient>
            <linearGradient id={shimmerGradId} x1="0%" y1="0%" x2="100%" y2="28%">
              <stop offset="0%" className="effort-slider-shimmer-edge"/>
              <stop offset="48%" className="effort-slider-shimmer-peak"/>
              <stop offset="100%" className="effort-slider-shimmer-edge"/>
            </linearGradient>
            <linearGradient id={thumbGradId} x1="0%" y1="0%" x2="0%" y2="100%">
              <stop offset="0%" className="effort-slider-thumb-top"/>
              <stop offset="100%" className="effort-slider-thumb-bottom"/>
            </linearGradient>
            <linearGradient id={thumbRimGradId} x1="0%" y1="0%" x2="100%" y2="100%">
              <stop offset="0%" className="effort-slider-stop-0"/>
              <stop offset="52%" className="effort-slider-stop-2"/>
              <stop offset="100%" className="effort-slider-stop-3"/>
            </linearGradient>
          </defs>

          <rect
            x={0}
            y={trackY}
            width={dims.width}
            height={dims.trackHeight}
            rx={dims.radius}
            className="effort-slider-track"
          />

          <rect
            x={0}
            y={trackY}
            width={fillWidth}
            height={dims.trackHeight}
            rx={dims.radius}
            fill={`url(#${fillGradId})`}
            className="effort-slider-fill"
          />

          {showShimmer && (
            <g clipPath={`url(#${fillClipId})`} className="effort-slider-shimmer-layer">
              <rect
                x={0}
                y={trackY - 6}
                width={dims.width * 0.42}
                height={dims.trackHeight + 12}
                fill={`url(#${shimmerGradId})`}
                className="effort-slider-shimmer"
              />
            </g>
          )}

          <rect
            x={0}
            y={trackY + 0.5}
            width={fillWidth}
            height={dims.trackHeight * 0.46}
            rx={dims.radius}
            fill={`url(#${sheenGradId})`}
            clipPath={`url(#${clipId})`}
            className="effort-slider-sheen"
          />

          <rect
            x={0.5}
            y={trackY + 0.5}
            width={dims.width - 1}
            height={dims.trackHeight - 1}
            rx={dims.radius - 0.5}
            className="effort-slider-track-bezel"
          />

          {steps.map((step, index) => {
            const cx = stepX(index);
            const isCurrent = index === visualIndex;
            const isFilled = index < visualIndex;
            const isHovered = hoverIndex === index && !isCurrent && !step.disabled && !disabled;
            return (
              <g key={step.value ?? `__default_${index}`}>
                {isHovered && (
                  <circle
                    cx={cx}
                    cy={cy}
                    r={dims.dotRadius + 3.2}
                    className="effort-slider-hover-ring"
                  />
                )}
                <circle
                  cx={cx}
                  cy={cy}
                  r={dims.dotRadius}
                  className={`effort-slider-dot${isFilled ? ' is-filled' : ''}${isCurrent ? ' is-current' : ''}${step.disabled ? ' is-step-disabled' : ''}`}
                />
              </g>
            );
          })}

          <circle
            cx={thumbCx}
            cy={cy}
            r={dims.thumbRadius}
            fill={`url(#${thumbGradId})`}
            stroke={showThumbCore ? `url(#${thumbRimGradId})` : undefined}
            className="effort-slider-thumb"
          />

          {showThumbCore && (
            <circle
              cx={thumbCx}
              cy={cy}
              r={variant === 'compact' ? 3 : 3.7}
              className="effort-slider-thumb-core"
            />
          )}
        </svg>
      </div>

      {variant === 'default' && steps.length > 1 && (
        <div className="effort-slider-labels" aria-hidden="true">
          {steps.map((step, index) => {
            const isActive = index === clampedActive;
            const isPreview = dragIndex !== null && index === dragIndex;
            const caption = normalizeStepTick(step);
            const displayLabel = normalizeStepLabel(step);
            return (
              <button
                key={step.value ?? `__label_${index}`}
                type="button"
                tabIndex={-1}
                disabled={disabled || step.disabled}
                title={step.title ?? displayLabel}
                className={`effort-slider-tick-btn${isActive ? ' is-active' : ''}${isPreview ? ' is-preview' : ''}`}
                onMouseEnter={() => {
                  if (disabled || step.disabled || dragPointerId.current !== null) return;
                  setHoverIndex(index);
                  onPreviewChange?.(step, index);
                }}
                onMouseLeave={() => {
                  if (dragPointerId.current !== null) return;
                  setHoverIndex(null);
                  onPreviewChange?.(null, null);
                }}
                onClick={() => {
                  if (disabled || step.disabled || index === clampedActive) return;
                  onSelect(step, index);
                }}
              >
                {caption}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
