import { useEffect, useRef } from 'react';
import { ApiError, newId } from '../api';
import type { TurnView } from './feed/types';
import { compareDecimal } from './feed/feedStore';
import type { Message, MessageWrite } from './types';
import { draftReferenceActions, trimmedDraftReferences, validDraftReferences, type DraftReferences } from '../evidence/useDraftReferences';
import { createDraftStore, persistDraft, record, sameDraftValue, useDraftWork } from '../drafts/store';
import { activeMentions } from './mentions';
import { messageRetirement, pendingMessageDelivery } from './messageDelivery';

export type QueuedDraft = { id: string; text: string; afterTurn: string | null; references?: DraftReferences; request?: MessageWrite };
export type StashedComposerDraft = { text: string; references?: DraftReferences };
type QueueEdit = { id: string; text: string; references: DraftReferences };
export type ComposerQueue = {
  items: QueuedDraft[];
  hold: string | null;
  holdForTurn?: string | null;
  waitingFor: string | null;
  editing?: QueueEdit | null;
  stashedDraft?: StashedComposerDraft | null;
  continuedThrough?: Pick<TurnView, 'instance_id' | 'role' | 'order'> | null;
};
const EMPTY: ComposerQueue = { items: [], hold: null, waitingFor: null };
const NO_REFERENCES: DraftReferences = { evidence: [], resources: [] };
// Saving a queue preserves its original continuation boundary; it does not deliver any item.
const queues = createDraftStore('queue', EMPTY, (value): value is ComposerQueue => record(value) && Array.isArray(value.items)
  && (value.hold === null || typeof value.hold === 'string') && (value.waitingFor === null || typeof value.waitingFor === 'string')
  && (value.holdForTurn == null || typeof value.holdForTurn === 'string')
  && value.items.every(item => record(item) && typeof item.id === 'string' && typeof item.text === 'string' && (item.afterTurn === null || typeof item.afterTurn === 'string') && (item.references === undefined || validDraftReferences(item.references))
    && (item.request === undefined || record(item.request) && typeof item.request.command_id === 'string' && typeof item.request.expected_version === 'string' && typeof item.request.text === 'string'))
  && (value.editing == null || record(value.editing) && typeof value.editing.id === 'string' && typeof value.editing.text === 'string' && validDraftReferences(value.editing.references))
  && (value.stashedDraft == null || record(value.stashedDraft) && typeof value.stashedDraft.text === 'string' && (value.stashedDraft.references === undefined || validDraftReferences(value.stashedDraft.references)))
  && (value.continuedThrough == null || record(value.continuedThrough) && (value.continuedThrough.instance_id === null || typeof value.continuedThrough.instance_id === 'string') && typeof value.continuedThrough.role === 'string' && typeof value.continuedThrough.order === 'string'), value => !value.items.length && !value.editing && !value.stashedDraft);
function update(key: string, change: (state: ComposerQueue) => ComposerQueue) {
  queues.update(key, change);
}

/** Mount once under LabActivityContext so drafts in another conversation still appear in the exit review. */
export function ComposerQueueWork() {
  useDraftWork('queue', '待发送队列');
  return null;
}

const INTERRUPTED = new Set<TurnView['state']>(['interrupted', 'failed', 'reconcile', 'abandoned']);
function queueAnchor(queue: ComposerQueue, turn: TurnView, messages: Message[], knownTurns?: Readonly<Record<string, TurnView>>) {
  const id = queue.waitingFor ? messages.find(message => message.id === queue.waitingFor)?.turn_id : queue.items[0]?.afterTurn;
  return id === turn.id ? turn : id ? knownTurns?.[id] : undefined;
}
function acknowledged(queue: ComposerQueue, turn: Pick<TurnView, 'instance_id' | 'role' | 'order'>) {
  const through = queue.continuedThrough;
  return !!through && through.instance_id === turn.instance_id && through.role === turn.role && compareDecimal(turn.order, through.order) <= 0;
}

/** A completed turn explicitly recorded by the Lab resolves its failed predecessor, not unrelated feedback. */
export function completedAutoContinuation(source: TurnView | null | undefined, knownTurns?: Readonly<Record<string, TurnView>>) {
  if (source?.state !== 'failed' || !source.auto_continued_by) return null;
  const completed = knownTurns?.[source.auto_continued_by];
  return completed?.state === 'completed' && completed.instance_id === source.instance_id && completed.role === source.role
    && (!source.session_id || !completed.session_id || source.session_id === completed.session_id)
    && compareDecimal(completed.order, source.order) > 0 ? completed : null;
}

