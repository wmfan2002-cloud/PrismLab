import { useEffect, useRef, useState, type MouseEvent, type RefObject } from 'react';
import { Bookmark, BookmarkCheck, Check, Copy, GitBranch, LoaderCircle, Quote, RotateCcw } from 'lucide-react';
import { Hint } from '../ui/Hint';
import { messageQuote, type MessageDraftAction, type MessageDraftResult } from './messageDraft';
import { composingKey } from './ComposerSelectors';

/** Strips common Markdown syntax into readable plain text for Shift+Click plain-text copy. */
export function stripMarkdownToPlainText(markdown: string): string {
  const normalized = markdown.replace(/\r\n?/g, '\n');
  const lines = normalized.split('\n');
  const output: string[] = [];
  let inFence = false;
  let fenceChar = '';
  let fenceLen = 0;

  for (const line of lines) {
    const fenceMatch = /^\s*(`{3,}|~{3,})/.exec(line);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      if (!inFence) {
        inFence = true;
        fenceChar = marker[0];
        fenceLen = marker.length;
        continue;
      }
      if (marker[0] === fenceChar && marker.length >= fenceLen && /^\s*(`{3,}|~{3,})\s*$/.test(line)) {
        inFence = false;
        fenceChar = '';
        fenceLen = 0;
        continue;
      }
    }
    if (inFence) {
      output.push(line);
      continue;
    }
    if (/^\s*(?:[-*_]\s*){3,}$/.test(line)) {
      output.push('');
      continue;
    }
    let cleaned = line
      .replace(/^\s{0,3}#{1,6}\s+/, '')
      .replace(/^\s*(?:>\s?)+/, '')
      .replace(/^\s*[-*+]\s+\[[ xX]\]\s+/, '• ')
      .replace(/^\s*[-*+]\s+/, '• ')
      .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
      .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
      .replace(/`([^`]+)`/g, '$1')
      .replace(/\*\*([^*]+)\*\*/g, '$1')
      .replace(/__([^_]+)__/g, '$1')
      .replace(/~~([^~]+)~~/g, '$1')
      .replace(/(^|[^*])\*([^*\n]+)\*(?!\*)/g, '$1$2')
      .replace(/(^|[^_\w])_([^_\n]+)_(?![_\w])/g, '$1$2')
      .replace(/\\([\\`*_{}[\]()#+\-.!|>~])/g, '$1');
    if (/^\s*\|?(?:\s*:?-{2,}:?\s*\|)+\s*:?-{2,}:?\s*\|?\s*$/.test(cleaned)) {
      continue;
    }
    if (/^\s*\|.+\|\s*$/.test(cleaned)) {
      cleaned = cleaned
        .trim()
        .replace(/^\|/, '')
        .replace(/\|$/, '')
        .split('|')
        .map(cell => cell.trim())
        .join('\t');
    }
    output.push(cleaned);
  }
  return output.join('\n').replace(/\n{3,}/g, '\n\n').trim();
}

