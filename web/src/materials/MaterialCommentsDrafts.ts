import { useCallback } from 'react';
import { ApiError } from '../api';
import { createDraftStore, persistDraft, record, sameDraftValue, useDraftRevision, useDraftScope, useDraftWork, type DraftEntry, type DraftScope } from '../drafts/store';
import { useLabWork } from '../labActivity';
import type { MaterialCommentExcerpt } from '../evidence/MaterialExcerpt';
import type { MaterialEvidenceRef } from '../evidence/types';
import { materialCommentAnchorKey, type MaterialCommentAnchor, type MaterialCommentCreate, type MaterialCommentReply, type MaterialCommentSetStatus } from './MaterialCommentsTypes';
import type { MaterialRef } from './types';

export type MaterialCommentSeed = { excerpt: MaterialCommentExcerpt | null; text: string };
export type MaterialCommentReplyDraft = { text: string; suggestResolve: boolean };
export type MaterialCommentDecisionDraft = { action: 'resolve' | 'reopen'; text: string; expectedVersion: string };
type Command<T> = T & { command_id: string };
type PendingStage = { stage: 'prepared' | 'unconfirmed' };
/** 首次发送前保存完整原请求，重试不另造身份或更换锚点。 */
export type MaterialCommentPending = PendingStage & (
  | { operation: 'create'; body: Command<MaterialCommentCreate> }
  | { operation: 'reply'; body: Command<MaterialCommentReply> }
  | { operation: 'resolve' | 'reopen'; body: Command<MaterialCommentSetStatus> }
);
export type MaterialCommentsDraft = {
  compose: MaterialCommentSeed | null;
  replies: Record<string, MaterialCommentReplyDraft>;
  decisions: Record<string, MaterialCommentDecisionDraft>;
  pending: MaterialCommentPending | null;
};
const EMPTY: MaterialCommentsDraft = { compose: null, replies: {}, decisions: {}, pending: null };
const decimal = (value: unknown) => typeof value === 'string' && /^(0|[1-9]\d*)$/.test(value);
const validMaterial = (value: unknown): value is MaterialRef => record(value) && typeof value.material_id === 'string' && decimal(value.version);
function validReference(value: unknown): value is MaterialEvidenceRef {
  if (!record(value) || !record(value.owner) || typeof value.owner.project_id !== 'string' || typeof value.owner.conversation_id !== 'string'
    || !validMaterial(value.material) || typeof value.content_digest !== 'string'
    || !['captured_file', 'authoritative_inline_record'].includes(String(value.integrity_origin)) || !record(value.location)) return false;
  const at = value.location;
  return decimal(at.start_byte) && decimal(at.end_byte) && (at.kind === 'text_span'
    || at.kind === 'pdf_page_text' && Number.isSafeInteger(at.page) && Number(at.page) > 0
      && typeof at.extractor_id === 'string' && typeof at.configuration_id === 'string' && typeof at.text_digest === 'string');
}
const validExcerpt = (value: unknown) => record(value) && typeof value.text === 'string' && typeof value.label === 'string' && validReference(value.reference);
function validAnchor(value: unknown): value is MaterialCommentAnchor {
  return record(value) && (value.kind === 'excerpt' && validReference(value.reference) || value.kind === 'material_version' && validMaterial(value.material));
}
function validPending(value: unknown): value is MaterialCommentPending {
  if (!record(value) || !['prepared', 'unconfirmed'].includes(String(value.stage)) || !record(value.body) || typeof value.body.command_id !== 'string') return false;
  const body = value.body;
  if (value.operation === 'create') return validAnchor(body.anchor) && typeof body.text === 'string';
  if (typeof body.thread_id !== 'string' || !decimal(body.expected_version)) return false;
  if (value.operation === 'reply') return typeof body.text === 'string' && typeof body.suggest_resolve === 'boolean';
  return (value.operation === 'resolve' && body.status === 'resolved' || value.operation === 'reopen' && body.status === 'open') && typeof body.note === 'string';
}