/** A later successful feedback turn must not hide an interruption that happened while this view was closed. */
export function interruptedQueueTurn(queue: ComposerQueue, turn: TurnView | null | undefined, messages: Message[], knownTurns?: Readonly<Record<string, TurnView>>, continuingTurn?: string | null) {
  if (!queue.items.length || !turn) return null;
  const original = queueAnchor(queue, turn, messages, knownTurns);
  const candidates = knownTurns ? Object.values(knownTurns) : [turn];
  const continuing = new Set<string>();
  let retry = continuingTurn ? knownTurns?.[continuingTurn] : undefined;
  for (let depth = 0; retry && depth < 3 && retry.state === 'failed' && retry.instance_id === turn.instance_id && retry.role === turn.role; depth++) {
    if (continuing.has(retry.id)) break;
    continuing.add(retry.id); retry = retry.continuation_of ? knownTurns?.[retry.continuation_of] : undefined;
  }
  return candidates.filter(item => item.instance_id === turn.instance_id && item.role === turn.role && INTERRUPTED.has(item.state)
    && !continuing.has(item.id) && !completedAutoContinuation(item, knownTurns)
    && compareDecimal(item.order, turn.order) <= 0 && (original ? compareDecimal(item.order, original.order) >= 0 : item.id === turn.id)
    && !acknowledged(queue, item)).sort((left, right) => compareDecimal(right.order, left.order))[0] ?? null;
}

/** An automatic release requires positive completion evidence for this input chain, not an idle-looking process. */
export function canReleaseDraft(queue: ComposerQueue, turn: TurnView | null | undefined, messages: Message[], ready: boolean, knownTurns?: Readonly<Record<string, TurnView>>) {
  if (!ready || queue.hold || !queue.items.length || !turn || turn.state !== 'completed') return false;
  if (queue.waitingFor) {
    const submitted = messages.find(message => message.id === queue.waitingFor);
    const submittedTurn = submitted?.turn_id ? knownTurns?.[submitted.turn_id] : undefined;
    if (submitted?.delivery !== 'processed' && (!submitted || !['accepted', 'failed'].includes(submitted.delivery) || !completedAutoContinuation(submittedTurn, knownTurns))) return false;
  }
  const original = queueAnchor(queue, turn, messages, knownTurns);
  const completion = original?.state === 'completed' ? original : completedAutoContinuation(original, knownTurns);
  if (!original || !completion || original.role !== turn.role || original.instance_id !== turn.instance_id || compareDecimal(completion.order, turn.order) > 0) return false;
  if (interruptedQueueTurn(queue, turn, messages, knownTurns)) return false;
  if (messages.some(message => {
    if (message.author !== 'user' || !message.delivery_applicable || message.target_run != null || messageRetirement(message)
      || message.recipient !== null && message.recipient !== turn.instance_id) return false;
    const related = message.turn_id === turn.id ? turn : message.turn_id ? knownTurns?.[message.turn_id] : undefined;
    if (['accepted', 'failed'].includes(message.delivery) && completedAutoContinuation(related, knownTurns)) return false;
    if (pendingMessageDelivery(message)) return true;
    if (message.delivery !== 'failed' && message.delivery !== 'reconcile') return false;
    const order = related?.order ?? message.sequence;
    return compareDecimal(order, original.order) >= 0 && !acknowledged(queue, { ...turn, order });
  })) return false;
  // Worker feedback can produce another completed coordinator turn while this queue is waiting.
  // Retain positive completion evidence for the original turn instead of requiring it to remain the latest.
  return true;
}

