import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from 'react';
import { Check, CornerDownLeft, Sparkles } from 'lucide-react';
import { Button, ErrorDetail } from '../ui';

const RECOMMENDED_SUFFIX = /\s*(?:\((?:recommended|推荐)\)|（推荐）)\s*$/i;

/**
 * Parses an option label that may end with `(Recommended)` or `（推荐）`.
 * The visual card strips the trailing suffix and shows a crisp `推荐` badge,
 * while submission keeps the verbatim original option value for the agent.
 */
export function parseChoiceOptionLabel(label: string): { displayLabel: string; recommended: boolean } {
  const stripped = label.replace(RECOMMENDED_SUFFIX, '').trimEnd();
  if (stripped.length > 0 && stripped !== label) {
    return { displayLabel: stripped, recommended: true };
  }
  return { displayLabel: label, recommended: false };
}

/**
 * Formats selected option values and optional custom text into the canonical answer string
 * accepted by PrismLab's question answer endpoint.
 */
export function formatChoiceAnswerText(selected: readonly string[], customText: string): string {
  const trimmed = customText.trim();
  const parts = trimmed ? [...selected, trimmed] : [...selected];
  return parts.join('\n');
}

export type ChoiceDecisionOption = {
  /** Stable submitted value; defaults to `label` when omitted. */
  value?: string;
  /** Option text; trailing `(Recommended)` / `（推荐）` is extracted into the recommended badge. */
  label: string;
  /** Optional secondary explanation rendered under the label. */
  description?: string;
  /** Explicit recommendation marker (in addition to trailing label suffix detection). */
  recommended?: boolean;
  /** Optional monospace snippet revealed while this choice is selected. */
  preview?: string;
  /** Disables selecting this individual choice. */
  disabled?: boolean;
};

export type ChoiceDecisionSubmission = {
  /** Selected predefined option values (`option.value ?? option.label`). */
  selected: string[];
  /** Trimmed custom fallback text when active, else empty string. */
  customText: string;
  /** Ready-to-submit canonical answer string. */
  answerText: string;
};

export type ChoiceDecisionCardProps = {
  /** Optional prompt headline when used standalone outside a tray that already shows the prompt. */
  prompt?: string;
  /** Accessible group label override. */
  ariaLabel?: string;
  /** Predefined choices (structurally compatible with PrismLab `QuestionOption[]`). */
  options: readonly ChoiceDecisionOption[];
  /** Enables multi-select checkbox mode; defaults to single-select radio mode. */
  multiSelect?: boolean;
  /** Allows a custom text fallback answer; defaults to `true`. */
  allowCustom?: boolean;
  /** Placeholder for the custom text fallback input. */
  customPlaceholder?: string;
  /** Initial selected option value(s). */
  defaultSelected?: readonly string[];
  /** Initial custom text value. */
  defaultCustomText?: string;
  /** Submit button label override. */
  submitLabel?: string;
  /** Compact spacing when embedded inside `AgentRequestBubbleTray`. */
  compact?: boolean;
  /** Disables all interactions (e.g. disconnected or non-live process). */
  disabled?: boolean;
  /** Submission in-flight state. */
  busy?: boolean;
  /** Optional validation or submission error: one sentence saying what happened and what to do. */
  error?: string | null;
  /** Raw text behind `error` (`errorDetail(cause)`), shown under a collapsed 「详情」. */
  errorDetail?: string | null;
  /** Called on explicit confirmation (button click, Enter on active single-select choice, or Ctrl/Cmd+Enter). */
  onSubmit: (submission: ChoiceDecisionSubmission) => void | Promise<void>;
  /** Optional selection change observer (useful for draft persistence). */
  onChange?: (submission: ChoiceDecisionSubmission) => void;
  /** Optional leading action slot inside the footer (e.g. open full question dialog). */
  footerStart?: ReactNode;
};

type NormalizedOption = {
  index: number;
  value: string;
  rawLabel: string;
  displayLabel: string;
  description?: string;
  recommended: boolean;
  preview?: string;
  disabled: boolean;
};

function isImeComposing(event: ReactKeyboardEvent): boolean {
  return event.nativeEvent.isComposing || event.keyCode === 229;
}

/**
 * Orca-inspired AI native choice decision card with recommended option highlighting,
 * single-select or multi-select modes, optional custom text fallback, and full keyboard navigation.
 * Strict CSP: zero inline styles, zero local CSS imports, zero auto-deny countdowns.
 */
