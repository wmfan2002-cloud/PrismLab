import { useEffect, useRef, useState, type RefObject } from 'react';
import { Quote } from 'lucide-react';
import { Button } from '../ui';
import { composingKey } from '../chat/ComposerSelectors';
import type { MessageDraftAction } from '../chat/messageDraft';
import type { WorkspaceFileSnapshot } from './types';

type QuoteResult = { text: string; place: string } | { error: string };
const OMIT = 'button:not([data-quote-content]), input, textarea, select, [role="button"]:not([data-quote-content]), [role="status"], .message-actions, .message-code-toolbar, [data-file-quote-ignore]';
const BLOCKS = new Set(['P', 'DIV', 'PRE', 'BLOCKQUOTE', 'LI', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'TR']);

function selectedText(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent ?? '';
  const element = node instanceof Element ? node : null;
  if (element?.matches(OMIT)) return '';
  if (element?.tagName === 'BR') return '\n';
  const text = [...node.childNodes].map(selectedText).join('');
  return element && BLOCKS.has(element.tagName) ? `\n${text}\n` : element?.tagName === 'TD' || element?.tagName === 'TH' ? `${text}\t` : text;
}
function lineAt(node: Node) { return Number((node instanceof Element ? node : node.parentElement)?.closest('[data-file-line]')?.getAttribute('data-file-line')) || undefined; }

function capture(body: HTMLElement | null, fallback: string, place: string): QuoteResult {
  const selection = document.getSelection();
  if (!selection || selection.isCollapsed || !selection.rangeCount) return fallback.trim() ? { text: fallback, place } : { error: '这里没有可引用的文字。' };
  if (!body) return { error: '请先选择文件正文。' };
  const parts: string[] = []; let first: number | undefined; let last: number | undefined;
  for (let index = 0; index < selection.rangeCount; index++) {
    const range = selection.getRangeAt(index);
    if (!body.contains(range.startContainer) || !body.contains(range.endContainer)) return { error: '请只选择本文件的正文。' };
    const start = range.startContainer instanceof Element ? range.startContainer : range.startContainer.parentElement;
    const end = range.endContainer instanceof Element ? range.endContainer : range.endContainer.parentElement;
    if (start?.closest(OMIT) || end?.closest(OMIT)) return { error: '选区不能包含按钮。' };
    const from = lineAt(range.startContainer); const to = lineAt(range.endContainer);
    first ??= from; last = to && range.endOffset === 0 && from && to > from ? to - 1 : to;
    parts.push(selectedText(range.cloneContents()).replace(/^\n+|\n+$/g, ''));
  }
  const text = parts.join('\n\n');
  return text.trim() ? { text, place: first && last ? `第 ${first}${last !== first ? `–${last}` : ''} 行的选中文字` : `${place}中的选中文字` } : { error: '选区里没有可引用的文字。' };
}

export function fileReadTime(value: string) {
  const date = new Date(Number(value));
  return Number.isNaN(date.getTime()) ? value : new Intl.DateTimeFormat('zh-CN', { year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false }).format(date);
}
export function fileDiscussion(snapshot: WorkspaceFileSnapshot, text?: string, place?: string) {
  const source = `工作区文件：${snapshot.path}\n读取时间：${fileReadTime(snapshot.read_at_ms)}${place ? `\n片段：${place}` : ''}`;
  return text === undefined ? `${source}\n\n请结合这份文件继续讨论：\n` : `${source}\n\n${text.replace(/\r\n?/g, '\n').split('\n').map(line => `> ${line}`).join('\n')}\n\n`;
}

/** The quote carries the displayed snapshot, including its path and location, without inventing a material version. */
export default function FileQuoteAction({ snapshot, body, text, place, onQuote, disabled = false }: {
  snapshot: WorkspaceFileSnapshot; body: RefObject<HTMLElement | null>; text: string; place: string; onQuote?: MessageDraftAction; disabled?: boolean;
}) {
  const selection = useRef<{ snapshot: WorkspaceFileSnapshot; value: QuoteResult } | null>(null);
  const [feedback, setFeedback] = useState<{ error: boolean; text: string } | null>(null);
  useEffect(() => { selection.current = null; setFeedback(null); }, [snapshot, text, place]);
  useEffect(() => { if (!feedback || feedback.error) return; const timer = window.setTimeout(() => setFeedback(null), 2200); return () => window.clearTimeout(timer); }, [feedback]);
  if (!onQuote) return null;
  function quote() {
    if (!onQuote || disabled) return;
    const value = selection.current?.snapshot === snapshot ? selection.current.value : capture(body.current, text, place); selection.current = null;
    const error = 'error' in value ? value.error : onQuote(fileDiscussion(snapshot, value.text, value.place));
    setFeedback({ error: !!error, text: error || '已加入对话草稿' });
  }
  return <div className="workspace-file-quote"><Button size="sm" variant="quiet" icon={<Quote size={14} strokeWidth={1.75}/>} disabled={disabled || !text.trim()} onPointerDown={event => { if (event.button !== 0 || disabled) return; selection.current = { snapshot, value: capture(body.current, text, place) }; if (event.pointerType !== 'touch') event.preventDefault(); }} onPointerCancel={() => { selection.current = null; }} onKeyDown={event => { selection.current = null; composingKey(event, false); }} onClick={quote}>引用到对话</Button>{feedback && <span className={feedback.error ? 'error' : ''} role={feedback.error ? 'alert' : 'status'}>{feedback.text}</span>}</div>;
}
