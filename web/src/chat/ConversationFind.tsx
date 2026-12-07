import { useEffect, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { ArrowDown, ArrowUp, List, Search, X } from 'lucide-react';
import { Button, ErrorDetail, IconButton } from '../ui';
import { isPrimaryModifier, shortcutLabel } from '../search/commands';
import { composingKey } from './ComposerSelectors';
import type { ConversationLocation, EarlierHistory } from './ConversationViewport';

function excerpt(text: string, query: string) {
  const index = text.toLocaleLowerCase().indexOf(query.toLocaleLowerCase());
  if (index < 0) return text.slice(0, 120);
  const start = Math.max(0, index - 32); const end = Math.min(text.length, index + query.length + 72);
  return <>{start ? '…' : ''}{text.slice(start, index)}<mark>{text.slice(index, index + query.length)}</mark>{text.slice(index + query.length, end)}{end < text.length ? '…' : ''}</>;
}

/** Search and deliberate history scrolling share the viewport's single anchored history request. */
export default function ConversationFind({ viewport, visible, directory, searchable, earlier, onEarlier, onLocate, onInspect, bookmarkedIds, onJumpToBookmark }: {
  viewport: RefObject<HTMLDivElement | null>; visible: boolean; directory: ConversationLocation[]; searchable: ConversationLocation[];
  earlier?: EarlierHistory; onEarlier: (retry?: boolean) => void; onLocate: (item: ConversationLocation, retainFocus: boolean) => void; onInspect: () => void;
  bookmarkedIds?: readonly string[]; onJumpToBookmark?: (messageId: string) => void;
}) {
  const [open, setOpen] = useState(false); const [query, setQuery] = useState(''); const [selected, setSelected] = useState<string | null>(null);
  const [resultsOpen, setResultsOpen] = useState(true);
  const [composing, setComposing] = useState(false); const composition = useRef(false);
  const [documentVisible, setDocumentVisible] = useState(document.visibilityState !== 'hidden');
  const trigger = useRef<HTMLButtonElement>(null); const input = useRef<HTMLInputElement>(null); const results = useRef<HTMLDivElement>(null);
  const [headerSlot, setHeaderSlot] = useState<HTMLElement | null>(null);
  const bookmarkCursor = useRef(-1);
  useEffect(() => { setHeaderSlot(viewport.current?.closest('.chat-main')?.querySelector<HTMLElement>('[data-conversation-tools]') ?? null); }, [viewport]);
  const selectOnOpen = useRef(false);
  const returnFocus = useRef<HTMLElement | null>(null);
  const bookmarks = bookmarkedIds ?? [];
  useEffect(() => { bookmarkCursor.current = -1; }, [bookmarkedIds]);
  const available = directory.length > 0 || searchable.length > 0 || bookmarks.length > 0 || !!earlier?.cursor;
  const needle = query.trim();
  const locations = needle ? searchable.filter(item => (item.text ?? item.label).toLocaleLowerCase().includes(needle.toLocaleLowerCase())) : directory;
  const selectedIndex = locations.findIndex(item => item.key === selected);
  function jumpBookmark(reverse = false) {
    if (!bookmarks.length) return;
    const current = bookmarkCursor.current;
    const nextIndex = reverse
      ? (current <= 0 ? bookmarks.length - 1 : current - 1)
      : (current < 0 || current >= bookmarks.length - 1 ? 0 : current + 1);
    bookmarkCursor.current = nextIndex;
    const messageId = bookmarks[nextIndex];
    if (onJumpToBookmark) {
      onJumpToBookmark(messageId);
      return;
    }
    const stripped = messageId.startsWith('message:') ? messageId.slice('message:'.length) : messageId;
    const anchorKey = `message:${stripped}`;
    const match = searchable.find(item => item.key === messageId || item.key === anchorKey || item.key === stripped)
      ?? directory.find(item => item.key === messageId || item.key === anchorKey || item.key === stripped)
      ?? { key: anchorKey, label: '收藏消息' };
    setSelected(match.key);
    onLocate(match, true);
  }
  function show() {
    returnFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    onInspect(); setOpen(true); input.current?.focus({ preventScroll: true });
  }
  function close() {
    setOpen(false);
    const previous = returnFocus.current;
    (previous?.isConnected && !previous.closest('[hidden], [inert]') ? previous : trigger.current)?.focus({ preventScroll: true });
  }
  function choose(item: ConversationLocation) {
    setSelected(item.key); onLocate(item, !!needle);
    if (needle) { setResultsOpen(false); input.current?.focus({ preventScroll: true }); } else setOpen(false);
  }
  function step(direction: 1 | -1) {
    if (!locations.length) return;
    const index = selectedIndex < 0 ? direction === 1 ? 0 : locations.length - 1 : (selectedIndex + direction + locations.length) % locations.length;
    choose(locations[index]);
    const target = results.current?.querySelectorAll<HTMLButtonElement>('[data-find-result]')[index];
    if (target && results.current) {
      const bounds = target.getBoundingClientRect(); const parent = results.current.getBoundingClientRect();
      if (bounds.top < parent.top) results.current.scrollTop += bounds.top - parent.top;
      else if (bounds.bottom > parent.bottom) results.current.scrollTop += bounds.bottom - parent.bottom;
    }
  }
  const current = useRef({ visible, available, open, needle, onInspect, step });
  current.current = { visible, available, open, needle, onInspect, step };
  useEffect(() => { if (open && visible) { input.current?.focus({ preventScroll: true }); if (selectOnOpen.current) { input.current?.select(); selectOnOpen.current = false; } } }, [open, visible]);
  useEffect(() => {
    const changed = () => setDocumentVisible(document.visibilityState !== 'hidden');
    const find = (event: KeyboardEvent) => {
      const element = viewport.current; const state = current.current;
      if (!state.visible || !state.available || !element || element.closest('[hidden], [inert]') || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      const dialogs = [...document.querySelectorAll<HTMLElement>('[role="dialog"][aria-modal="true"]')].filter(dialog => !dialog.closest('[hidden], [inert]'));
      if (dialogs.length && !dialogs.at(-1)?.contains(element)) return;
      if (state.open && state.needle && !event.altKey && !event.ctrlKey && !event.metaKey && event.key === 'F3') {
        event.preventDefault();
        state.step(event.shiftKey ? -1 : 1);
        return;
      }
      if (event.altKey || event.shiftKey || !isPrimaryModifier(event) || event.key.toLowerCase() !== 'f') return;
      event.preventDefault();
      if (!input.current) returnFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      selectOnOpen.current = !input.current; state.onInspect(); setOpen(true); input.current?.focus({ preventScroll: true }); input.current?.select();
    };
    document.addEventListener('visibilitychange', changed); document.addEventListener('keydown', find);
    return () => { document.removeEventListener('visibilitychange', changed); document.removeEventListener('keydown', find); };
  }, [viewport]);
  useEffect(() => {
    if (!open || !needle || composing || !visible || !documentVisible || !earlier?.cursor || earlier.loading || earlier.disabled || earlier.error) return;
    const timer = window.setTimeout(() => onEarlier(), 150);
    return () => window.clearTimeout(timer);
  }, [open, needle, composing, visible, documentVisible, earlier?.cursor, earlier?.loading, earlier?.disabled, earlier?.error, onEarlier]);
  const partial = !!earlier?.cursor;
  const paused = !visible || !documentVisible || !!earlier?.disabled;
  const status = !needle ? '定位已加载的对话' : earlier?.error ? `已找到 ${locations.length} 条 · 更早的消息尚未查完`
    : partial ? `已找到 ${locations.length} 条 · ${paused ? '历史查找已暂停' : '正在查找更早的消息…'}`
    : `${earlier ? '已查完历史' : '已加载消息'} · ${locations.length} 处匹配`;
  if (!available && !open) return null;
  const content = <div className="conversation-directory"><button ref={trigger} type="button" className="directory-trigger" aria-label="搜索对话" aria-expanded={open} title={`搜索对话（${shortcutLabel('find')}）`} onClick={() => open ? close() : show()}><Search size={16} strokeWidth={1.75}/></button>{open && <nav aria-label="对话目录" onKeyDown={event => {
    if (composingKey(event, composition.current)) return;
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); close(); }
    if (event.key === 'Enter' && needle && event.target === input.current) { event.preventDefault(); event.stopPropagation(); step(event.shiftKey ? -1 : 1); }
  }}>
    <div className="directory-search"><Search size={14} strokeWidth={1.75}/><input ref={input} type="search" aria-label="搜索对话消息" placeholder="搜索对话消息" value={query} onChange={event => { setQuery(event.target.value); setSelected(null); setResultsOpen(true); }} onCompositionStart={() => { composition.current = true; setComposing(true); }} onCompositionEnd={() => { composition.current = false; setComposing(false); }} onKeyDown={event => {
      if (composingKey(event, composition.current)) return;
      if (event.key === 'ArrowDown') { event.preventDefault(); setResultsOpen(true); window.requestAnimationFrame(() => results.current?.querySelector<HTMLButtonElement>('[data-find-result]')?.focus()); }
    }}/>{query && <Button size="sm" variant="quiet" aria-label="清空搜索" onClick={() => { setQuery(''); setSelected(null); input.current?.focus({ preventScroll: true }); }}>清空</Button>}<IconButton size="sm" label="关闭搜索" icon={<X size={16} strokeWidth={1.75}/>} onClick={close}/></div>
    <div className="directory-search-status"><p role="status">{status}</p>{bookmarks.length > 0 && <Button size="sm" variant="quiet" className="shrink-0" title="下一条收藏（Shift+点击：上一条）" onClick={event => jumpBookmark(event.shiftKey)}>★ 收藏 ({bookmarks.length})</Button>}{!!needle && <div className="directory-search-steps"><span>{selectedIndex >= 0 ? `${selectedIndex + 1} / ${locations.length}` : ''}</span><IconButton size="sm" label={resultsOpen ? '收起匹配列表' : '查看匹配列表'} aria-expanded={resultsOpen} icon={<List size={16} strokeWidth={1.75}/>} onClick={() => setResultsOpen(value => !value)}/><IconButton size="sm" label="上一处匹配" title="上一处匹配（Shift + Enter / Shift + F3）" icon={<ArrowUp size={16} strokeWidth={1.75}/>} disabled={!locations.length} onClick={() => step(-1)}/><IconButton size="sm" label="下一处匹配" title="下一处匹配（Enter / F3）" icon={<ArrowDown size={16} strokeWidth={1.75}/>} disabled={!locations.length} onClick={() => step(1)}/></div>}</div>
    {needle && earlier?.error && <div className="directory-search-error"><p role="alert">更早的消息没有载入，请重试。</p><Button size="sm" disabled={earlier.loading || paused} busy={earlier.loading} onClick={() => onEarlier(true)}>继续查找</Button><ErrorDetail text={earlier.error}/></div>}
    <div className="directory-results" ref={results} hidden={!!needle && !resultsOpen} onKeyDown={event => {
      if (composingKey(event, composition.current)) return;
      if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
      const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[data-find-result]')]; const index = buttons.indexOf(event.target as HTMLButtonElement);
      if (index < 0) return;
      event.preventDefault();
      if (event.key === 'ArrowUp' && index === 0) input.current?.focus();
      else buttons[event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : Math.min(buttons.length - 1, Math.max(0, index + (event.key === 'ArrowDown' ? 1 : -1)))]?.focus();
    }}>{locations.map((item, index) => <button type="button" data-find-result key={item.key} aria-current={item.key === selected ? 'true' : undefined} onClick={() => choose(item)}><span>{index + 1}</span><span className="directory-result">{needle && <small>{item.author ?? '消息'}{item.observedAt ? ` · ${new Date(item.observedAt).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })}` : ''}</small>}{needle ? excerpt(item.text ?? item.label, needle) : item.label}</span></button>)}{needle && !locations.length && !partial && <p>未找到匹配消息。</p>}{!needle && !locations.length && <p>输入关键词查找消息。</p>}</div>
  </nav>}</div>;
  return headerSlot ? createPortal(content, headerSlot) : content;
}
