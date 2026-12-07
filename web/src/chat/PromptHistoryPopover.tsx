import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { Clock, History, Search, Trash2, X } from 'lucide-react';

export type PromptHistoryScope = 'conversation' | 'project';

export interface PromptHistoryEntry {
  id: string;
  text: string;
  timestampMs: number;
  conversationId?: string;
  conversationName?: string;
}

export interface PromptHistoryPopoverProps {
  open: boolean;
  onClose: () => void;
  entries: PromptHistoryEntry[];
  scope: PromptHistoryScope;
  onScopeChange?: (scope: PromptHistoryScope) => void;
  onSelect: (text: string) => void;
  onDelete?: (id: string) => void;
  onClear?: () => void;
  id?: string;
  triggerRef?: RefObject<HTMLButtonElement | null>;
}

function isImeKeyEvent(event: KeyboardEvent | globalThis.KeyboardEvent): boolean {
  const native = 'nativeEvent' in event ? event.nativeEvent : event;
  return Boolean(native.isComposing || native.keyCode === 229);
}

function formatRelativeTime(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - timestampMs) / 1000));
  if (diffSec < 60) return '刚刚';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  const date = new Date(timestampMs);
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  if (diffSec < 86400 * 2) return `昨天 ${hh}:${mm}`;
  return `${date.getMonth() + 1}/${date.getDate()} ${hh}:${mm}`;
}

function formatFullTimestamp(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return '';
  try {
    return new Date(timestampMs).toLocaleString();
  } catch {
    return '';
  }
}

function firstLineTitle(text: string): string {
  const first = text
    .replace(/\r\n?/g, '\n')
    .split('\n')
    .map(line => line.trim())
    .find(Boolean);
  return first || text.trim();
}

/**
 * Compact glass popover sibling to `PromptSnippetsPopover` for browsing, searching,
 * and re-inserting recent prompt history into the composer draft (never auto-sends).
 * Strict CSP: zero inline styles.
 */