const drafts = createDraftStore('material_comments', EMPTY, (value): value is MaterialCommentsDraft => record(value)
  && (value.compose === null || record(value.compose) && typeof value.compose.text === 'string' && (value.compose.excerpt === null || validExcerpt(value.compose.excerpt)))
  && record(value.replies) && Object.values(value.replies).every(item => record(item) && typeof item.text === 'string' && typeof item.suggestResolve === 'boolean')
  && record(value.decisions) && Object.values(value.decisions).every(item => record(item) && ['resolve', 'reopen'].includes(String(item.action)) && typeof item.text === 'string' && decimal(item.expectedVersion))
  && (value.pending === null || validPending(value.pending)),
value => !value.compose && !Object.values(value.replies).some(item => item.text.length || item.suggestResolve) && !Object.keys(value.decisions).length && !value.pending);

function requestKey(material: MaterialRef, pending: MaterialCommentPending) {
  return JSON.stringify([material.material_id, material.version, 'command', pending.body.command_id]);
}
function pendingOf(entry: DraftEntry): MaterialCommentPending | null {
  const own = (entry.value as MaterialCommentsDraft).pending;
  const conflict = (entry.conflict?.value as MaterialCommentsDraft | null | undefined)?.pending;
  const saved = (entry.saved as MaterialCommentsDraft).pending;
  const pending = own ?? conflict ?? null;
  if (!pending) return null;
  const uncertain = [conflict, saved].find(item => item?.stage === 'unconfirmed' && item.operation === pending.operation && sameDraftValue(item.body, pending.body));
  return uncertain ? { ...pending, stage: 'unconfirmed' as const } : pending;
}
function materialRequests(state: DraftScope, material: MaterialRef, mainKey: string) {
  const entries = [...state.entries.values()].flatMap(entry => {
    if (entry.kind !== 'material_comments') return [];
    const pending = pendingOf(entry); if (!pending) return [];
    let parts: unknown; try { parts = JSON.parse(entry.key); } catch { return []; }
    return Array.isArray(parts) && parts.length === 4 && parts[0] === material.material_id && parts[1] === material.version
      && parts[2] === 'command' && parts[3] === pending.body.command_id ? [{ key: entry.key, pending }] : [];
  }).sort((left, right) => left.key.localeCompare(right.key));
  const primary = [...state.entries.values()].find(entry => entry.kind === 'material_comments' && entry.key === mainKey);
  const previous = primary ? pendingOf(primary) : null;
  if (previous && !entries.some(entry => entry.pending.body.command_id === previous.body.command_id)) entries.unshift({ key: mainKey, pending: previous });
  return entries;
}

