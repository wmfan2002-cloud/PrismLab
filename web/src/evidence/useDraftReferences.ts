import { createDraftStore, record, sameDraftValue, useDraftWork } from '../drafts/store';
import type { ResourceReference } from '../resources/types';
import { boundMentions, editMentionPicks, rememberMentionText, type ComposerTextEdit, type MemberMentionPick, type MentionHistory } from '../chat/mentions';
import type { WorkspaceFileReference } from '../files/types';
import { evidenceKey, isValidNormalizedPdfBbox, type EvidenceDraft } from './types';

/** `members` are the @ picks; only those whose `@label` is still in the text travel with the message. */
export type DraftReferences = { evidence: EvidenceDraft[]; resources: ResourceReference[]; members?: MemberMentionPick[]; mention_history?: MentionHistory; files?: WorkspaceFileReference[] };
const EMPTY: DraftReferences = { evidence: [], resources: [] };
export function validDraftReferences(value: unknown): value is DraftReferences {
  return record(value) && Array.isArray(value.evidence) && Array.isArray(value.resources)
    && value.evidence.every(item => record(item) && typeof item.title === 'string' && typeof item.preview === 'string' && record(item.reference) && record(item.reference.owner) && typeof item.reference.owner.project_id === 'string' && typeof item.reference.owner.conversation_id === 'string' && record(item.reference.material) && typeof item.reference.material.material_id === 'string' && typeof item.reference.material.version === 'string' && record(item.reference.location) && typeof item.reference.location.kind === 'string' && typeof item.reference.content_digest === 'string' && (item.reference.location.kind !== 'pdf_page_text' || item.reference.location.bbox === undefined || item.reference.location.bbox === null || isValidNormalizedPdfBbox(item.reference.location.bbox)))
    && value.resources.every(item => record(item) && typeof item.name === 'string' && typeof item.kind === 'string' && typeof item.source === 'string')
    && (value.members === undefined || Array.isArray(value.members) && value.members.every(validMemberPick))
    && (value.mention_history === undefined || Array.isArray(value.mention_history) && value.mention_history.every(item => record(item) && typeof item.text === 'string' && Array.isArray(item.members) && item.members.every(validMemberPick)))
    && (value.files === undefined || Array.isArray(value.files) && value.files.every(item => record(item) && typeof item.path === 'string' && (item.line === undefined || Number.isSafeInteger(item.line) && Number(item.line) > 0) && (item.end_line === undefined || Number.isSafeInteger(item.end_line) && Number(item.end_line) > 0)));
}
function validMemberPick(item: unknown) { return record(item) && typeof item.instance_id === 'string' && typeof item.label === 'string' && (item.source === undefined || record(item.source) && Number.isSafeInteger(item.source.start) && Number(item.source.start) >= 0 && Number.isSafeInteger(item.source.end) && Number(item.source.end) > Number(item.source.start)); }
const drafts = createDraftStore('references', EMPTY, validDraftReferences, value => !value.evidence.length && !value.resources.length && !value.members?.length && !value.files?.length && !value.mention_history?.some(item => item.members.length));
function put(key: string, value: DraftReferences) { drafts.update(key, () => value); }
export const resourceReferenceKey = (value: ResourceReference) => JSON.stringify([value.source, value.kind, value.resource_id, value.version, value.project_id, value.conversation_id, value.task_id, value.run_id, value.attempt_id, value.name]);
export const fileReferenceKey = (value: WorkspaceFileReference) => JSON.stringify([value.path.replace(/\\/g, '/'), value.line ?? null, value.end_line ?? null]);
export function trimmedDraftReferences(value: DraftReferences, text: string): DraftReferences {
  const shift = text.length - text.trimStart().length;
  const members = boundMentions(text, value.members ?? []).map(item => ({ ...item, source: { start: item.source!.start - shift, end: item.source!.end - shift } }));
  return { ...value, members: boundMentions(text.trim(), members), mention_history: undefined };
}