export function PromptHistoryPopover({
  open,
  onClose,
  entries,
  scope,
  onScopeChange,
  onSelect,
  onDelete,
  onClear,
  id = 'prompt-history-popover',
  triggerRef,
}: PromptHistoryPopoverProps) {
  const popoverRef = useRef<HTMLDivElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);

  const [query, setQuery] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);
  const [confirmClear, setConfirmClear] = useState(false);
  const [announcement, setAnnouncement] = useState('');

  // Focus search input cleanly when opened and reset transient confirm state.
  useEffect(() => {
    if (!open) {
      setConfirmClear(false);
      return;
    }
    const raf = window.requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(raf);
  }, [open]);

  // Close cleanly on Escape or outside pointerdown while open.
  useEffect(() => {
    if (!open) return;

    const onDocumentPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (popoverRef.current?.contains(target) || triggerRef?.current?.contains(target)) return;
      onClose();
    };

    const onDocumentKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' || isImeKeyEvent(event)) return;
      event.preventDefault();
      event.stopPropagation();
      if (confirmClear) {
        setConfirmClear(false);
        searchInputRef.current?.focus({ preventScroll: true });
        return;
      }
      onClose();
    };

    document.addEventListener('pointerdown', onDocumentPointerDown, true);
    document.addEventListener('keydown', onDocumentKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onDocumentPointerDown, true);
      document.removeEventListener('keydown', onDocumentKeyDown, true);
    };
  }, [open, onClose, triggerRef, confirmClear]);

  const filteredEntries = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    if (!needle) return entries;
    return entries.filter(entry =>
      `${entry.text} ${entry.conversationName ?? ''}`.toLocaleLowerCase().includes(needle),
    );
  }, [entries, query]);

  const clampedActive =
    filteredEntries.length > 0 ? Math.max(0, Math.min(activeIndex, filteredEntries.length - 1)) : -1;

  useEffect(() => {
    setActiveIndex(0);
  }, [query, scope]);

  useEffect(() => {
    if (!open || clampedActive < 0) return;
    const node = listRef.current?.querySelector<HTMLElement>('[data-active="true"]');
    node?.scrollIntoView?.({ block: 'nearest' });
  }, [open, clampedActive, filteredEntries.length]);

  if (!open) return null;

  function handleSelectEntry(entry: PromptHistoryEntry) {
    onSelect(entry.text);
    onClose();
  }

  function handleDeleteEntry(entry: PromptHistoryEntry) {
    if (!onDelete) return;
    onDelete(entry.id);
    setAnnouncement('已删除一条输入历史');
    window.requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
  }

  function handleConfirmClear() {
    if (!onClear) return;
    onClear();
    setConfirmClear(false);
    setQuery('');
    setAnnouncement('已清空输入历史');
    window.requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
  }

  function handleSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (isImeKeyEvent(event)) return;
    if (event.key === 'ArrowDown' && filteredEntries.length > 0) {
      event.preventDefault();
      setActiveIndex(current => (current + 1) % filteredEntries.length);
      return;
    }
    if (event.key === 'ArrowUp' && filteredEntries.length > 0) {
      event.preventDefault();
      setActiveIndex(current => (current - 1 + filteredEntries.length) % filteredEntries.length);
      return;
    }
    if (event.key === 'Enter') {
      event.preventDefault();
      if (clampedActive >= 0 && filteredEntries[clampedActive]) {
        handleSelectEntry(filteredEntries[clampedActive]);
      }
    }
  }

  return (
    <div
      ref={popoverRef}
      id={id}
      className="prompt-snippets-popover prompt-history-popover"
      role="dialog"
      aria-label="输入历史"
      aria-modal="false"
    >
      <header className="prompt-snippets-header prompt-history-header">
        <div className="prompt-snippets-heading">
          <History size={14} strokeWidth={1.75} aria-hidden="true" />
          <span>输入历史</span>
        </div>
        <button
          type="button"
          className="prompt-snippets-close"
          aria-label="关闭输入历史"
          title="关闭（Esc）"
          onClick={onClose}
        >
          <X size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </header>

      <div className="prompt-snippets-controls prompt-history-controls">
        <div className="prompt-snippets-search prompt-history-search">
          <Search size={14} strokeWidth={1.75} aria-hidden="true" />
          <input
            ref={searchInputRef}
            type="search"
            value={query}
            placeholder="搜索历史"
            aria-label="搜索历史"
            onChange={event => setQuery(event.target.value)}
            onKeyDown={handleSearchKeyDown}
          />
          {query && (
            <button
              type="button"
              className="prompt-snippets-search-clear"
              aria-label="清空搜索"
              onClick={() => {
                setQuery('');
                searchInputRef.current?.focus({ preventScroll: true });
              }}
            >
              <X size={14} strokeWidth={1.75} aria-hidden="true" />
            </button>
          )}
        </div>

        {(onScopeChange || (onClear && entries.length > 0)) && (
          <div className="prompt-snippets-bar prompt-history-bar">
            {onScopeChange ? (
              <div className="prompt-snippets-filters prompt-history-filters" role="group" aria-label="历史范围">
                <button
                  type="button"
                  className="prompt-snippets-filter"
                  aria-pressed={scope === 'conversation'}
                  onClick={() => onScopeChange('conversation')}
                >
                  <span>当前对话</span>
                  {scope === 'conversation' && entries.length > 0 && (
                    <span className="prompt-snippets-filter-count">{entries.length}</span>
                  )}
                </button>
                <button
                  type="button"
                  className="prompt-snippets-filter"
                  aria-pressed={scope === 'project'}
                  onClick={() => onScopeChange('project')}
                >
                  <span>当前项目</span>
                  {scope === 'project' && entries.length > 0 && (
                    <span className="prompt-snippets-filter-count">{entries.length}</span>
                  )}
                </button>
              </div>
            ) : (
              <span className="prompt-snippets-filter-count">{entries.length} 条记录</span>
            )}

            {onClear && entries.length > 0 && (
              confirmClear ? (
                <div className="prompt-snippets-form-buttons" role="group" aria-label="确认清空历史">
                  <button
                    type="button"
                    className="prompt-snippets-btn-secondary"
                    onClick={() => setConfirmClear(false)}
                  >
                    取消
                  </button>
                  <button
                    type="button"
                    className="prompt-snippets-btn-primary"
                    onClick={handleConfirmClear}
                  >
                    确认清空
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  className="prompt-snippets-create-toggle"
                  onClick={() => setConfirmClear(true)}
                >
                  <Trash2 size={12} strokeWidth={1.75} aria-hidden="true" />
                  <span>清空</span>
                </button>
              )
            )}
          </div>
        )}
      </div>

      <ul ref={listRef} className="prompt-snippets-list prompt-history-list" aria-label="历史列表">
        {filteredEntries.map((entry, index) => {
          const isActive = index === clampedActive;
          const relTime = formatRelativeTime(entry.timestampMs);
          const fullTime = formatFullTimestamp(entry.timestampMs);
          const previewTitle = firstLineTitle(entry.text);

          return (
            <li
              key={entry.id}
              className="prompt-snippet-item prompt-history-item"
              data-active={isActive ? 'true' : undefined}
              onMouseEnter={() => setActiveIndex(index)}
            >
              <button
                type="button"
                className="prompt-snippet-card prompt-history-card"
                onClick={() => handleSelectEntry(entry)}
              >
                <span className="prompt-snippet-card-head">
                  <strong className="prompt-snippet-title" title={previewTitle}>
                    {previewTitle}
                  </strong>
                  {relTime && (
                    <span className="prompt-snippet-badge prompt-history-time" title={fullTime || undefined}>
                      {relTime}
                    </span>
                  )}
                </span>
                <p className="prompt-snippet-excerpt prompt-history-excerpt">{entry.text}</p>
                {scope === 'project' && entry.conversationName && (
                  <span className="prompt-snippets-form-hint">{entry.conversationName}</span>
                )}
              </button>
              {onDelete && (
                <button
                  type="button"
                  className="prompt-snippet-delete prompt-history-delete"
                  aria-label="删除记录"
                  title="删除记录"
                  onClick={event => {
                    event.stopPropagation();
                    handleDeleteEntry(entry);
                  }}
                >
                  <Trash2 size={14} strokeWidth={1.75} aria-hidden="true" />
                </button>
              )}
            </li>
          );
        })}

        {filteredEntries.length === 0 && (
          <li className="prompt-snippets-empty prompt-history-empty">
            <Clock size={16} strokeWidth={1.75} aria-hidden="true" />
            {entries.length === 0 ? (
              <p>{scope === 'conversation' ? '还没有发送过消息。' : '当前项目还没有输入历史。'}</p>
            ) : (
              <p>没有匹配「{query.trim()}」的记录。</p>
            )}
          </li>
        )}
      </ul>

      <footer className="prompt-snippets-footer prompt-history-footer" aria-hidden="true">
        <span>Enter 插入草稿</span>
        <span>Esc 关闭</span>
      </footer>

      <span className="sr-only" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}

export default PromptHistoryPopover;