/** Copy is a real clipboard write. A denied/unavailable clipboard keeps the text selectable and reports failure. */
export default function MessageActions({
  text,
  label = '复制消息',
  allowEmpty = false,
  plainCopy = true,
  bodyRef,
  onQuote,
  onReuse,
  draftDisabled = false,
  bookmarked = false,
  onToggleBookmark,
  onFork,
  forkDisabled = false,
}: {
  text: string;
  label?: string;
  allowEmpty?: boolean;
  /** When true (default for prose messages), Shift+Click copies stripped plain text instead of raw Markdown. */
  plainCopy?: boolean;
  bodyRef?: RefObject<HTMLElement | null>;
  onQuote?: MessageDraftAction;
  onReuse?: MessageDraftAction;
  draftDisabled?: boolean;
  bookmarked?: boolean;
  onToggleBookmark?: () => void;
  onFork?: () => void;
  forkDisabled?: boolean;
}) {
  const [state, setState] = useState<'idle' | 'copying' | 'copied' | 'failed'>('idle');
  const [copiedMode, setCopiedMode] = useState<'raw' | 'plain'>('raw');
  const [feedback, setFeedback] = useState<{ action: 'quote' | 'reuse'; text: string; error: boolean } | null>(null);
  const selected = useRef<MessageDraftResult | null>(null);
  const current = useRef(text); current.current = text;
  useEffect(() => { setState('idle'); setCopiedMode('raw'); setFeedback(null); selected.current = null; }, [text]);
  useEffect(() => {
    if (!feedback || feedback.error) return;
    const timer = window.setTimeout(() => setFeedback(null), 2200);
    return () => window.clearTimeout(timer);
  }, [feedback]);
  useEffect(() => {
    if (state !== 'copied') return;
    const timer = window.setTimeout(() => setState('idle'), 2000);
    return () => window.clearTimeout(timer);
  }, [state]);
  async function copy(asPlainText = false) {
    const mode: 'raw' | 'plain' = plainCopy && asPlainText ? 'plain' : 'raw';
    const payload = mode === 'plain' ? stripMarkdownToPlainText(text) : text;
    setState('copying');
    try {
      if (!navigator.clipboard?.writeText) throw new Error('Clipboard unavailable');
      await navigator.clipboard.writeText(payload);
      if (current.current === text) {
        setCopiedMode(mode);
        setState('copied');
      }
    } catch { if (current.current === text) setState('failed'); }
  }
  function handleCopyClick(event: MouseEvent<HTMLButtonElement>) {
    void copy(event.shiftKey);
  }
  function quote() {
    if (!onQuote || draftDisabled) return;
    const value = selected.current ?? messageQuote(bodyRef?.current ?? null, text); selected.current = null;
    const error = 'error' in value ? value.error : onQuote(value.text);
    setFeedback({ action: 'quote', text: error || '已引用到草稿', error: !!error });
  }
  function reuse() {
    if (!onReuse || draftDisabled) return;
    const error = onReuse(text); setFeedback({ action: 'reuse', text: error || '文字已加入草稿', error: !!error });
  }
  if (!text && !allowEmpty) return null;
  const Icon = state === 'copied' ? Check : state === 'copying' ? LoaderCircle : Copy;
  const quoteAdded = feedback?.action === 'quote' && !feedback.error;
  const reuseAdded = feedback?.action === 'reuse' && !feedback.error;
  const QuoteIcon = quoteAdded ? Check : Quote; const ReuseIcon = reuseAdded ? Check : RotateCcw;
  const BookmarkIcon = bookmarked ? BookmarkCheck : Bookmark;
  const bookmarkLabel = bookmarked ? '取消收藏' : '收藏此消息';
  const copiedText = copiedMode === 'plain' ? '已复制纯文本' : '已复制';
  const copyHint = state === 'copied'
    ? copiedText
    : state === 'copying'
      ? '正在复制'
      : plainCopy
        ? `${label}（Shift+点击复制纯文本）`
        : label;
  return <span className={`message-actions copy-${state}${onQuote || onReuse || onToggleBookmark || onFork ? ' with-composer' : ''}${bookmarked ? ' has-bookmark' : ''}${state === 'failed' || feedback?.error ? ' has-error' : ''}`}>
    <Hint label={copyHint} side="top"><button type="button" className="message-copy" aria-label={label} disabled={state === 'copying'} onClick={handleCopyClick}><Icon size={13} className={state === 'copying' ? 'spin' : undefined} aria-hidden/></button></Hint>
    <span className={state === 'failed' ? 'message-action-error' : 'sr-only'} role="status">{state === 'copied' ? copiedText : state === 'failed' ? '复制未完成，请选中文字复制。' : ''}</span>
    {onReuse && <Hint label={reuseAdded ? '文字已加入草稿' : '复用文字'} side="top"><button type="button" className={`message-draft-action${reuseAdded ? ' is-done' : ''}`} aria-label="复用文字" disabled={draftDisabled} onKeyDown={event => { composingKey(event, false); }} onClick={reuse}><ReuseIcon size={13} aria-hidden/></button></Hint>}
    {onQuote && <Hint label={quoteAdded ? '已引用到草稿' : '引用'} side="top"><button type="button" className={`message-draft-action${quoteAdded ? ' is-done' : ''}`} aria-label="引用" disabled={draftDisabled} onPointerDown={event => { if (event.button === 0) { selected.current = messageQuote(bodyRef?.current ?? null, text); if (event.pointerType !== 'touch') event.preventDefault(); } }} onPointerCancel={() => { selected.current = null; }} onKeyDown={event => { selected.current = null; composingKey(event, false); }} onClick={quote}><QuoteIcon size={13} aria-hidden/></button></Hint>}
    {onToggleBookmark && <Hint label={bookmarkLabel} side="top"><button type="button" className={`message-draft-action message-bookmark-action${bookmarked ? ' is-bookmarked' : ''}`} aria-label={bookmarkLabel} aria-pressed={bookmarked} data-bookmarked={bookmarked ? 'true' : undefined} onKeyDown={event => { composingKey(event, false); }} onClick={onToggleBookmark}><BookmarkIcon size={13} aria-hidden/></button></Hint>}
    {onFork && <Hint label="分叉新对话" side="top"><button type="button" className="message-draft-action message-fork-action" aria-label="分叉新对话" disabled={forkDisabled} onKeyDown={event => { composingKey(event, false); }} onClick={onFork}><GitBranch size={13} aria-hidden/></button></Hint>}
    {feedback && <span className={feedback.error ? 'message-action-error' : 'sr-only'} role={feedback.error ? 'alert' : 'status'}>{feedback.text}</span>}
  </span>;
}