/** 普通草稿按材料版保存；每个原命令使用独立key，另一窗口的草稿选择不能替换它。 */
export function useMaterialCommentsDraft(projectId: string, conversationId: string | undefined, material: MaterialRef) {
  const scope = JSON.stringify([projectId, conversationId ?? 'default']);
  const key = JSON.stringify([material.material_id, material.version]);
  const main = drafts.useValue(scope, key); const state = useDraftScope(scope);
  const requests = materialRequests(state, material, key); const pending = requests[0]?.pending ?? null;
  const value = { ...main, pending };
  const update = useCallback((change: (draft: MaterialCommentsDraft) => MaterialCommentsDraft) => drafts.update(scope, change, key), [scope, key]);
  const get = useCallback(() => ({ ...drafts.get(scope, key), pending: materialRequests(state, material, key)[0]?.pending ?? null }), [scope, key, state, material.material_id, material.version]);
  const commandKey = useCallback((request: MaterialCommentPending) => requestKey(material, request), [material.material_id, material.version]);
  const persist = useCallback(async (pending: MaterialCommentPending) => {
    const commandKey = requestKey(material, pending); const previous = materialRequests(state, material, key).find(entry => entry.key === commandKey)?.pending ?? drafts.get(scope, commandKey).pending;
    if (previous && (previous.operation !== pending.operation || !sameDraftValue(previous.body, pending.body))) throw new ApiError('material_comment_draft_changed', '这份评论已有未确认的原请求，请先处理该请求。', 409);
    const frozen = previous?.stage === 'unconfirmed' ? { ...pending, stage: 'unconfirmed' as const } : pending;
    drafts.update(scope, () => ({ ...EMPTY, pending: frozen }), commandKey);
    await persistDraft(scope, 'material_comments', commandKey);
    const saved = drafts.get(scope, commandKey).pending;
    if (!saved || !sameDraftValue(saved, frozen)) throw new ApiError('material_comment_draft_changed', '评论请求在保存期间发生变化，请核对本机草稿。', 409);
    // 早期同材料key的原请求只在独立命令key保存成功后迁移。
    drafts.update(scope, current => current.pending?.operation === pending.operation && sameDraftValue(current.pending.body, pending.body) ? { ...current, pending: null } : current, key);
    return saved;
  }, [scope, key, state, material.material_id, material.version]);
  const clearPending = useCallback((pending: MaterialCommentPending) => {
    drafts.update(scope, current => current.pending?.operation === pending.operation && sameDraftValue(current.pending.body, pending.body) ? EMPTY : current, requestKey(material, pending));
    drafts.update(scope, current => current.pending?.operation === pending.operation && sameDraftValue(current.pending.body, pending.body) ? { ...current, pending: null } : current, key);
  }, [scope, key, material.material_id, material.version]);
  const consume = useCallback((pending: MaterialCommentPending) => {
    clearPending(pending);
    drafts.update(scope, current => {
      if (current.pending && (current.pending.operation !== pending.operation || !sameDraftValue(current.pending.body, pending.body))) return current;
      let next = { ...current, pending: null };
      if (pending.operation === 'create' && current.compose) {
        const anchor: MaterialCommentAnchor = current.compose.excerpt ? { kind: 'excerpt', reference: current.compose.excerpt.reference } : { kind: 'material_version', material };
        if (current.compose.text === pending.body.text && materialCommentAnchorKey(anchor) === materialCommentAnchorKey(pending.body.anchor)) next = { ...next, compose: null };
      } else if (pending.operation === 'reply') {
        const reply = current.replies[pending.body.thread_id];
        if (reply?.text === pending.body.text && reply.suggestResolve === pending.body.suggest_resolve) { const replies = { ...current.replies }; delete replies[pending.body.thread_id]; next = { ...next, replies }; }
      } else if (pending.operation === 'resolve' || pending.operation === 'reopen') {
        const decision = current.decisions[pending.body.thread_id];
        if (decision?.action === pending.operation && decision.text === pending.body.note && decision.expectedVersion === pending.body.expected_version) { const decisions = { ...current.decisions }; delete decisions[pending.body.thread_id]; next = { ...next, decisions }; }
      }
      return next;
    }, key);
  }, [scope, key, material.material_id, material.version, clearPending]);
  return { scope, key, value, get, update, persist, clearPending, consume, commandKey, commandKeyPrefix: `${key.slice(0, -1)},"command",`,
    pendingKey: requests[0]?.key, pendingCount: requests.length, hasUnconfirmed: requests.some(entry => entry.pending.stage === 'unconfirmed') };
}
export type MaterialCommentsDraftState = ReturnType<typeof useMaterialCommentsDraft>;

export function MaterialCommentsDraftWork() {
  useDraftWork('material_comments', '材料片段评论');
  useDraftRevision();
  // 未打开的原请求已持久保存。到原材料入口后由它自己接管未决锁，避免重开页面后无法导航到该入口。
  useLabWork('已保存的材料评论原请求待继续', 'draft', drafts.entries().some(entry => !!entry.value.pending));
  return null;
}
