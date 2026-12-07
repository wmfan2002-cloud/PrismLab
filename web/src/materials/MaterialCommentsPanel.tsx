import { useCallback, useEffect, useRef, useState } from 'react';
import { MessageSquarePlus, RefreshCw } from 'lucide-react';
import { ApiError, asApiError, newId, type ApiClient } from '../api';
import { Button, InlineLoading, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import TechnicalDetails from '../chat/TechnicalDetails';
import { useLatest } from '../chat/useCommand';
import type { AgentInstance, WorkerCard } from '../chat/types';
import DraftSyncNotice from '../drafts/DraftSyncNotice';
import { useDraftReady } from '../drafts/store';
import type { MaterialCommentExcerpt } from '../evidence/MaterialExcerpt';
import { materialCommentAnchorKey, type MaterialCommentAnchor, type MaterialCommentThreadView } from './MaterialCommentsTypes';
import { useMaterialCommentsDraft, type MaterialCommentDecisionDraft, type MaterialCommentPending, type MaterialCommentReplyDraft, type MaterialCommentSeed } from './MaterialCommentsDrafts';
import { useMaterialCommentsCommand } from './MaterialCommentsCommand';
import { useMaterialCommentsQueries } from './MaterialCommentsQueries';
import MaterialCommentsThread from './MaterialCommentsThread';
import { MaterialCommentComposer, MaterialCommentDecisionForm, MaterialCommentReplyForm, commentTextBytes } from './MaterialCommentsForms';
import type { MaterialView } from './types';

export type MaterialCommentRequest = { id: string; excerpt: MaterialCommentExcerpt | null };
type Props = {
  api: ApiClient; projectId: string; material: MaterialView; instances?: AgentInstance[]; workers?: WorkerCard[];
  connected: boolean; disabled?: boolean; visible?: boolean; request?: MaterialCommentRequest | null; showVersionAction?: boolean;
  focusThreadId?: string | null; focusThreadRequest?: number; onOpenRun?: (taskId: string, runId: string) => void;
  onFailure: (error: ApiError) => void; onLockedChange?: (locked: boolean) => void;
};
type Filter = 'all' | 'open' | 'resolved';
const REPLY_EMPTY: MaterialCommentReplyDraft = { text: '', suggestResolve: false };

/** 只在固定与完整资料阅读中显式挂载，不改变其他只读预览消费者。 */
export default function MaterialCommentsPanel(props: Props) {
  return <ScopedMaterialCommentsPanel key={JSON.stringify([props.projectId, props.api.conversationId ?? 'default', props.material.material_id, props.material.version])} {...props}/>;
}

function ScopedMaterialCommentsPanel({ api, projectId, material, instances = [], workers = [], connected, disabled = false, visible = true, request, showVersionAction = true, focusThreadId, focusThreadRequest, onOpenRun, onFailure, onLockedChange }: Props) {
  const draft = useMaterialCommentsDraft(projectId, api.conversationId, material); const draftReady = useDraftReady(draft.scope, 'material_comments', draft.key);
  const [filter, setFilter] = useState<Filter>('all'); const [composeHidden, setComposeHidden] = useState(false); const [composeFocus, setComposeFocus] = useState<string | null>(null);
  const [nextSeed, setNextSeed] = useState<MaterialCommentSeed | null>(null); const [feedback, setFeedback] = useState(''); const [draftReadError, setDraftReadError] = useState('');
  const [hiddenReplies, setHiddenReplies] = useState<Set<string>>(new Set()); const [openReplies, setOpenReplies] = useState<Set<string>>(new Set());
  const [hiddenDecisions, setHiddenDecisions] = useState<Set<string>>(new Set()); const [formFocus, setFormFocus] = useState<{ id: string; kind: 'reply' | 'decision'; request: number } | null>(null);
  const [focus, setFocus] = useState<{ id: string | null; request: number }>({ id: focusThreadId ?? null, request: 0 });
  const original = useRef<MaterialCommentPending | null>(null); const seenRequest = useRef<string | null>(null); const focusSequence = useRef(0);
  const failure = useLatest(onFailure);
  const queries = useMaterialCommentsQueries({ api, projectId, material, connected, visible, focusThreadId: focus.id, focusThreadRequest: focus.request, enabled: !draft.value.pending, onFailure });
  const accept = useCallback((view: MaterialCommentThreadView) => {
    queries.accept(view); setFilter('all'); setFocus({ id: view.thread.thread_id, request: ++focusSequence.current });
    setFeedback('评论记录已保存。'); setNextSeed(null);
  }, [queries.accept]);
  const mutation = useMaterialCommentsCommand({ api, projectId, material, draft, onAccepted: accept, onFailure });
  const frozen = mutation.frozen;
  const pendingReady = useDraftReady(draft.scope, 'material_comments', frozen ? draft.commandKey(frozen) : draft.pendingKey ?? draft.key);
  if (frozen && !mutation.command.error) original.current = frozen;
  const entryLocked = disabled || mutation.locked || !!frozen;
  const canSend = connected && draftReady && !disabled && !mutation.locked && !frozen && !mutation.command.conflict && !!queries.page && !queries.error;
  const maxBytes = queries.page?.max_text_bytes ?? 16000;
  const currentCompose = draft.value.compose;

  useEffect(() => { onLockedChange?.(mutation.locked); return () => onLockedChange?.(false); }, [mutation.locked, onLockedChange]);
  useEffect(() => {
    if (!focusThreadId) { setFocus(current => ({ ...current, id: null })); return; }
    setFilter('all'); setFocus({ id: focusThreadId, request: ++focusSequence.current });
  }, [focusThreadId, focusThreadRequest]);

  function anchorOf(seed: MaterialCommentSeed): MaterialCommentAnchor {
    return seed.excerpt ? { kind: 'excerpt', reference: seed.excerpt.reference } : { kind: 'material_version', material: { material_id: material.material_id, version: material.version } };
  }
  function begin(excerpt: MaterialCommentExcerpt | null, focusId = newId('comment-edit')) {
    if (entryLocked) return;
    if (excerpt && (excerpt.reference.owner.project_id !== projectId || (api.conversationId && excerpt.reference.owner.conversation_id !== api.conversationId)
      || excerpt.reference.material.material_id !== material.material_id || excerpt.reference.material.version !== material.version)) {
      failure.current(new ApiError('material_comment_scope_mismatch', '这个片段不属于正在阅读的保存版本，请重新读取。', 409)); return;
    }
    const previous = draft.get().compose; const next = { excerpt, text: previous?.text ?? '' };
    if (previous && previous.text && materialCommentAnchorKey(anchorOf(previous)) !== materialCommentAnchorKey(anchorOf(next))) setNextSeed(next);
    else { draft.update(value => ({ ...value, compose: next })); setNextSeed(null); setComposeHidden(false); setComposeFocus(focusId); }
  }
  useEffect(() => {
    if (!request || seenRequest.current === request.id) return;
    seenRequest.current = request.id; begin(request.excerpt, request.id);
  }, [request?.id]);

  const retainedIds = JSON.stringify([...new Set([
    ...Object.keys(draft.value.replies), ...Object.keys(draft.value.decisions), ...(frozen && frozen.operation !== 'create' ? [frozen.body.thread_id] : []),
  ])]);
  useEffect(() => {
    if (!connected || !visible) return;
    let active = true; setDraftReadError('');
    const ids: string[] = JSON.parse(retainedIds);
    void Promise.all(ids.map(id => queries.readThread(id))).catch(error => {
      if (active) { const next = asApiError(error); setDraftReadError(next.message); failure.current(next); }
    });
    return () => { active = false; };
  }, [retainedIds, connected, visible, api, queries.readThread, failure]);

  function submit(pending: MaterialCommentPending) { original.current = pending; setFeedback(''); void mutation.submit(pending); }
  function create() {
    const compose = draft.get().compose;
    if (!canSend || !compose?.text.trim() || commentTextBytes(compose.text) > maxBytes) return;
    submit({ operation: 'create', stage: 'prepared', body: { command_id: newId('material-comment'), anchor: anchorOf(compose), text: compose.text } });
  }
  function reply(view: MaterialCommentThreadView) {
    const value = draft.get().replies[view.thread.thread_id] ?? REPLY_EMPTY;
    if (!canSend || !view.can_reply || !value.text.trim() || commentTextBytes(value.text) > maxBytes) return;
    submit({ operation: 'reply', stage: 'prepared', body: { command_id: newId('material-comment-reply'), thread_id: view.thread.thread_id, expected_version: view.thread.version, text: value.text, suggest_resolve: value.suggestResolve } });
  }
  function decide(view: MaterialCommentThreadView) {
    const value = draft.get().decisions[view.thread.thread_id];
    if (!canSend || !view.can_resolve || !value?.text.trim() || commentTextBytes(value.text) > 4096 || value.expectedVersion !== view.thread.version
      || (value.action === 'resolve' ? view.thread.status !== 'open' : view.thread.status !== 'resolved')) return;
    submit({ operation: value.action, stage: 'prepared', body: { command_id: newId('material-comment-status'), thread_id: view.thread.thread_id, expected_version: value.expectedVersion, status: value.action === 'resolve' ? 'resolved' : 'open', note: value.text } });
  }
  function openReply(view: MaterialCommentThreadView) {
    if (entryLocked || !view.can_reply) return;
    const id = view.thread.thread_id;
    setHiddenReplies(current => { const next = new Set(current); next.delete(id); return next; }); setOpenReplies(current => new Set(current).add(id));
    setFormFocus(current => ({ id, kind: 'reply', request: (current?.request ?? 0) + 1 }));
  }
  function openDecision(view: MaterialCommentThreadView, action: 'resolve' | 'reopen') {
    if (entryLocked || !view.can_resolve) return;
    const id = view.thread.thread_id;
    draft.update(value => ({ ...value, decisions: { ...value.decisions, [id]: value.decisions[id]?.action === action ? value.decisions[id] : { action, text: value.decisions[id]?.text ?? '', expectedVersion: view.thread.version } } }));
    setHiddenDecisions(current => { const next = new Set(current); next.delete(id); return next; });
    setFormFocus(current => ({ id, kind: 'decision', request: (current?.request ?? 0) + 1 }));
  }
  function updateReply(id: string, value: MaterialCommentReplyDraft) { if (!entryLocked) draft.update(current => ({ ...current, replies: { ...current.replies, [id]: value } })); }
  function updateDecision(id: string, value: MaterialCommentDecisionDraft) { if (!entryLocked) draft.update(current => ({ ...current, decisions: { ...current.decisions, [id]: value } })); }
  function continueThread(view: MaterialCommentThreadView) {
    if (entryLocked) return;
    const excerpt = view.thread.anchor.kind === 'excerpt' && view.thread.excerpt !== null
      ? { reference: view.thread.anchor.reference, text: view.thread.excerpt, label: view.thread.location_label } : null;
    if (draft.get().compose?.text) { begin(excerpt); return; }
    const previous = original.current;
    const text = previous && previous.operation !== 'create' && previous.body.thread_id === view.thread.thread_id
      ? previous.operation === 'reply' ? previous.body.text : previous.body.note : '';
    draft.update(current => ({ ...current, compose: { excerpt, text } }));
    setNextSeed(null); setComposeHidden(false); setComposeFocus(newId('comment-edit'));
  }
  const capacityThread = original.current && original.current.operation !== 'create'
    && ['material_comment_capacity', 'material_comment_reply_capacity'].includes(mutation.command.error?.code ?? '')
    ? original.current.body.thread_id : null;
  const listed = queries.items.filter(view => filter === 'all' || view.thread.status === filter);
  const ordered = [...listed.filter(view => view.thread.thread_id === focus.id), ...listed.filter(view => view.thread.thread_id !== focus.id)];
  const hiddenDraftCount = queries.items.filter(view => !listed.includes(view) && (draft.value.replies[view.thread.thread_id] || draft.value.decisions[view.thread.thread_id])).length;
  async function review() {
    if (original.current && original.current.operation !== 'create') await queries.readThread(original.current.body.thread_id);
    await queries.reload();
  }
  const draftStatus = <><DraftSyncNotice scope={draft.scope} kinds={['material_comments']} draftKey={draft.key}/><DraftSyncNotice scope={draft.scope} kinds={['material_comments']} draftKeyPrefix={draft.commandKeyPrefix}/></>;
  return <section className="material-comments" aria-label={`保存版 v${material.version} 的材料评论`}>
    <header className="material-comments-heading"><h4>评论{queries.page && !queries.statsStale && <> · {queries.page.total}<small>{queries.page.open} 条待解决</small></>}</h4><div className="material-comments-heading-actions"><Button size="sm" variant="quiet" icon={<RefreshCw size={14}/>} disabled={!connected || queries.loading || mutation.busy} onClick={queries.refresh}>刷新评论</Button>{showVersionAction && <Button size="sm" variant="quiet" icon={<MessageSquarePlus size={14}/>} disabled={entryLocked} onClick={() => begin(null)}>评论此版本</Button>}</div></header>
    <div className="segmented material-comment-filter" role="group" aria-label="评论状态"><button type="button" aria-pressed={filter === 'all'} className={filter === 'all' ? 'selected' : undefined} onClick={() => setFilter('all')}>全部</button><button type="button" aria-pressed={filter === 'open'} className={filter === 'open' ? 'selected' : undefined} onClick={() => setFilter('open')}>待解决</button><button type="button" aria-pressed={filter === 'resolved'} className={filter === 'resolved' ? 'selected' : undefined} onClick={() => setFilter('resolved')}>已解决</button></div>
    {queries.loading && !queries.page && <InlineLoading>正在读取这份保存版的评论…</InlineLoading>}
    {queries.error && <ErrorNotice compact tone="error" role="alert" summary="评论读取失败，请重试。" detail={queries.error}><Button size="sm" disabled={!connected || queries.loading} onClick={queries.refresh}>重新读取评论</Button></ErrorNotice>}
    {queries.focusError && <ErrorNotice compact tone="error" role="alert" summary="这条讨论读取失败，请重试。" detail={queries.focusError}><Button size="sm" disabled={!connected || queries.loading} onClick={queries.refresh}>重试读取讨论</Button></ErrorNotice>}
    {draftReadError && <ErrorNotice compact tone="error" role="alert" summary="草稿对应的讨论读取失败，请重试。" detail={draftReadError}><Button size="sm" disabled={!connected || queries.loading} onClick={() => { setDraftReadError(''); void Promise.all((JSON.parse(retainedIds) as string[]).map(id => queries.readThread(id))).catch(error => { const next = asApiError(error); setDraftReadError(next.message); failure.current(next); }); }}>重读草稿讨论</Button></ErrorNotice>}
    {feedback && <p className="material-comment-feedback" role="status">{feedback}</p>}
    {nextSeed && <Notice tone="warning" title="原草稿已固定另一个片段"><p>原评论文字保留。要把这段文字改为评论{nextSeed.excerpt ? nextSeed.excerpt.label : `整个 v${material.version}`}吗？</p>{nextSeed.excerpt && <pre className="material-comment-reanchor-preview" tabIndex={0}>{nextSeed.excerpt.text}</pre>}<div className="material-comment-form-actions"><Button size="sm" disabled={entryLocked} onClick={() => { setNextSeed(null); setComposeHidden(false); setComposeFocus(newId('comment-edit')); }}>继续原草稿</Button><Button size="sm" disabled={entryLocked} onClick={() => { draft.update(value => ({ ...value, compose: { ...nextSeed, text: value.compose?.text ?? nextSeed.text } })); setNextSeed(null); setComposeHidden(false); setComposeFocus(newId('comment-edit')); }}>保留文字并改用这个锚点</Button></div></Notice>}
    {currentCompose && !composeHidden && <MaterialCommentComposer
      seed={currentCompose} version={material.version} maxBytes={maxBytes} disabled={entryLocked}
      ready={canSend && !!currentCompose.text.trim() && commentTextBytes(currentCompose.text) <= maxBytes}
      busy={mutation.busy && frozen?.operation === 'create'} focusRequest={composeFocus}
      onChange={text => { if (!entryLocked) draft.update(value => value.compose ? { ...value, compose: { ...value.compose, text } } : value); }}
      onSubmit={create} onHide={() => setComposeHidden(true)}
      onClear={() => { if (!entryLocked) { draft.update(value => ({ ...value, compose: null })); setNextSeed(null); } }}/>
    }
    {currentCompose && composeHidden && <Button size="sm" variant="quiet" disabled={entryLocked} onClick={() => { setComposeHidden(false); setComposeFocus(newId('comment-edit')); }}>继续{currentCompose.excerpt ? '原片段' : `v${material.version}`}评论草稿</Button>}
    {frozen && <Notice tone={frozen.stage === 'unconfirmed' ? 'warning' : 'info'} title={mutation.busy ? '正在提交原评论' : frozen.stage === 'prepared' ? '原请求尚未发送' : '原评论待确认'}><p>{frozen.stage === 'prepared' ? '原正文与命令已保留，先完成本机保存再发送。' : '原请求已固定；继续同一命令核对结果后，再修改目标或提交下一条。'}{draft.pendingCount > 1 && `本材料有 ${draft.pendingCount} 个待处理原请求，逐个沿各自命令处理。`}</p><details className="material-comment-pending-original"><summary>查看原请求正文</summary><pre>{frozen.operation === 'create' || frozen.operation === 'reply' ? frozen.body.text : frozen.body.note}</pre><TechnicalDetails values={{ '原命令 ID': frozen.body.command_id, '原线程 ID': frozen.operation === 'create' ? null : frozen.body.thread_id, '原讨论版本': frozen.operation === 'create' ? null : frozen.body.expected_version }}/></details><div className="material-comment-form-actions"><Button size="sm" disabled={!connected || !pendingReady || disabled || mutation.busy} busy={mutation.busy} onClick={mutation.resume}>{frozen.stage === 'prepared' ? '继续原评论请求' : '核对并继续原请求'}</Button>{frozen.stage === 'prepared' && <Button size="sm" variant="quiet" disabled={!pendingReady || disabled || mutation.busy} onClick={mutation.restorePrepared}>返回原草稿编辑</Button>}</div></Notice>}
    {mutation.preparationError && <ErrorNotice compact tone="error" role="alert" summary="评论草稿没有保存到本机，请重试。" detail={mutation.preparationError}/>}
    <CommandNotice command={mutation.command} connected={connected} onReview={review}/>
    {draftStatus}
    {hiddenDraftCount > 0 && <p className="material-comment-form-help">当前筛选隐藏了 {hiddenDraftCount} 份答复或决定草稿。<Button size="sm" variant="quiet" onClick={() => setFilter('all')}>查看全部评论</Button></p>}
    {queries.page && !ordered.length && <p className="material-comments-empty">{queries.page.total ? '已读取的评论中没有这个状态。' : '这个保存版本还没有评论。'}</p>}
    <div className="material-comment-threads">{ordered.map(view => {
      const id = view.thread.thread_id; const replyDraft = draft.value.replies[id] ?? REPLY_EMPTY; const decision = draft.value.decisions[id];
      const showReply = !hiddenReplies.has(id) && (openReplies.has(id) || !!draft.value.replies[id]);
      const showDecision = !!decision && !hiddenDecisions.has(id);
      return <MaterialCommentsThread key={id} api={api} projectId={projectId} view={view} instances={instances} workers={workers} connected={connected} disabled={entryLocked} focused={id === focus.id} focusRequest={focus.request} visible={visible} onReply={() => openReply(view)} onDecision={action => openDecision(view, action)} onOpenRun={onOpenRun}>
        {capacityThread === id && <div className="material-comment-form-actions"><Button size="sm" disabled={entryLocked} onClick={() => continueThread(view)}>另开同一锚点的讨论</Button></div>}
        {showReply && <MaterialCommentReplyForm
          reply={replyDraft} view={view} maxBytes={maxBytes} disabled={entryLocked}
          ready={canSend && view.can_reply && !!replyDraft.text.trim() && commentTextBytes(replyDraft.text) <= maxBytes}
          busy={mutation.busy && frozen?.operation === 'reply' && frozen.body.thread_id === id}
          focusRequest={formFocus?.id === id && formFocus.kind === 'reply' ? formFocus.request : undefined}
          onChange={value => updateReply(id, value)} onSubmit={() => reply(view)}
          onHide={() => { setHiddenReplies(current => new Set(current).add(id)); setOpenReplies(current => { const next = new Set(current); next.delete(id); return next; }); }}
          onClear={() => { if (!entryLocked) draft.update(value => { const replies = { ...value.replies }; delete replies[id]; return { ...value, replies }; }); }}/>
        }
        {showDecision && <MaterialCommentDecisionForm
          decision={decision} view={view} disabled={entryLocked}
          ready={canSend && view.can_resolve && !!decision.text.trim() && commentTextBytes(decision.text) <= 4096}
          busy={mutation.busy && (frozen?.operation === 'resolve' || frozen?.operation === 'reopen') && frozen.body.thread_id === id}
          focusRequest={formFocus?.id === id && formFocus.kind === 'decision' ? formFocus.request : undefined}
          onChange={value => updateDecision(id, value)} onSubmit={() => decide(view)}
          onHide={() => setHiddenDecisions(current => new Set(current).add(id))}/>
        }
        {decision && hiddenDecisions.has(id) && <Button size="sm" variant="quiet" disabled={entryLocked} onClick={() => openDecision(view, decision.action)}>继续{decision.action === 'resolve' ? '解决说明' : '重新打开理由'}草稿</Button>}
      </MaterialCommentsThread>;
    })}</div>
    {queries.page && queries.items.length > 0 && <p className="material-comment-pagination">已读取 {queries.items.length} 条讨论{!queries.statsStale && ` / 共 ${queries.page.total} 条`}。</p>}
    {queries.moreError && <ErrorNotice compact tone="error" role="alert" summary="更多评论加载失败，请重试。" detail={queries.moreError}/>}
    {queries.page?.next_after && <Button size="sm" className="full-width" disabled={!connected || queries.loading || queries.moreLoading || mutation.busy} busy={queries.moreLoading} onClick={() => void queries.more()}>加载更多评论</Button>}
  </section>;
}