export function useComposerQueue(
  key: string,
  options?: { onRestoreDraft?: (draft: StashedComposerDraft) => void },
) {
  const state = queues.useValue(key);
  const prevKeyRef = useRef(key);
  const onRestoreRef = useRef(options?.onRestoreDraft);
  onRestoreRef.current = options?.onRestoreDraft;

  // On conversation switch, clean up any dangling queue edit and restore the stashed main draft.
  useEffect(() => {
    const previousKey = prevKeyRef.current;
    prevKeyRef.current = key;
    if (previousKey && previousKey !== key) {
      const prevState = queues.get(previousKey);
      if (prevState.editing || prevState.stashedDraft) {
        const stashed = prevState.stashedDraft ?? null;
        update(previousKey, current => ({ ...current, editing: null, stashedDraft: null }));
        if (stashed) onRestoreRef.current?.(stashed);
      }
    }
  }, [key]);

  return {
    ...state,
    editing: state.editing ?? null,
    stashedDraft: state.stashedDraft ?? null,
    editingReferences: { value: state.editing?.references ?? NO_REFERENCES, ...draftReferenceActions(() => queues.get(key).editing?.references ?? NO_REFERENCES, references => update(key, current => current.editing ? { ...current, editing: { ...current.editing, references } } : current)) },
    beginEdit(id: string, currentMainDraft?: StashedComposerDraft | null) {
      update(key, current => {
        const item = current.items.find(value => value.id === id);
        if (current.editing || !item || item.request) return current;
        const stashed = currentMainDraft && (currentMainDraft.text.length > 0 || currentMainDraft.references)
          ? { text: currentMainDraft.text, ...(currentMainDraft.references ? { references: currentMainDraft.references } : {}) }
          : current.stashedDraft ?? null;
        return {
          ...current,
          editing: { id, text: item.text, references: item.references ?? NO_REFERENCES },
          stashedDraft: stashed,
        };
      });
    },
    writeEditText(text: string) { update(key, current => current.editing ? { ...current, editing: { ...current.editing, text } } : current); },
    cancelEdit(): StashedComposerDraft | null {
      const stashed = queues.get(key).stashedDraft ?? null;
      update(key, current => ({ ...current, editing: null, stashedDraft: null }));
      if (stashed) onRestoreRef.current?.(stashed);
      return stashed;
    },
    saveEdit(): StashedComposerDraft | null {
      const stashed = queues.get(key).stashedDraft ?? null;
      update(key, current => {
        const edit = current.editing; if (!edit) return current;
        return {
          ...current,
          items: current.items.map(item => item.id === edit.id && !item.request ? { ...item, text: edit.text.trim(), references: trimmedDraftReferences(edit.references, edit.text) } : item),
          editing: null,
          stashedDraft: null,
        };
      });
      if (stashed) onRestoreRef.current?.(stashed);
      return stashed;
    },
    add(text: string, afterTurn: string | null, references?: DraftReferences) { update(key, current => ({ ...current, hold: current.items.length ? current.hold : null, holdForTurn: current.items.length ? current.holdForTurn : null, continuedThrough: current.items.length ? current.continuedThrough : null, waitingFor: current.items.length ? current.waitingFor : null, items: [...current.items, { id: newId('draft'), text, afterTurn, ...(references ? { references } : {}) }] })); },
    edit(id: string, text: string, references?: DraftReferences) { update(key, current => ({ ...current, items: current.items.map(item => item.id === id && !item.request ? { ...item, text, ...(references ? { references } : {}) } : item) })); },
    remove(id: string) { update(key, current => ({ ...current, items: current.items.filter(item => item.id !== id || item.request) })); },
    async prepare(id: string, request: MessageWrite) {
      const before = queues.get(key).items.find(item => item.id === id);
      if (!before || before.request && !sameDraftValue(before.request, request)) throw new ApiError('queue_draft_changed', '待发送内容已变化，请重新打开这条草稿。', 409);
      if (!before.request && (before.text !== request.text || !sameDraftValue(before.references?.evidence.map(item => item.reference) ?? [], request.evidence_refs ?? []) || !sameDraftValue(before.references?.resources ?? [], request.resource_refs ?? []) || !sameDraftValue(before.references?.files ?? [], request.file_refs ?? []) || !sameDraftValue(activeMentions(before.text, before.references?.members ?? []), request.member_refs ?? []))) throw new ApiError('queue_draft_changed', '待发送内容已更新，请使用队列中的最新草稿。', 409);
      update(key, current => ({ ...current, items: current.items.map(item => item.id === id ? { ...item, request } : item) }));
      await persistDraft(key, 'queue');
      const saved = queues.get(key).items.find(item => item.id === id)?.request;
      if (!saved || !sameDraftValue(saved, request)) throw new ApiError('queue_draft_changed', '待发送请求已变化，尚未发送；请核对队列。', 409);
      return saved;
    },
    rejected(id: string) { update(key, current => ({ ...current, items: current.items.map(item => { if (item.id !== id) return item; const next = { ...item }; delete next.request; return next; }) })); },
    pause(reason: string, turnId?: string) { update(key, current => {
      if (!current.items.length || (turnId && current.hold && !current.holdForTurn)) return current;
      if (current.hold === reason && (current.holdForTurn ?? null) === (turnId ?? null)) return current;
      return { ...current, hold: reason, holdForTurn: turnId ?? null };
    }); },
    resume(through?: TurnView | null) { update(key, current => current.hold || through ? { ...current, hold: null, holdForTurn: null, continuedThrough: through ? { instance_id: through.instance_id, role: through.role, order: through.order } : current.continuedThrough } : current); },
    resumeAfterAutoContinuation(failed: TurnView, completed: TurnView) { if (completedAutoContinuation(failed, { [completed.id]: completed })) update(key, current => current.holdForTurn === failed.id ? { ...current, hold: null, holdForTurn: null } : current); },
    submitted(id: string, commandId: string) { update(key, current => ({ ...current, items: current.items.filter(item => item.id !== id), waitingFor: commandId })); },
  };
}
