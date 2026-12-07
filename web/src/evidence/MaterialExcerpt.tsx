import { useCallback, useEffect, useRef, useState } from 'react';
import { BookOpenText, MessageSquarePlus, Plus, Quote } from 'lucide-react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { Button, Field, InlineLoading } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import type { MaterialView } from '../materials/types';
import { useEvidenceContext } from './context';
import { readElementTextSelection } from './readerEvidence';
import { evidenceKey, utf16SpanToByteSpan, type MaterialEvidenceRef, type PdfExcerpt, type TextExcerpt } from './types';

const PAGE_INVALID = '请输入从 1 开始的物理页码。';
const RANGE_INVALID = '请输入有效的起止行，结束行不能早于起始行。';
const SELECTION_UNMATCHED = '无法定位所选文字，请重新划选。';
const PIN_LIMIT = '每条消息最多附 8 个片段，请先移除不需要的引用。';
/** Input and capacity issues are shown as written; anything else is a read failure whose raw text stays in 「详情」. */
const LOCAL_ISSUES = new Set([PAGE_INVALID, RANGE_INVALID, SELECTION_UNMATCHED, PIN_LIMIT]);

type Excerpt = { kind: 'text'; value: TextExcerpt } | { kind: 'pdf'; value: PdfExcerpt };
export type MaterialCommentExcerpt = { reference: MaterialEvidenceRef; text: string; label: string };

/** `request` comes from the PDF reader's「引用本页文字」: each new nonce opens the panel and reads that page. */
export type ExcerptPageRequest = { page: number; nonce: number };

