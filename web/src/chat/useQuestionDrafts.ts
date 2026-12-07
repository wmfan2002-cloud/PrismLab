import { createDraftStore, record, sameDraftValue, useDraftWork } from '../drafts/store';
import type { NativeQuestionFormState } from './NativeQuestionFields';

export type QuestionDraft = { answer: string; form?: NativeQuestionFormState };
type QuestionMemory = { drafts: Record<string, QuestionDraft>; collapsed: string[] };
const EMPTY: QuestionMemory = { drafts: {}, collapsed: [] };
const memories = createDraftStore('questions', EMPTY, (value): value is QuestionMemory => record(value) && record(value.drafts) && Array.isArray(value.collapsed) && value.collapsed.every(id => typeof id === 'string')
  && Object.values(value.drafts).every(draft => record(draft) && typeof draft.answer === 'string' && (draft.form === undefined || record(draft.form) && Number.isInteger(draft.form.page) && Number(draft.form.page) >= 0 && record(draft.form.other) && Object.values(draft.form.other).every(other => record(other) && typeof other.active === 'boolean' && typeof other.text === 'string'))), value => !Object.keys(value.drafts).length && !value.collapsed.length);
function update(key: string, change: (current: QuestionMemory) => QuestionMemory) {
  memories.update(key, change);
}
export function hasQuestionDraft(value?: QuestionDraft) {
  return !!value && (!!value.answer || !!value.form?.page || Object.values(value.form?.other ?? {}).some(other => other.active || !!other.text));
}

/** Answers and questionnaire progress are restored from this conversation's private drafts. */
export function useQuestionDrafts(key: string) {
  const state = memories.useValue(key);
  return {
    ...state,
    answer(id: string, answer: string) { update(key, current => ({ ...current, drafts: { ...current.drafts, [id]: { ...current.drafts[id], answer } } })); },
    form(id: string, form: NativeQuestionFormState) { update(key, current => ({ ...current, drafts: { ...current.drafts, [id]: { answer: current.drafts[id]?.answer ?? '', form } } })); },
    clear(id: string) { update(key, current => { const drafts = { ...current.drafts }; delete drafts[id]; return { ...current, drafts }; }); },
    submitted(id: string, expected: QuestionDraft | undefined) { update(key, current => { if (!sameDraftValue(current.drafts[id], expected)) return current; const drafts = { ...current.drafts }; delete drafts[id]; return { ...current, drafts }; }); },
    collapse(id: string) { update(key, current => current.collapsed.includes(id) ? current : { ...current, collapsed: [...current.collapsed, id] }); },
  };
}

/** Retained answers in another conversation remain visible to the existing exit review. */
export function QuestionDraftWork() {
  useDraftWork('questions', '问题答复草稿');
  return null;
}
