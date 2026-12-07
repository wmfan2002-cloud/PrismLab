import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { newId, type ApiError } from '../../../api';
import { useLabWork } from '../../../labActivity';
import { sameDraftValue } from '../../../drafts/store';
import type { ActivitySummary, FeedMessage } from '../../feed/types';
import { useCommand, type CommandState } from '../../useCommand';

export type DiffNoteWrite = { command_id: string; run_id: string; text: string };
/** What the Run view lends to its diffs: the existing user-to-executor message command and the Run's saved messages. */
export type DiffNoteChannelProps = {
  taskId: string; runId: string;
  /** `null` while a note may be sent; otherwise the reason the editor shows instead of sending. */
  blocked: string | null;
  connected: boolean;
  messages: Record<string, FeedMessage>;
  send: (body: DiffNoteWrite) => Promise<unknown>;
  onSent?: (result: unknown) => void;
  onFailure: (error: ApiError) => void;
  /** Re-reads the Run's records, used to check a result that is not yet known. */
  onReview?: () => Promise<void>;
  onStateChange?: (state: DiffNoteState) => void;
  /** Optional Run-scoped draft owner, including private persistence. Standalone callers keep local state. */
  draftStorage?: DiffNoteStorage;
};
/** A note saved by this view whose message the Run records have not shown yet. */
export type SentNote = { commandId: string; runId: string; text: string };
export type DiffNoteState = { dirty: boolean; locked: boolean };
export type DiffNoteSelection = { anchor: number; start: number; end: number };
export type DiffNoteDraft = { selection: DiffNoteSelection | null; text: string; source?: { text: string; truncated: boolean; activityId: string; path: string } };
export type DiffNoteStorage = { drafts: Record<string, DiffNoteDraft>; update: (change: (current: Record<string, DiffNoteDraft>) => Record<string, DiffNoteDraft>) => void };
export const EMPTY_DIFF_NOTE: DiffNoteDraft = { selection: null, text: '' };
export type DiffNoteChannel = DiffNoteChannelProps & {
  sent: SentNote[]; drafts: Record<string, DiffNoteDraft>;
  updateDraft: (key: string, update: (draft: DiffNoteDraft) => DiffNoteDraft) => void;
  clearDraft: (key: string) => void;
  submit: (key: string, text: string) => void;
  command: CommandState; commandKey: string | null;
};

export function diffNoteKey(channel: Pick<DiffNoteChannel, 'taskId' | 'runId'>, activityId: string, path: string) {
  return JSON.stringify([channel.taskId, channel.runId, activityId, path]);
}

const Context = createContext<DiffNoteChannel | null>(null);

export function DiffNoteProvider({ children, ...props }: DiffNoteChannelProps & { children: ReactNode }) {
  const { taskId, runId, blocked, connected, messages, send, onSent, onFailure, onReview, onStateChange, draftStorage } = props;
  const [sent, setSent] = useState<SentNote[]>([]);
  // The Run owns drafts and the frozen command, so transcript regrouping and disclosures cannot discard either.
  const [localDrafts, setLocalDrafts] = useState<Record<string, DiffNoteDraft>>({});
  const drafts = draftStorage?.drafts ?? localDrafts;
  const setDrafts = draftStorage?.update ?? setLocalDrafts;
  const [commandKey, setCommandKey] = useState<string | null>(null);
  const command = useCommand(onFailure);
  const dirty = Object.values(drafts).some(item => !!item.text.trim());
  useLabWork('差异行意见', 'draft', dirty && !draftStorage);
  useEffect(() => { onStateChange?.({ dirty, locked: command.locked }); }, [dirty, command.locked, onStateChange]);
  const updateDraft = useCallback((key: string, update: (draft: DiffNoteDraft) => DiffNoteDraft) => {
    setDrafts(items => ({ ...items, [key]: update(items[key] ?? EMPTY_DIFF_NOTE) }));
  }, [setDrafts]);
  const clearDraft = useCallback((key: string) => setDrafts(items => {
    const next = { ...items }; delete next[key]; return next;
  }), [setDrafts]);
  function submit(key: string, text: string) {
    if (!connected || blocked || command.locked || (commandKey === key && command.conflict)) return;
    const body = { command_id: newId('command'), run_id: runId, text };
    const submittedDraft = drafts[key];
    setCommandKey(key);
    command.execute(() => send(body), result => {
      setSent(items => [...items, { commandId: body.command_id, runId: body.run_id, text }]);
      // A restore or another window may have replaced the draft while this exact request was pending.
      setDrafts(items => { if (!sameDraftValue(items[key], submittedDraft)) return items; const next = { ...items }; delete next[key]; return next; });
      setCommandKey(null); onSent?.(result);
    });
  }
  const value = useMemo(() => {
    // Once the Run records show the saved message, its real delivery state replaces the local placeholder.
    const saved = new Set(Object.values(messages).filter(item => item.author === 'user' && item.task_id === taskId && item.run_id === runId
      && (item.target_run === undefined || item.target_run === runId)).map(item => item.id));
    const pending = sent.filter(item => item.runId === runId && !saved.has(item.commandId) && !saved.has(`user-worker-${item.commandId}`));
    return { taskId, runId, blocked, connected, messages, send, onSent, onFailure, onReview, sent: pending, drafts, draftStorage, updateDraft, clearDraft, submit, command, commandKey };
  }, [taskId, runId, blocked, connected, messages, send, onSent, onFailure, onReview, sent, drafts, draftStorage, updateDraft, clearDraft, command, commandKey]);
  return <Context.Provider value={value}>{children}</Context.Provider>;
}

/** The channel only for an executor activity of the same task and Run; other diffs offer no note entry. */
export function useDiffNoteChannel(activity: Pick<ActivitySummary, 'role' | 'task_id' | 'run_id'>) {
  const channel = useContext(Context);
  return channel && activity.role === 'executor' && activity.task_id === channel.taskId && activity.run_id === channel.runId ? channel : null;
}
