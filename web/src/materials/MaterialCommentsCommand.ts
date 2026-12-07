import { useEffect, useRef, useState } from 'react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { useLabWork } from '../labActivity';
import { sameDraftValue } from '../drafts/store';
import { useCommand, useLatest } from '../chat/useCommand';
import { materialCommentAnchorKey, materialCommentAnchorMaterial, type MaterialCommentThreadView } from './MaterialCommentsTypes';
import type { MaterialCommentPending, MaterialCommentsDraftState } from './MaterialCommentsDrafts';
import type { MaterialRef } from './types';

/** 一个准确材料版本拥有原提交；草稿保存与评论写入分别确认。 */
export function useMaterialCommentsCommand({ api, projectId, material, draft, onAccepted, onFailure }: {
  api: ApiClient; projectId: string; material: MaterialRef; draft: MaterialCommentsDraftState;
  onAccepted: (view: MaterialCommentThreadView) => void; onFailure: (error: ApiError) => void;
}) {
  const command = useCommand(onFailure); const apiRef = useLatest(api); const accepted = useLatest(onAccepted); const failure = useLatest(onFailure);
  const [preparing, setPreparing] = useState(false); const [preparationError, setPreparationError] = useState('');
  const [active, setActive] = useState<MaterialCommentPending | null>(null);
  const preparationFlight = useRef(false); const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const frozen = active ?? draft.value.pending;
  const locked = preparing || command.locked || frozen?.stage === 'unconfirmed' || draft.hasUnconfirmed;
  useLabWork('正在保存材料评论原请求', 'pending', preparing);
  useLabWork('材料评论原请求待确认', 'uncertain', frozen?.stage === 'unconfirmed' || draft.hasUnconfirmed);

  async function send(pending: MaterialCommentPending) {
    if (preparationFlight.current || command.busy || command.uncertain) return;
    const existing = draft.get().pending;
    if (existing && (existing.operation !== pending.operation || !sameDraftValue(existing.body, pending.body))) return;
    const conversationId = api.conversationId;
    let ambiguous = pending.stage === 'unconfirmed';
    preparationFlight.current = true; setPreparing(true); setPreparationError(''); command.clear();
    try {
      // 先保存冻结正文，再保存“待确认”标记；两者完成后才允许首次 HTTP 写入。
      if (pending.stage === 'prepared') await draft.persist(pending);
      const original = await draft.persist({ ...pending, stage: 'unconfirmed' });
      if (!mounted.current) return;
      setActive(original);
      command.execute(async () => {
        try {
          const connection = apiRef.current;
          if (connection.conversationId !== conversationId) throw new ApiError('material_comment_scope_changed', '原评论所属对话已变化，请回到原材料入口继续。', 409);
          const client = connection.materialComments(projectId);
          const result = original.operation === 'create' ? await client.create(original.body)
            : original.operation === 'reply' ? await client.reply(original.body) : await client.setStatus(original.body);
          const source = result.thread.source; const anchor = materialCommentAnchorMaterial(result.thread.anchor);
          if (source.project_id !== projectId || (conversationId && source.conversation_id !== conversationId)
            || source.material.material_id !== material.material_id || source.material.version !== material.version
            || anchor.material_id !== material.material_id || anchor.version !== material.version
            || (result.thread.anchor.kind === 'excerpt' ? !result.thread.excerpt : result.thread.excerpt !== null)
            || (original.operation === 'create' ? materialCommentAnchorKey(result.thread.anchor) !== materialCommentAnchorKey(original.body.anchor) : result.thread.thread_id !== original.body.thread_id)) {
            throw new ApiError('material_comment_response_mismatch', '原请求的返回对象与这个材料评论不一致，保留原请求等待核对。');
          }
          return result;
        } catch (error) {
          const next = asApiError(error);
          ambiguous = next.uncertain || ambiguous && (next.status === 401 || next.status === 403);
          if (!ambiguous) { draft.clearPending(original); if (mounted.current) setActive(null); }
          throw next;
        }
      }, result => {
        draft.consume(original);
        if (mounted.current) { setActive(null); setPreparationError(''); accepted.current(result); }
      });
    } catch (error) {
      const next = asApiError(error);
      if (mounted.current) { setPreparationError(`${pending.stage === 'prepared' ? '原请求尚未开始发送' : '继续原请求前的本机保存未完成'}：${next.message}`); failure.current(next); }
    } finally {
      preparationFlight.current = false;
      if (mounted.current) setPreparing(false);
    }
  }
  function resume() {
    if (preparationFlight.current || command.busy) return;
    if (command.uncertain || active) { void command.retry(); return; }
    const pending = draft.get().pending;
    if (pending) void send(pending);
  }
  function restorePrepared() {
    const pending = draft.get().pending;
    if (pending?.stage !== 'prepared' || active || preparationFlight.current || command.locked) return;
    draft.clearPending(pending); setPreparationError(''); command.clear();
  }
  return { command, submit: send, resume, restorePrepared, preparationError, frozen, locked, busy: preparing || command.busy, preparing };
}
