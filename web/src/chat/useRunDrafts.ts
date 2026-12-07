import { useCallback, useMemo } from 'react';
import { createDraftStore, record, useDraftWork } from '../drafts/store';
import type { DiffNoteDraft, DiffNoteStorage } from './transcript/activity/DiffNoteContext';

type RunDraft = { message: string; notes: Record<string, DiffNoteDraft> };
const EMPTY: RunDraft = { message: '', notes: {} };
const drafts = createDraftStore('run', EMPTY, (value): value is RunDraft => record(value) && typeof value.message === 'string' && record(value.notes)
  && Object.values(value.notes).every(note => record(note) && typeof note.text === 'string' && (note.selection === null || record(note.selection) && [note.selection.anchor, note.selection.start, note.selection.end].every(value => Number.isInteger(value) && Number(value) >= 0))
    && (note.source === undefined || record(note.source) && typeof note.source.text === 'string' && typeof note.source.truncated === 'boolean' && typeof note.source.activityId === 'string' && typeof note.source.path === 'string')), value => !value.message && !Object.keys(value.notes).length);

/** Drafts belong to one exact Run, including when its inspector is closed or another conversation is shown. */
export function useRunDrafts(projectId: string, conversationId: string | undefined, taskId: string, runId: string | null) {
  const scope = JSON.stringify([projectId, conversationId ?? 'default']); const key = JSON.stringify([taskId, runId]);
  const value = drafts.useValue(scope, key);
  const setMessage = useCallback((message: string) => drafts.update(scope, current => ({ ...current, message }), key), [scope, key]);
  // A late send response consumes its original text, leaving restored/new text and all line notes intact.
  const clearMessage = useCallback((expected: string) => drafts.update(scope, current => current.message === expected ? { ...current, message: '' } : current, key), [scope, key]);
  const updateNotes = useCallback<DiffNoteStorage['update']>(change => drafts.update(scope, current => ({ ...current, notes: change(current.notes) }), key), [scope, key]);
  const noteStorage = useMemo(() => ({ drafts: value.notes, update: updateNotes }), [value.notes, updateNotes]);
  return { message: value.message, setMessage, clearMessage, noteStorage,
    hasDraft(id: string) {
      const saved = drafts.get(scope, JSON.stringify([taskId, id]));
      return !!saved && (!!saved.message.trim() || Object.values(saved.notes).some(note => !!note.text.trim()));
    },
  };
}

/** Only not-yet-persisted edits require the existing exit warning. */
export function RunDraftWork() {
  useDraftWork('run', '运行消息与行意见');
  return null;
}