export function ChoiceDecisionCard({
  prompt,
  ariaLabel,
  options,
  multiSelect = false,
  allowCustom = true,
  customPlaceholder = '或输入自定义答复…',
  defaultSelected,
  defaultCustomText = '',
  submitLabel,
  compact = false,
  disabled = false,
  busy = false,
  error,
  errorDetail,
  onSubmit,
  onChange,
  footerStart,
}: ChoiceDecisionCardProps) {
  const promptId = useId();
  const customInputId = useId();
  const cardRef = useRef<HTMLDivElement>(null);
  const customInputRef = useRef<HTMLInputElement>(null);
  const optionRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const mountedRef = useRef(true);
  const [submittingInternal, setSubmittingInternal] = useState(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const normalized = useMemo<NormalizedOption[]>(
    () =>
      options.map((option, index) => {
        const parsed = parseChoiceOptionLabel(option.label);
        return {
          index,
          value: option.value ?? option.label,
          rawLabel: option.label,
          displayLabel: parsed.displayLabel,
          description: option.description,
          recommended: Boolean(option.recommended || parsed.recommended),
          preview: option.preview,
          disabled: Boolean(option.disabled),
        };
      }),
    [options],
  );

  const [selectedValues, setSelectedValues] = useState<string[]>(() => {
    if (!defaultSelected?.length) return [];
    const allowed = new Set(options.map(option => option.value ?? option.label));
    const filtered = defaultSelected.filter(value => allowed.has(value));
    return multiSelect ? filtered : filtered.slice(0, 1);
  });

  const [customText, setCustomText] = useState(defaultCustomText);
  const [customActive, setCustomActive] = useState(() => Boolean(defaultCustomText.trim()) && (multiSelect || !(defaultSelected?.length)));

  const validValueSet = useMemo(() => new Set(normalized.map(item => item.value)), [normalized]);
  const effectiveSelected = useMemo(
    () => selectedValues.filter(value => validValueSet.has(value)),
    [selectedValues, validValueSet],
  );

  const locked = disabled || busy || submittingInternal;
  const trimmedCustom = allowCustom ? customText.trim() : '';
  const customIncluded = allowCustom && customActive && trimmedCustom.length > 0;
  const currentSelected = multiSelect
    ? effectiveSelected
    : customActive
      ? []
      : effectiveSelected.slice(0, 1);
  const currentCustom = customIncluded ? trimmedCustom : '';
  const currentAnswerText = formatChoiceAnswerText(currentSelected, currentCustom);
  const canSubmit = !locked && currentAnswerText.length > 0;

  function buildSubmission(nextSelected: string[], nextCustomActive: boolean, nextCustomRaw: string): ChoiceDecisionSubmission {
    const trimmed = allowCustom && nextCustomActive ? nextCustomRaw.trim() : '';
    const finalSelected = multiSelect ? nextSelected : nextCustomActive ? [] : nextSelected.slice(0, 1);
    return {
      selected: finalSelected,
      customText: trimmed,
      answerText: formatChoiceAnswerText(finalSelected, trimmed),
    };
  }

  function emitChange(nextSelected: string[], nextCustomActive: boolean, nextCustomRaw: string) {
    onChange?.(buildSubmission(nextSelected, nextCustomActive, nextCustomRaw));
  }

  function selectOption(option: NormalizedOption) {
    if (locked || option.disabled) return;
    if (multiSelect) {
      const exists = effectiveSelected.includes(option.value);
      const nextSet = new Set(exists ? effectiveSelected.filter(value => value !== option.value) : [...effectiveSelected, option.value]);
      const ordered = normalized.filter(item => nextSet.has(item.value)).map(item => item.value);
      setSelectedValues(ordered);
      emitChange(ordered, customActive, customText);
      return;
    }
    const nextSelected = [option.value];
    setSelectedValues(nextSelected);
    setCustomActive(false);
    emitChange(nextSelected, false, customText);
  }

  function activateCustom(nextText: string) {
    if (locked || !allowCustom) return;
    const hasContent = nextText.trim().length > 0;
    const nextCustomActive = multiSelect ? hasContent : true;
    setCustomText(nextText);
    setCustomActive(nextCustomActive);
    if (!multiSelect) {
      setSelectedValues([]);
    }
    emitChange(multiSelect ? effectiveSelected : [], nextCustomActive, nextText);
  }

  async function commitSubmission(submission: ChoiceDecisionSubmission) {
    if (locked || !submission.answerText) return;
    const maybePromise = onSubmit(submission);
    if (maybePromise && typeof (maybePromise as Promise<void>).then === 'function') {
      setSubmittingInternal(true);
      try {
        await maybePromise;
      } catch {
        // Parent owns error display; selection stays intact so the user can retry.
      } finally {
        if (mountedRef.current) setSubmittingInternal(false);
      }
    }
  }

  function handleConfirm() {
    if (!canSubmit) return;
    void commitSubmission(buildSubmission(currentSelected, customIncluded, customText));
  }

  function focusEnabledOption(fromIndex: number, delta: 1 | -1) {
    const enabled = normalized.filter(item => !item.disabled);
    if (enabled.length === 0) return;
    const currentPos = enabled.findIndex(item => item.index === fromIndex);
    const nextPos = currentPos < 0
      ? (delta > 0 ? 0 : enabled.length - 1)
      : (currentPos + delta + enabled.length) % enabled.length;
    const target = enabled[nextPos];
    if (!target) return;
    optionRefs.current[target.index]?.focus();
    if (!multiSelect) {
      selectOption(target);
    }
  }

  function focusBoundaryOption(position: 'first' | 'last') {
    const enabled = normalized.filter(item => !item.disabled);
    const target = position === 'first' ? enabled[0] : enabled.at(-1);
    if (!target) return;
    optionRefs.current[target.index]?.focus();
    if (!multiSelect) {
      selectOption(target);
    }
  }

  function handleOptionKeyDown(event: ReactKeyboardEvent<HTMLButtonElement>, option: NormalizedOption) {
    if (locked || isImeComposing(event)) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowRight') {
      event.preventDefault();
      focusEnabledOption(option.index, 1);
      return;
    }
    if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') {
      event.preventDefault();
      focusEnabledOption(option.index, -1);
      return;
    }
    if (event.key === 'Home') {
      event.preventDefault();
      focusBoundaryOption('first');
      return;
    }
    if (event.key === 'End') {
      event.preventDefault();
      focusBoundaryOption('last');
      return;
    }
    if (event.key === 'Enter' && !event.shiftKey && !event.altKey) {
      event.preventDefault();
      if (event.repeat) return;
      if (multiSelect) {
        if (event.ctrlKey || event.metaKey) {
          handleConfirm();
        } else if (currentSelected.includes(option.value) && canSubmit) {
          handleConfirm();
        } else {
          selectOption(option);
        }
        return;
      }
      const alreadySelected = !customActive && currentSelected[0] === option.value;
      if (alreadySelected || event.ctrlKey || event.metaKey) {
        if (!alreadySelected) {
          selectOption(option);
        }
        void commitSubmission(buildSubmission([option.value], false, customText));
      } else {
        selectOption(option);
      }
      return;
    }
    if ((event.key === ' ' || event.key === 'Spacebar') && !event.ctrlKey && !event.metaKey && !event.altKey) {
      event.preventDefault();
      selectOption(option);
    }
  }

  function handleCardKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (locked || isImeComposing(event)) return;
    const isInputTarget = event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement;
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key === 'Enter') {
      if (canSubmit) {
        event.preventDefault();
        handleConfirm();
      }
      return;
    }
    if (!isInputTarget && !event.ctrlKey && !event.metaKey && !event.altKey && /^[1-9]$/.test(event.key)) {
      const target = normalized[Number(event.key) - 1];
      if (target && !target.disabled) {
        event.preventDefault();
        selectOption(target);
        optionRefs.current[target.index]?.focus();
      }
    }
  }

  const resolvedSubmitLabel = submitLabel ?? (multiSelect ? '提交所选' : '确认选择');
  const firstEnabledIndex = normalized.find(item => !item.disabled)?.index ?? 0;

  return (
    <div
      ref={cardRef}
      className="choice-card"
      data-compact={compact ? 'true' : undefined}
      data-mode={multiSelect ? 'multi' : 'single'}
      data-disabled={locked ? 'true' : undefined}
      onKeyDown={handleCardKeyDown}
    >
      {prompt && (
        <p className="choice-card-prompt" id={promptId}>
          {prompt}
          {multiSelect && <span className="choice-card-mode-hint">可多选</span>}
        </p>
      )}
      <div
        className="choice-card-list"
        role={multiSelect ? 'group' : 'radiogroup'}
        aria-labelledby={prompt ? promptId : undefined}
        aria-label={!prompt ? (ariaLabel ?? (multiSelect ? '选择一项或多项答复' : '选择一项答复')) : undefined}
      >
        {normalized.map(option => {
          const isSelected = currentSelected.includes(option.value);
          const isOptionDisabled = locked || option.disabled;
          const isTabStop = multiSelect
            ? true
            : currentSelected.length > 0
              ? isSelected
              : option.index === firstEnabledIndex;
          return (
            <div
              key={`${option.index}:${option.value}`}
              className="choice-card-option-wrap"
              data-selected={isSelected ? 'true' : undefined}
              data-recommended={option.recommended ? 'true' : undefined}
              data-disabled={isOptionDisabled ? 'true' : undefined}
            >
              <button
                ref={node => {
                  optionRefs.current[option.index] = node;
                }}
                type="button"
                role={multiSelect ? 'checkbox' : 'radio'}
                aria-checked={isSelected}
                tabIndex={isOptionDisabled ? -1 : isTabStop ? 0 : -1}
                disabled={isOptionDisabled}
                className="choice-card-option"
                onClick={() => selectOption(option)}
                onKeyDown={event => handleOptionKeyDown(event, option)}
              >
                <span className="choice-card-index" data-multi={multiSelect ? 'true' : undefined} aria-hidden="true">
                  {isSelected ? <Check size={12} strokeWidth={1.75} /> : option.index + 1}
                </span>
                <span className="choice-card-option-body">
                  <span className="choice-card-option-title">
                    <span className="choice-card-option-label">{option.displayLabel}</span>
                    {option.recommended && (
                      <span className="choice-card-recommended" data-recommended-badge="true">
                        <Sparkles size={12} strokeWidth={1.75} aria-hidden="true" />
                        <span>推荐</span>
                      </span>
                    )}
                  </span>
                  {option.description && (
                    <span className="choice-card-option-description">{option.description}</span>
                  )}
                </span>
              </button>
              {option.preview && isSelected && (
                <pre className="choice-card-preview">{option.preview}</pre>
              )}
            </div>
          );
        })}
      </div>

      {allowCustom && (
        <div
          className="choice-card-custom"
          data-active={customActive ? 'true' : undefined}
          data-disabled={locked ? 'true' : undefined}
        >
          <label className="sr-only" htmlFor={customInputId}>
            自定义答复
          </label>
          <input
            ref={customInputRef}
            id={customInputId}
            type="text"
            className="choice-card-custom-input"
            value={customText}
            disabled={locked}
            maxLength={16000}
            placeholder={customPlaceholder}
            onFocus={() => {
              if (!multiSelect && customText.trim().length > 0 && !customActive) {
                setCustomActive(true);
                setSelectedValues([]);
                emitChange([], true, customText);
              }
            }}
            onChange={event => activateCustom(event.target.value)}
            onKeyDown={event => {
              if (locked || isImeComposing(event)) return;
              if (event.key === 'Enter' && !event.shiftKey && !event.altKey) {
                event.preventDefault();
                if (canSubmit) handleConfirm();
              }
            }}
          />
          {!multiSelect && customActive && trimmedCustom.length > 0 && (
            <span className="choice-card-custom-tag">自定义</span>
          )}
        </div>
      )}

      {error && (
        <div className="choice-card-error" role="alert">
          {error}
          <ErrorDetail text={errorDetail} summary={error} />
        </div>
      )}

      <div className="choice-card-footer">
        <div className="choice-card-footer-start">
          {footerStart ?? (
            <span className="choice-card-key-hint">
              {multiSelect ? '数字键切换 · Ctrl+Enter 提交' : '数字/方向键选择 · Enter 确认'}
            </span>
          )}
        </div>
        <Button
          type="button"
          size="sm"
          variant="primary"
          busy={busy || submittingInternal}
          disabled={!canSubmit}
          icon={<CornerDownLeft size={14} strokeWidth={1.75} aria-hidden="true" />}
          onClick={handleConfirm}
        >
          {resolvedSubmitLabel}
        </Button>
      </div>
    </div>
  );
}

export default ChoiceDecisionCard;