/** Reads the saved version on explicit request; browser preview text never becomes evidence. */
export default function MaterialExcerpt({ api, projectId, material, connected, onFailure, onComment, commentDisabled = false, request }: {
  api: ApiClient; projectId: string; material: MaterialView; connected: boolean; onFailure: (error: ApiError) => void;
  onComment?: (excerpt: MaterialCommentExcerpt) => void; commentDisabled?: boolean; request?: ExcerptPageRequest;
}) {
  const receiver = useEvidenceContext(); const pdf = material.content.preview === 'pdf';
  const scope = JSON.stringify([projectId, api.conversationId, material.material_id, material.version]);
  const [open, setOpen] = useState(false); const [start, setStart] = useState('1'); const [end, setEnd] = useState('');
  const [result, setResult] = useState<{ scope: string; excerpt: Excerpt } | null>(null);
  const [pending, setPending] = useState(false); const [error, setError] = useState(''); const [added, setAdded] = useState<string | null>(null);
  const [selectedSpan, setSelectedSpan] = useState<{ start: number; end: number; text: string } | null>(null);
  const generation = useRef(0); const controller = useRef<AbortController | null>(null);
  const excerptPreRef = useRef<HTMLPreElement>(null);
  useEffect(() => { generation.current++; controller.current?.abort(); setResult(null); setPending(false); setError(''); setAdded(null); setSelectedSpan(null); setStart('1'); setEnd(''); return () => { generation.current++; controller.current?.abort(); }; }, [scope]);
  const current = result?.scope === scope ? result.excerpt : null;
  const section = useRef<HTMLElement>(null);
  const syncSelection = useCallback(() => {
    setSelectedSpan(readElementTextSelection(excerptPreRef.current));
  }, []);
  useEffect(() => {
    setSelectedSpan(null);
  }, [current]);
  useEffect(() => {
    if (!open || !current?.value.text) return;
    const onSelectionChange = () => {
      const next = readElementTextSelection(excerptPreRef.current);
      if (next) setSelectedSpan(next);
    };
    document.addEventListener('selectionchange', onSelectionChange);
    return () => document.removeEventListener('selectionchange', onSelectionChange);
  }, [open, current?.value.text]);
  // Keyed on the nonce only: each reader click is one read of the page it names.
  useEffect(() => {
    if (!request || !pdf) return;
    setOpen(true); setStart(String(request.page)); void read(false, request.page);
  }, [request?.nonce]);
  // The panel sits below the reader; keep the requested page's text in view as it opens and arrives.
  useEffect(() => { if (request && open) section.current?.scrollIntoView?.({ block: 'nearest' }); }, [request?.nonce, open, current]);
  const suitable = material.kind === 'markdown' || material.content.preview === 'text' || pdf;
  if (!suitable) return null;
  function close() { generation.current++; controller.current?.abort(); setPending(false); setOpen(false); setSelectedSpan(null); }
  async function read(more = false, page?: number) {
    const first = page ?? Number(start); const last = end.trim() ? Number(end) : null;
    if (!Number.isInteger(first) || first < 1 || first > 0xffffffff || (!pdf && last !== null && (!Number.isInteger(last) || last < first || last > 0xffffffff))) { setError(pdf ? PAGE_INVALID : RANGE_INVALID); return; }
    controller.current?.abort(); const abort = new AbortController(); controller.current = abort; const attempt = ++generation.current;
    setPending(true); setError(''); setAdded(null); setSelectedSpan(null);
    try {
      const excerpt: Excerpt = pdf
        ? { kind: 'pdf', value: await api.materialPdfExcerpt(projectId, material.material_id, material.version, { page: first, cursor: more && current?.kind === 'pdf' ? current.value.next_cursor : null }, abort.signal) }
        : { kind: 'text', value: await api.materialTextExcerpt(projectId, material.material_id, material.version, { range: { start_line: first, end_line: last }, cursor: more && current?.kind === 'text' ? current.value.next_cursor : null }, abort.signal) };
      if (generation.current !== attempt) return;
      const ref = excerpt.value.reference;
      const expectedConversation = receiver?.owner.conversation_id ?? api.conversationId;
      if (ref.owner.project_id !== projectId || (expectedConversation && ref.owner.conversation_id !== expectedConversation) || ref.material.material_id !== material.material_id || ref.material.version !== material.version || (pdf ? ref.location.kind !== 'pdf_page_text' || ref.location.page !== first : ref.location.kind !== 'text_span')) throw new ApiError('evidence_scope_mismatch', '返回的片段不属于这个资料版本，请重新读取。', 409);
      setResult({ scope, excerpt });
    } catch (failed) { if (generation.current === attempt) { const next = asApiError(failed); setError(next.message); onFailure(next); } }
    finally { if (generation.current === attempt) setPending(false); }
  }
  const addable = receiver && current && current.value.text && receiver.owner.project_id === current.value.reference.owner.project_id && receiver.owner.conversation_id === current.value.reference.owner.conversation_id;
  function pinSelectedText() {
    if (!addable || !current || !selectedSpan) return;
    const baseStartByte = Number(current.value.reference.location.start_byte);
    const byteSpan = utf16SpanToByteSpan(current.value.text, selectedSpan.start, selectedSpan.end, baseStartByte);
    if (!byteSpan) {
      setError(SELECTION_UNMATCHED);
      return;
    }
    const narrowedReference: MaterialEvidenceRef = {
      ...current.value.reference,
      location: {
        ...current.value.reference.location,
        start_byte: byteSpan.start,
        end_byte: byteSpan.end,
      },
    };
    const previewText = current.value.text.slice(selectedSpan.start, selectedSpan.end);
    if (receiver.add({ reference: narrowedReference, title: material.title, preview: previewText })) {
      setAdded(evidenceKey(narrowedReference));
      setError('');
      setSelectedSpan(null);
      window.getSelection?.()?.removeAllRanges();
    } else {
      setError(PIN_LIMIT);
    }
  }
  const currentKey = current ? evidenceKey(current.value.reference) : null;
  const hasDraftKey = (key: string | null) => !!key && !!receiver?.drafts?.some(item => evidenceKey(item.reference) === key);
  const currentInDrafts = receiver?.drafts !== undefined ? hasDraftKey(currentKey) : added !== null && added === currentKey;
  const addedCurrent = !!current && (receiver?.drafts !== undefined ? currentInDrafts || hasDraftKey(added) : added !== null && added === currentKey);
  return <section className="material-evidence" aria-label="引用精确片段" ref={section}>
    <Button size="sm" variant="quiet" icon={<Quote size={14}/>} aria-expanded={open} onClick={() => open ? close() : setOpen(true)}>{open ? '收起片段' : pdf ? '提取页内文字' : '引用原文片段'}</Button>
    {open && <div className="material-evidence-panel">
      <div className="evidence-range"><Field label={pdf ? '物理页码' : '起始行'}><input type="number" min="1" step="1" value={start} onChange={event => { setStart(event.target.value); setResult(null); }} disabled={pending}/></Field>{!pdf && <Field label="结束行"><input type="number" min={start || '1'} step="1" value={end} placeholder="读到末尾" onChange={event => { setEnd(event.target.value); setResult(null); }} disabled={pending}/></Field>}<Button size="sm" icon={<BookOpenText size={14}/>} disabled={!connected || pending} onClick={() => void read()}>读取{pdf ? '本页' : '片段'}</Button></div>
      {pending && <InlineLoading>正在读取 v{material.version} 的{pdf ? '页内文字' : '原文'}…</InlineLoading>}
      {error && <ErrorNotice compact tone="error" role="alert" summary={LOCAL_ISSUES.has(error) ? error : '片段读取失败，请重试。'} detail={error}/>}
      {current && <div className="evidence-excerpt"><p className="evidence-location">v{material.version} · {current.kind === 'pdf' ? `第 ${current.value.page} / ${current.value.total_pages} 页` : `第 ${current.value.start_line}–${current.value.end_line} 行，共 ${current.value.total_lines} 行`}</p>{current.value.text ? <pre ref={excerptPreRef} tabIndex={0} aria-label="原文片段" onMouseUp={syncSelection} onKeyUp={syncSelection}>{current.value.text}</pre> : <p>此{pdf ? '页没有可提取的文字，可查看原页图像' : '范围没有文字'}。</p>}
        <div className="evidence-excerpt-actions">{current.value.next_cursor && <Button size="sm" disabled={!connected || pending} onClick={() => void read(true)}>继续读取{pdf ? '本页' : '下一段'}</Button>}{addable && selectedSpan && <Button size="sm" variant="primary" icon={<Quote size={14}/>} disabled={receiver.locked} onClick={pinSelectedText}>引用选中文字</Button>}{addable && <Button size="sm" icon={<Plus size={14}/>} disabled={receiver.locked || currentInDrafts} onClick={() => { if (receiver.add({ reference: current.value.reference, title: material.title, preview: current.value.text })) setAdded(evidenceKey(current.value.reference)); else setError(PIN_LIMIT); }}>附到消息</Button>}{onComment && current.value.text && <Button size="sm" icon={<MessageSquarePlus size={14}/>} disabled={commentDisabled || pending} onClick={() => onComment({ reference: current.value.reference, text: current.value.text, label: current.kind === 'pdf' ? `v${material.version} · 第 ${current.value.page} 页` : `v${material.version} · 第 ${current.value.start_line}–${current.value.end_line} 行` })}>评论此片段</Button>}{addedCurrent && <span role="status">已附到消息草稿</span>}</div>
      </div>}
    </div>}
  </section>;
}
