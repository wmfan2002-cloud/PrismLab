import { useId } from 'react';
import { CheckCircle2, ChevronRight, FileCheck2, Inbox, Play, Send, type LucideIcon } from 'lucide-react';
import type { FeedMessage } from '../feed/types';
import {
  parseRoutineLabLifecycle,
  type RoutineLabLifecycleFact,
  type RoutineLabLifecycleStage,
} from '../messageDelivery';
import type { AgentInstance } from '../types';
import PrismLabActivityIcon from './PrismLabActivityIcon';
import { useDisclosure } from './context';

export { parseRoutineLabLifecycle, type RoutineLabLifecycleFact, type RoutineLabLifecycleStage };

const STAGE_ICON: Record<RoutineLabLifecycleStage, LucideIcon> = {
  delivery: Inbox,
  started: Play,
  adoption: FileCheck2,
  submitted: Send,
  exited_ok: CheckCircle2,
};

type LifecycleStep = {
  key: string;
  message: FeedMessage;
  fact: RoutineLabLifecycleFact;
  observedAtMs: number | null;
};

function stepDedupeKey(fact: RoutineLabLifecycleFact): string {
  return fact.stage === 'submitted'
    ? `${fact.stage}:${fact.revision}:${fact.fullText}`
    : `${fact.stage}:${fact.revision}`;
}

function validObservedMs(value: number | null | undefined): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function formatObservedTime(ms: number | null): { label: string; iso: string } | null {
  if (ms === null || !Number.isFinite(ms)) return null;
  const date = new Date(ms);
  if (!Number.isFinite(date.getTime())) return null;
  return {
    label: date.toLocaleTimeString('zh-CN', { hour12: false }),
    iso: date.toISOString(),
  };
}

function collectLifecycleSteps(messages: readonly FeedMessage[]): LifecycleStep[] {
  const steps: LifecycleStep[] = [];
  const indexByKey = new Map<string, number>();
  for (const message of messages) {
    const fact = parseRoutineLabLifecycle(message);
    if (!fact) continue;
    const key = stepDedupeKey(fact);
    const observedAtMs = validObservedMs(message.observed_at_ms);
    const existingIndex = indexByKey.get(key);
    if (existingIndex !== undefined) {
      const existing = steps[existingIndex];
      const preferNewerText = fact.fullText.length > existing.fact.fullText.length;
      if (preferNewerText || (existing.observedAtMs === null && observedAtMs !== null)) {
        steps[existingIndex] = {
          ...existing,
          fact: preferNewerText ? fact : existing.fact,
          observedAtMs: existing.observedAtMs ?? observedAtMs,
        };
      }
      continue;
    }
    indexByKey.set(key, steps.length);
    steps.push({ key, message, fact, observedAtMs });
  }
  return steps;
}

function actorLabel(message: FeedMessage, instances: readonly AgentInstance[]): string {
  const instance = instances.find(item => item.instance_id === message.instance_id);
  return instance ? `Lab · ${instance.label}` : 'Lab';
}

/**
 * Compact 26px collapsible icon strip for consecutive routine Lab `RecordFact` milestones
 * (`Delivery`, `Started`, `Adoption`, `Submitted`, `Exited: Succeeded`).
 * Preserves every underlying message's transcript anchor and unfolds full descriptions & timestamps on demand.
 */
export default function LabLifecycleRow({
  messages,
  instances,
}: {
  messages: readonly FeedMessage[];
  instances: readonly AgentInstance[];
}) {
  const firstId = messages[0]?.id ?? 'empty';
  const [open, toggle] = useDisclosure(`lab-lifecycle:${firstId}`);
  const panelId = useId();
  const steps = collectLifecycleSteps(messages);
  if (!messages.length || !steps.length) return null;

  const summaryLabel = `Lab 运行里程碑：${steps.map(step => step.fact.shortLabel).join(' · ')}`;
  return (
    <div className="lab-lifecycle-row" data-transcript-anchor={`message:${messages[0].id}`}>
      {messages.slice(1).map(message => (
        <span key={message.id} className="transcript-anchor" data-transcript-anchor={`message:${message.id}`} />
      ))}
      <button
        type="button"
        className="lab-lifecycle-trigger"
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        aria-label={summaryLabel}
        onClick={toggle}
      >
        <PrismLabActivityIcon size={12} className="lab-lifecycle-brand" />
        <span className="lab-lifecycle-steps">
          {steps.map((step, index) => {
            const StepIcon = STAGE_ICON[step.fact.stage];
            return (
              <span key={step.key} className="lab-lifecycle-step-group">
                {index > 0 && <span className="lab-lifecycle-sep" aria-hidden="true">·</span>}
                <span className={`lab-lifecycle-step is-${step.fact.stage}`}>
                  <StepIcon size={12} className="lab-lifecycle-step-icon" aria-hidden="true" />
                  <span className="lab-lifecycle-step-label">{step.fact.shortLabel}</span>
                </span>
              </span>
            );
          })}
        </span>
        <ChevronRight size={13} className="lab-lifecycle-chevron" aria-hidden="true" />
      </button>
      {open && (
        <div className="lab-lifecycle-panel" id={panelId}>
          <ol className="lab-lifecycle-list">
            {steps.map(step => {
              const StepIcon = STAGE_ICON[step.fact.stage];
              const observed = formatObservedTime(step.observedAtMs);
              const actor = actorLabel(step.message, instances);
              return (
                <li key={step.key} className={`lab-lifecycle-item is-${step.fact.stage}`}>
                  <StepIcon size={13} className="lab-lifecycle-item-icon" aria-hidden="true" />
                  <div className="lab-lifecycle-item-body">
                    <span className="lab-lifecycle-item-text">{step.fact.fullText}</span>
                    <span className="lab-lifecycle-item-meta">
                      <span className="lab-lifecycle-item-actor">{actor}</span>
                      {observed && (
                        <time className="lab-lifecycle-item-time" dateTime={observed.iso}>
                          {observed.label}
                        </time>
                      )}
                    </span>
                  </div>
                </li>
              );
            })}
          </ol>
        </div>
      )}
    </div>
  );
}
