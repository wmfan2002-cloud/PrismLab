import { useLayoutEffect, useRef } from 'react';
import { Check, RotateCcw, Send } from 'lucide-react';
import { Button, Field, Notice } from '../ui';
import type { MaterialCommentDecisionDraft, MaterialCommentReplyDraft, MaterialCommentSeed } from './MaterialCommentsDrafts';
import type { MaterialCommentThreadView } from './MaterialCommentsTypes';

export const commentTextBytes = (value: string) => new TextEncoder().encode(value).length;

function CommentText({ label, value, maxBytes, disabled, focusRequest, onChange, onSubmit, rows = 3, placeholder }: {
  label: string; value: string; maxBytes: number; disabled: boolean; focusRequest?: string | number | null;
  onChange: (value: string) => void; onSubmit: () => void; rows?: number; placeholder?: string;
}) {
  const input = useRef<HTMLTextAreaElement>(null); const composing = useRef(false); const bytes = commentTextBytes(value);
  useLayoutEffect(() => {
    if (focusRequest == null || disabled) return;
    input.current?.focus({ preventScroll: true }); input.current?.scrollIntoView?.({ block: 'nearest' });
  }, [focusRequest]);
  return <><Field label={label}><textarea ref={input} rows={rows} value={value} maxLength={maxBytes} disabled={disabled} placeholder={placeholder}
    onChange={event => onChange(event.target.value)} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}
    onKeyDown={event => {
      if (composing.current || event.nativeEvent.isComposing) return;
      if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) { event.preventDefault(); onSubmit(); }
    }}/></Field>{bytes > maxBytes * 0.75 && <p className={`material-comment-byte-count${bytes > maxBytes ? ' over-limit' : ''}`} role="status">{bytes.toLocaleString()} / {maxBytes.toLocaleString()} UTF-8 字节{bytes > maxBytes ? '，请缩短内容。' : ''}</p>}</>;
}

export function MaterialCommentComposer({ seed, version, maxBytes, disabled, ready, busy, focusRequest, onChange, onSubmit, onHide, onClear }: {
  seed: MaterialCommentSeed; version: string; maxBytes: number; disabled: boolean; ready: boolean; busy: boolean; focusRequest?: string | null;
  onChange: (text: string) => void; onSubmit: () => void; onHide: () => void; onClear: () => void;
}) {
  return <section className="material-comment-form material-comment-compose" aria-label="新材料评论">
    <h5>{seed.excerpt ? '评论此片段' : `评论保存版 v${version}`}</h5>
    {seed.excerpt && <details className="material-comment-anchor" open><summary>{seed.excerpt.label}</summary><pre tabIndex={0} aria-label="准备评论的原文片段">{seed.excerpt.text}</pre></details>}
    <CommentText label="评论" value={seed.text} maxBytes={maxBytes} disabled={disabled} focusRequest={focusRequest} onChange={onChange} onSubmit={onSubmit} placeholder="写下问题、发现或需要讨论的改动…"/>
    <div className="material-comment-form-actions"><Button size="sm" variant="quiet" disabled={disabled} onClick={onHide}>收起草稿</Button><Button size="sm" variant="quiet" disabled={disabled} onClick={onClear}>清空草稿</Button><Button size="sm" variant="primary" icon={<Send size={14}/>} busy={busy} disabled={!ready} title="Ctrl+Enter／⌘Enter 发送" onClick={onSubmit}>发送评论</Button></div>
  </section>;
}

export function MaterialCommentReplyForm({ reply, view, maxBytes, disabled, ready, busy, focusRequest, onChange, onSubmit, onHide, onClear }: {
  reply: MaterialCommentReplyDraft; view: MaterialCommentThreadView; maxBytes: number; disabled: boolean; ready: boolean; busy: boolean; focusRequest?: number;
  onChange: (value: MaterialCommentReplyDraft) => void; onSubmit: () => void; onHide: () => void; onClear: () => void;
}) {
  return <section className="material-comment-form" aria-label="答复材料评论"><h5>答复{view.thread.status === 'resolved' ? '已解决的讨论' : '讨论'}</h5>
    <CommentText label="答复" value={reply.text} maxBytes={maxBytes} disabled={disabled} focusRequest={focusRequest} onChange={text => onChange({ ...reply, text })} onSubmit={onSubmit}/>
    <label className="material-comment-suggest"><input type="checkbox" checked={reply.suggestResolve} disabled={disabled} onChange={event => onChange({ ...reply, suggestResolve: event.target.checked })}/>附带“建议解决”</label>
    <p className="material-comment-form-help">{view.thread.status === 'resolved' ? '答复后保留已解决状态；需要继续处理时可显式重新打开。' : '建议交由用户或项目助手决定；解决状态从明确的解决操作生效。'}</p>
    <div className="material-comment-form-actions"><Button size="sm" variant="quiet" disabled={disabled} onClick={onHide}>收起答复</Button><Button size="sm" variant="quiet" disabled={disabled} onClick={onClear}>清空答复草稿</Button><Button size="sm" variant="primary" icon={<Send size={14}/>} busy={busy} disabled={!ready} onClick={onSubmit}>发送答复</Button></div>
  </section>;
}

export function MaterialCommentDecisionForm({ decision, view, disabled, ready, busy, focusRequest, onChange, onSubmit, onHide }: {
  decision: MaterialCommentDecisionDraft; view: MaterialCommentThreadView; disabled: boolean; ready: boolean; busy: boolean; focusRequest?: number;
  onChange: (value: MaterialCommentDecisionDraft) => void; onSubmit: () => void; onHide: () => void;
}) {
  const stale = decision.expectedVersion !== view.thread.version;
  const stateChanged = decision.action === 'resolve' ? view.thread.status !== 'open' : view.thread.status !== 'resolved';
  return <section className="material-comment-form material-comment-decision" aria-label="材料讨论状态决定"><h5>{decision.action === 'resolve' ? '解决这条讨论' : '重新打开这条讨论'}</h5>
    {stale && <Notice compact tone="warning">讨论已有新回复或决定，原说明保留。{stateChanged ? '当前状态已经变化，请收起这次决定后核对。' : <Button size="sm" variant="quiet" disabled={disabled} onClick={() => onChange({ ...decision, expectedVersion: view.thread.version })}>已核对最新讨论，继续这次决定</Button>}</Notice>}
    <CommentText label={decision.action === 'resolve' ? '解决说明' : '重新打开的理由'} value={decision.text} maxBytes={4096} disabled={disabled} focusRequest={focusRequest} rows={2} onChange={text => onChange({ ...decision, text })} onSubmit={onSubmit}/>
    <div className="material-comment-form-actions"><Button size="sm" variant="quiet" disabled={disabled} onClick={onHide}>暂不决定</Button><Button size="sm" variant="primary" icon={decision.action === 'resolve' ? <Check size={14}/> : <RotateCcw size={14}/>} busy={busy} disabled={!ready || stale || stateChanged} onClick={onSubmit}>{decision.action === 'resolve' ? '确认解决' : '确认重新打开'}</Button></div>
  </section>;
}
