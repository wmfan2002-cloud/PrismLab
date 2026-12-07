export type MessageDraftResult = { text: string } | { error: string };
export type MessageDraftAction = (text: string) => string | void;

/** Add ordinary quote/prompt text without changing attachments, send intent or the previous draft. */
export function appendMessageDraft(draft: string, text: string, quote: boolean): MessageDraftResult {
  if (!text.trim()) return { error: '没有可加入草稿的文字。' };
  const addition = quote ? `${text.replace(/\r\n?/g, '\n').split('\n').map(line => `> ${line}`).join('\n')}\n\n` : text;
  const separator = !draft || draft.endsWith('\n\n') ? '' : draft.endsWith('\n') ? '\n' : '\n\n';
  const next = draft + separator + addition;
  return next.length <= 16000 ? { text: next } : { error: '加入后会超过 16000 字符，请少选一些文字或先缩短草稿。' };
}

const OMIT = 'button:not([data-quote-content]), input, textarea, select, [role="button"]:not([data-quote-content]), [role="status"], .message-actions, .message-code-toolbar';
const BLOCKS = new Set(['P', 'DIV', 'PRE', 'BLOCKQUOTE', 'LI', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'TR']);
function selectedText(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent ?? '';
  const element = node instanceof Element ? node : null;
  if (element?.matches(OMIT)) return '';
  if (element?.tagName === 'BR') return '\n';
  const text = [...node.childNodes].map(selectedText).join('');
  return element && BLOCKS.has(element.tagName) ? `\n${text}\n` : element?.tagName === 'TD' || element?.tagName === 'TH' ? `${text}\t` : text;
}

/** A quote never silently borrows another message's selection or includes copy/control labels. */
export function messageQuote(body: HTMLElement | null, fullText: string): MessageDraftResult {
  const selection = document.getSelection();
  if (!selection || selection.isCollapsed || !selection.rangeCount) return { text: fullText };
  if (!body) return { error: '请在这条消息中选择要引用的文字。' };
  const parts: string[] = [];
  for (let index = 0; index < selection.rangeCount; index++) {
    const range = selection.getRangeAt(index);
    if (!body.contains(range.startContainer) || !body.contains(range.endContainer)) return { error: '请选择同一条消息内的正文后再引用。' };
    const start = range.startContainer instanceof Element ? range.startContainer : range.startContainer.parentElement;
    const end = range.endContainer instanceof Element ? range.endContainer : range.endContainer.parentElement;
    if (start?.closest(OMIT) || end?.closest(OMIT)) return { error: '请选择消息正文，不包含操作按钮。' };
    // Drop block-wrapper separators without stripping selected code indentation or spaces.
    parts.push(selectedText(range.cloneContents()).replace(/^\n+|\n+$/g, ''));
  }
  const text = parts.join('\n\n');
  return text.trim() ? { text } : { error: '没有选中可引用的正文。' };
}