/** Attachment identities restore with the unsent text, keeping their exact owner and material/resource version. */
export function useDraftReferences(key: string) {
  const value = drafts.useValue(key);
  return { value, ...draftReferenceActions(() => drafts.get(key), next => put(key, next)) };
}

/** The queue editor uses the same attachment rules without replacing the main draft. */
export function draftReferenceActions(read: () => DraftReferences, write: (value: DraftReferences) => void) {
  return {
    replace(next: DraftReferences) { write(next); },
    clear(expected?: DraftReferences) { if (expected === undefined || sameDraftValue(read(), expected)) write(EMPTY); },
    add(item: EvidenceDraft) {
      const current = read();
      if (current.evidence.some(value => evidenceKey(value.reference) === evidenceKey(item.reference))) return true;
      if (current.evidence.length >= 8) return false;
      write({ ...current, evidence: [...current.evidence, item] }); return true;
    },
    addResource(item: ResourceReference) {
      const current = read();
      if (current.resources.some(value => resourceReferenceKey(value) === resourceReferenceKey(item))) return true;
      if (current.resources.length >= 16) return false;
      write({ ...current, resources: [...current.resources, item] }); return true;
    },
    remove(id: string) { const current = read(); write({ ...current, evidence: current.evidence.filter(value => evidenceKey(value.reference) !== id) }); },
    removeResource(id: string) { const current = read(); write({ ...current, resources: current.resources.filter(value => resourceReferenceKey(value) !== id) }); },
    addFile(item: WorkspaceFileReference) {
      const current = read(); const files = current.files ?? [];
      if (files.some(value => fileReferenceKey(value) === fileReferenceKey(item))) return true;
      if (files.length >= 16) return false;
      write({ ...current, files: [...files, item] }); return true;
    },
    removeFile(id: string) { const current = read(); write({ ...current, files: current.files?.filter(value => fileReferenceKey(value) !== id) }); },
    /**
     * Records a pick in `text`, the draft with the new `@label`. Picks whose name is no longer written are dropped first,
     * so they neither count toward the limit nor come back later. A member picked again keeps one entry, moved last as the
     * latest pick and under the label now written in the text.
     */
    addMember(item: MemberMentionPick, text: string, previousText = text) {
      const current = read(); const members = editMentionPicks(previousText, text, current.members ?? []).filter(value => value.instance_id !== item.instance_id);
      if (members.length >= 16) return false;
      const next = boundMentions(text, [...members, item]);
      const history = rememberMentionText(rememberMentionText(current.mention_history, previousText, boundMentions(previousText, current.members ?? [])), text, next);
      write({ ...current, members: next, mention_history: history }); return true;
    },
    /** Cut/replace shifts or removes exact spans. Native undo/redo restores the corresponding saved pick identity. */
    pruneMembers(text: string, previousText = text, edit?: ComposerTextEdit) {
      const current = read(); const members = current.members ?? [];
      if (!members.length && !current.mention_history?.length) return;
      const history = rememberMentionText(current.mention_history, previousText, boundMentions(previousText, members));
      const undo = edit?.inputType === 'historyUndo' || edit?.inputType === 'historyRedo';
      const saved = undo ? [...history].reverse().find(item => item.text === text) : undefined;
      const kept = saved ? boundMentions(text, saved.members) : editMentionPicks(previousText, text, members, edit);
      write({ ...current, members: kept, mention_history: rememberMentionText(history, text, kept) });
    },
    removeMember(instanceId: string) { const current = read(); write({ ...current, members: (current.members ?? []).filter(value => value.instance_id !== instanceId), mention_history: current.mention_history?.map(item => ({ ...item, members: item.members.filter(value => value.instance_id !== instanceId) })) }); },
  };
}
export function DraftReferencesWork() {
  useDraftWork('references', '资料与资源引用');
  return null;
}
