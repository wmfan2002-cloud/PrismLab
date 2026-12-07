import { createDraftStore, record, useDraftWork } from '../drafts/store';

type ReasonDraft = { reason: string };
const EMPTY: ReasonDraft = { reason: '' };
const drafts = createDraftStore('approvals', EMPTY, (value): value is ReasonDraft => record(value) && typeof value.reason === 'string', value => !value.reason);

/** Each refusal draft belongs to one approval in one conversation's private draft store. */
export function useApprovalDraft(scope: string, approvalId: string) {
  const value = drafts.useValue(scope, approvalId);
  return { value, current: () => drafts.get(scope, approvalId),
    write(reason: string) { drafts.update(scope, () => ({ reason }), approvalId); },
    submitted(expected: string) { drafts.update(scope, current => current.reason === expected ? EMPTY : current, approvalId); },
  };
}

export function ApprovalDraftWork() { useDraftWork('approvals', '拒绝理由草稿'); return null; }
