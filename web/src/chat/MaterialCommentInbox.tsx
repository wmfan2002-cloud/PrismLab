import { useEffect, useRef, useState } from 'react';
import { ArrowLeft, ChevronRight, MessageCircle, RefreshCw } from 'lucide-react';
import { ApiClient, asApiError, type ApiError } from '../api';
import { Button, EmptyState, IconButton, InlineLoading, Notice } from '../ui';
import type { MaterialCommentPendingPage } from '../materials/MaterialCommentsTypes';
import { formatMaterialTime, materialAuthorLabel } from '../materials/presentation';
import type { MaterialRef } from '../materials/types';
import type { AgentInstance } from './types';
import { useLatest } from './useCommand';

/** Open threads across saved versions of this conversation; opening a row never creates a Run. */
export default function MaterialCommentInbox({ api, projectId, instances, connected, active, expectedCount, disabled, onBack, onOpen, onFailure }: {
  api: ApiClient; projectId: string; instances: AgentInstance[]; connected: boolean; active: boolean; expectedCount: number; disabled: boolean;
  onBack: () => void; onOpen: (material: MaterialRef, threadId: string) => void; onFailure: (error: ApiError) => void;
}) {
  const [page, setPage] = useState<MaterialCommentPendingPage | null>(null); const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false); const [error, setError] = useState(''); const [retry, setRetry] = useState(0);
  const generation = useRef(0); const failure = useLatest(onFailure);
  useEffect(() => {
    if (!connected || !active) return;
    const request = ++generation.current; setLoading(true); setLoadingMore(false); setError('');
    api.materialComments(projectId).pending().then(value => { if (generation.current === request) setPage(value); })
      .catch(failed => { if (generation.current === request) { const next = asApiError(failed); setError(next.message); failure.current(next); } })
      .finally(() => { if (generation.current === request) setLoading(false); });
    return () => { generation.current++; };
  }, [api, projectId, connected, active, expectedCount, retry, failure]);
  function loadMore() {
    if (!page?.next_after || !connected || !active || loading || loadingMore) return;
    const request = generation.current; setLoadingMore(true); setError('');
    api.materialComments(projectId).pending(page.next_after).then(value => {
      if (generation.current !== request) return;
      setPage(current => {
        const items = new Map(current?.items.map(item => [item.thread.thread_id, item]) ?? []);
        value.items.forEach(item => items.set(item.thread.thread_id, item));
        return { ...value, items: [...items.values()] };
      });
    }).catch(failed => { if (generation.current === request) { const next = asApiError(failed); setError(next.message); failure.current(next); } })
      .finally(() => { if (generation.current === request) setLoadingMore(false); });
  }
  return <section className="material-comment-inbox" aria-label="本对话未解决的材料讨论">
    <header><Button size="sm" variant="quiet" icon={<ArrowLeft size={14}/>} disabled={disabled} onClick={onBack}>返回资料</Button><IconButton label="刷新未解决讨论" icon={<RefreshCw size={15}/>} busy={loading} disabled={!connected || !active || loading || loadingMore} onClick={() => setRetry(value => value + 1)}/></header>
    <h3>未解决讨论 <span>{page?.total ?? expectedCount}</span></h3>
    {!connected && <Notice compact tone="warning">连接中断，已载入的讨论保留。</Notice>}
    {error && <Notice compact tone="error" role="alert">讨论列表未读完：{error}<Button size="sm" disabled={!connected || !active || loading || loadingMore} onClick={() => setRetry(value => value + 1)}>重新读取</Button></Notice>}
    {loading && !page && <InlineLoading>正在读取未解决讨论…</InlineLoading>}
    {page && page.items.length > 0 && <ul>{page.items.map(view => {
      const thread = view.thread; const latest = thread.events[thread.events.length - 1];
      return <li key={thread.thread_id}><button type="button" disabled={disabled || !connected} onClick={() => onOpen(thread.source.material, thread.thread_id)}>
        <span className="material-comment-inbox-title"><MessageCircle size={15} aria-hidden/><strong>{thread.source.title}</strong><ChevronRight size={15} aria-hidden/></span>
        <span className="material-comment-inbox-location">保存版本 v{thread.source.material.version} · {thread.location_label}{view.latest_material_version !== thread.source.material.version && <> · 最新为 v{view.latest_material_version}</>}</span>
        {latest && <><span className="material-comment-inbox-preview">{latest.text}</span><span className="material-comment-inbox-actor">{materialAuthorLabel(latest.actor, instances)} · {formatMaterialTime(latest.actor.at_ms)}</span></>}
      </button></li>;
    })}</ul>}
    {page && !page.items.length && !loading && !error && <EmptyState compact icon={<MessageCircle size={27}/>} title="材料讨论都已解决">新的评论会显示在对应保存版本和聊天中。</EmptyState>}
    {page && <footer><span>已载入 {page.items.length} / {page.total} 条讨论</span>{page.next_after && <Button size="sm" disabled={!connected || !active || loading || loadingMore} busy={loadingMore} onClick={loadMore}>加载更多讨论</Button>}</footer>}
  </section>;
}
