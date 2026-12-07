import { Bot, Box, Info } from 'lucide-react';
import { Hint } from '../ui/Hint';
import AgentAvatar from './AgentAvatar';
import type { Message } from './types';

export type ModelSwitchKind = 'model' | 'coordinator';

export type ModelSwitchNotice = {
  kind: ModelSwitchKind;
  text: string;
  runtime?: string;
};

export const MODEL_SWITCH_TOOLTIP = '中途换模型可能降低缓存命中或触发上下文整理，已有记录保留。';
export const COORDINATOR_SWITCH_TOOLTIP = '中途换主控后由新主控接着当前对话，已有记录保留。';

const SWITCH_TEXT_RE = /^已将(?:模型|主控)(?:从\s+.+\s+)?切换为\s+.+/;

function extractOptionalRuntime(rawText: string): string | undefined {
  const trimmed = rawText.trim();
  if (!trimmed.startsWith('{')) return undefined;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return undefined;
    const runtime = (parsed as Record<string, unknown>).runtime;
    return typeof runtime === 'string' && runtime.trim() ? runtime.trim() : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Recognizes backend-emitted model/coordinator switch status records so they render
 * as quiet centered hairline dividers instead of generic Lab status rows.
 */
export function parseModelSwitchMessage(message: Message): ModelSwitchNotice | null {
  if (message.author !== 'lab' || message.kind !== 'status') return null;
  const text = message.display_text?.trim() || message.text.trim();
  if (!text) return null;

  const isModelSwitchId = message.id.endsWith('-model-switch');
  const isCoordinatorSwitchId = message.id.endsWith('-coordinator-switch');
  const matchesSwitchText = SWITCH_TEXT_RE.test(text);
  if (!isModelSwitchId && !isCoordinatorSwitchId && !matchesSwitchText) return null;

  const kind: ModelSwitchKind = isCoordinatorSwitchId || (!isModelSwitchId && /^已将主控/.test(text))
    ? 'coordinator'
    : 'model';
  const runtime = extractOptionalRuntime(message.text);
  return runtime ? { kind, text, runtime } : { kind, text };
}

export type ModelSwitchDividerProps = {
  kind: ModelSwitchKind;
  text: string;
  runtime?: string | null;
  anchorKey?: string;
};

export function ModelSwitchDivider({ kind, text, runtime, anchorKey }: ModelSwitchDividerProps) {
  const tooltip = kind === 'coordinator' ? COORDINATOR_SWITCH_TOOLTIP : MODEL_SWITCH_TOOLTIP;
  const resolvedRuntime = runtime?.trim() || undefined;
  return (
    <div
      className="model-switch-divider"
      data-switch-kind={kind}
      data-transcript-anchor={anchorKey}
    >
      <span className="model-switch-line" aria-hidden="true" />
      <span className="model-switch-pill">
        {kind === 'coordinator' && resolvedRuntime ? (
          <AgentAvatar runtime={resolvedRuntime} className="model-switch-avatar" />
        ) : kind === 'coordinator' ? (
          <Bot className="model-switch-icon" size={13} strokeWidth={1.85} aria-hidden="true" />
        ) : (
          <Box className="model-switch-icon" size={13} strokeWidth={1.85} aria-hidden="true" />
        )}
        <span className="model-switch-text">{text}</span>
        <Hint label={tooltip} side="top">
          <button
            type="button"
            className="model-switch-info"
            aria-label={tooltip}
          >
            <Info size={13} strokeWidth={1.85} aria-hidden="true" />
          </button>
        </Hint>
      </span>
      <span className="model-switch-line" aria-hidden="true" />
    </div>
  );
}

export default ModelSwitchDivider;
