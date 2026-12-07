import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { useLatest } from '../chat/useCommand';
import { materialCommentAnchorMaterial, type MaterialCommentPage, type MaterialCommentThreadView } from './MaterialCommentsTypes';
import type { MaterialRef } from './types';

function newest(previous: MaterialCommentThreadView | undefined, next: MaterialCommentThreadView) {
  return previous && BigInt(previous.thread.version) > BigInt(next.thread.version) ? previous : next;
}

/** 分页只读取用户已经展开的范围；通知可直接读取准确线程。 */
export function useMaterialCommentsQueries({ api, projectId, material, connected, visible, focusThreadId, focusThreadRequest, enabled = true, onFailure }: {
  api: ApiClient; projectId: string; material: MaterialRef; connected: boolean; visible: boolean;
  focusThreadId?: string | null; focusThreadRequest?: number; enabled?: boolean; onFailure: (error: ApiError) => void;
}) {
  const [page, setPage] = useState<MaterialCommentPage | null>(null); const [extra, setExtra] = useState<Record<string, MaterialCommentThreadView>>({});
  const [loading, setLoading] = useState(false); const [moreLoading, setMoreLoading] = useState(false);
  const [error, setError] = useState(''); const [focusError, setFocusError] = useState(''); const [moreError, setMoreError] = useState('');
  const [retry, setRetry] = useState(0); const [statsStale, setStatsStale] = useState(false);
  const generation = useRef(0); const pages = useRef(1); const inFlight = useRef(false); const failed = useRef(false);
  const apiRef = useLatest(api); const failure = useLatest(onFailure); const latestPage = useLatest(page); const polling = useLatest(enabled);
  const scope = JSON.stringify([projectId, api.conversationId ?? 'default', material.material_id, material.version]);
  const check = useCallback((view: MaterialCommentThreadView, expectedThread?: string) => {
    const source = view.thread.source; const anchor = materialCommentAnchorMaterial(view.thread.anchor);
    if (source.project_id !== projectId || (api.conversationId && source.conversation_id !== api.conversationId)
      || source.material.material_id !== material.material_id || source.material.version !== material.version
      || anchor.material_id !== material.material_id || anchor.version !== material.version
      || (view.thread.anchor.kind === 'excerpt' ? !view.thread.excerpt : view.thread.excerpt !== null)
      || (expectedThread && view.thread.thread_id !== expectedThread)) throw new ApiError('material_comment_scope_mismatch', '返回的评论不属于这个保存版本，请重新读取。', 409);
    return view;
  }, [projectId, api.conversationId, material.material_id, material.version]);
  const keep = useCallback((view: MaterialCommentThreadView) => setExtra(current => ({ ...current, [view.thread.thread_id]: newest(current[view.thread.thread_id], view) })), []);

  const reload = useCallback(async () => {
    const current = generation.current; const client = apiRef.current.materialComments(projectId);
    let result = await client.list(material);
    for (let index = 1; index < pages.current && result.next_after; index++) {
      const next = await client.list(material, result.next_after);
      result = { ...next, items: [...result.items, ...next.items] };
    }
    if (result.material.material_id !== material.material_id || result.material.version !== material.version) throw new ApiError('material_comment_scope_mismatch', '评论列表与当前保存版本不一致，请重新读取。', 409);
    result.items.forEach(item => check(item));
    if (current === generation.current) {
      setPage(result); setError(''); setMoreError(''); setStatsStale(false);
      setExtra(previous => Object.fromEntries(Object.entries(previous).filter(([id, item]) => !result.items.some(view => view.thread.thread_id === id && BigInt(view.thread.version) >= BigInt(item.thread.version)))));
    }
    return result;
  }, [apiRef, projectId, material.material_id, material.version, check]);

  const readList = useCallback(async () => {
    const current = generation.current;
    if (inFlight.current) return;
    inFlight.current = true; setLoading(true);
    try { await reload(); failed.current = false; }
    catch (error) { if (current === generation.current) { failed.current = true; const next = asApiError(error); setError(next.message); failure.current(next); } }
    finally { if (current === generation.current) { inFlight.current = false; setLoading(false); } }
  }, [scope, api, connected, visible, retry, reload, failure]);

  useEffect(() => {
    ++generation.current; failed.current = false; inFlight.current = false;
    if (connected && visible) setMoreLoading(false);
    return () => { ++generation.current; inFlight.current = false; };
  }, [readList, connected, visible]);

  usePushDrivenRefresh({
    enabled: connected && visible,
    scopeKey: readList,
    onRefresh: readList,
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 600,
    liveFallbackMs: 45_000,
    fallbackMs: 8_000,
    shouldAutoRefresh: () => !failed.current && polling.current,
  });

  const focusEpoch = useRef(0);
  const focusBusy = useRef(false);
  const focusFailed = useRef(false);
  const readFocusThread = useCallback(async () => {
    if (!focusThreadId || focusBusy.current) return;
    const expectedFocus = focusEpoch.current;
    const current = generation.current;
    focusBusy.current = true;
    try {
      const value = check(await api.materialComments(projectId).read(focusThreadId), focusThreadId);
      if (expectedFocus === focusEpoch.current && current === generation.current) {
        keep(value); setFocusError(''); focusFailed.current = false;
      }
    } catch (error) {
      if (expectedFocus === focusEpoch.current && current === generation.current) {
        focusFailed.current = true; const next = asApiError(error); setFocusError(next.message); failure.current(next);
      }
    } finally { focusBusy.current = false; }
  }, [scope, api, projectId, connected, visible, focusThreadId, focusThreadRequest, retry, check, keep, failure]);

  useEffect(() => {
    focusEpoch.current += 1;
    focusBusy.current = false;
    focusFailed.current = false;
    if (connected && visible && focusThreadId) setFocusError('');
    return () => { focusEpoch.current += 1; focusBusy.current = false; };
  }, [readFocusThread, connected, visible, focusThreadId]);

  usePushDrivenRefresh({
    enabled: connected && visible && !!focusThreadId,
    scopeKey: readFocusThread,
    onRefresh: readFocusThread,
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 600,
    liveFallbackMs: 45_000,
    fallbackMs: 8_000,
    refreshOnFocus: false,
    shouldAutoRefresh: () => !focusFailed.current && polling.current,
  });

  async function more() {
    const previous = latestPage.current;
    if (!connected || inFlight.current || moreLoading || !previous?.next_after) return;
    const current = generation.current; inFlight.current = true; setMoreLoading(true); setMoreError('');
    try {
      const next = await apiRef.current.materialComments(projectId).list(material, previous.next_after);
      if (next.material.material_id !== material.material_id || next.material.version !== material.version) throw new ApiError('material_comment_scope_mismatch', '下一页评论不属于这个保存版本。', 409);
      next.items.forEach(item => check(item));
      if (current !== generation.current) return;
      pages.current++;
      setPage(value => value ? { ...next, items: [...value.items, ...next.items.filter(item => !value.items.some(prior => prior.thread.thread_id === item.thread.thread_id))] } : next);
    } catch (error) { if (current === generation.current) { const next = asApiError(error); setMoreError(next.message); failure.current(next); } }
    finally { if (current === generation.current) { inFlight.current = false; setMoreLoading(false); } }
  }
  const readThread = useCallback(async (threadId: string) => {
    const current = generation.current;
    const result = check(await apiRef.current.materialComments(projectId).read(threadId), threadId);
    if (current === generation.current) keep(result);
    return result;
  }, [apiRef, projectId, check, keep]);
  function refresh() { setRetry(value => value + 1); }
  function accept(view: MaterialCommentThreadView) { check(view); keep(view); setStatsStale(true); ++generation.current; refresh(); }
  const items = useMemo(() => {
    const values = new Map((page?.items ?? []).map(view => [view.thread.thread_id, view]));
    Object.values(extra).forEach(view => values.set(view.thread.thread_id, newest(values.get(view.thread.thread_id), view)));
    return [...values.values()];
  }, [page, extra]);
  return { page, items, loading, moreLoading, error, focusError, moreError, statsStale, refresh, reload, more, readThread, accept };
}
