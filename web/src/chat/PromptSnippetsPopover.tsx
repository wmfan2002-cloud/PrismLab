import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { BookMarked, Plus, Search, Trash2, X } from 'lucide-react';
import {
  BUILTIN_PROMPT_SNIPPETS,
  CUSTOM_SNIPPET_CATEGORIES,
  PROMPT_SNIPPET_CATEGORIES,
  PROMPT_SNIPPETS_STORAGE_KEY,
  deleteCustomSnippet,
  loadCustomSnippets,
  saveCustomSnippet,
  type PromptSnippet,
} from './promptSnippets';

export type SnippetFilterKind = 'all' | 'builtin' | 'custom';

export type PromptSnippetsPopoverProps = {
  id: string;
  currentDraft: string;
  triggerRef: RefObject<HTMLButtonElement | null>;
  onInsert: (snippet: PromptSnippet) => void;
  onClose: (restoreFocus: boolean) => void;
};

function isImeKeyEvent(event: KeyboardEvent | globalThis.KeyboardEvent): boolean {
  const native = 'nativeEvent' in event ? event.nativeEvent : event;
  return !!native.isComposing || native.keyCode === 229;
}

/**
 * Compact glass popover anchored above the composer toolbar for browsing, searching,
 * quick-inserting, and saving reusable prompt templates without modal detours.
 */
export default function PromptSnippetsPopover({
  id,
  currentDraft,
  triggerRef,
  onInsert,
  onClose,
}: PromptSnippetsPopoverProps) {
  const popoverRef = useRef<HTMLDivElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const titleInputRef = useRef<HTMLInputElement>(null);
  const bodyTextareaRef = useRef<HTMLTextAreaElement>(null);
  const listRef = useRef<HTMLUListElement>(null);

  const [customSnippets, setCustomSnippets] = useState<PromptSnippet[]>(() => loadCustomSnippets());
  const [filter, setFilter] = useState<SnippetFilterKind>('all');
  const [query, setQuery] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);

  const [creating, setCreating] = useState(false);
  const creatingRef = useRef(creating);
  creatingRef.current = creating;
  const [draftTitle, setDraftTitle] = useState('');
  const [draftCategory, setDraftCategory] = useState<string>(PROMPT_SNIPPET_CATEGORIES[0]);
  const [draftBody, setDraftBody] = useState('');
  const [formError, setFormError] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState('');

  // Focus search input cleanly on mount so user can type or press Escape right away.
  useEffect(() => {
    const raf = window.requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(raf);
  }, []);

  // Keep custom snippets synced if edited in another tab.
  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === PROMPT_SNIPPETS_STORAGE_KEY || event.key === null) {
        setCustomSnippets(loadCustomSnippets());
      }
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  // Close cleanly on Escape or outside click, restoring focus to composer textarea when appropriate.
  useEffect(() => {
    const onDocumentPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (popoverRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      const interactive =
        target instanceof Element &&
        !!target.closest('button, a[href], input, textarea, select, summary, [contenteditable="true"], [role="dialog"]');
      onClose(!interactive);
    };

    const onDocumentKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' || isImeKeyEvent(event)) return;
      event.preventDefault();
      event.stopPropagation();
      if (creatingRef.current) {
        setCreating(false);
        setFormError(null);
        window.requestAnimationFrame(() => {
          searchInputRef.current?.focus({ preventScroll: true });
        });
        return;
      }
      onClose(true);
    };

    document.addEventListener('pointerdown', onDocumentPointerDown, true);
    document.addEventListener('keydown', onDocumentKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onDocumentPointerDown, true);
      document.removeEventListener('keydown', onDocumentKeyDown, true);
    };
  }, [onClose, triggerRef]);

  const allSnippets = useMemo<PromptSnippet[]>(
    () => [...customSnippets, ...BUILTIN_PROMPT_SNIPPETS],
    [customSnippets],
  );

  const visibleSnippets = useMemo(() => {
    const pool =
      filter === 'builtin'
        ? BUILTIN_PROMPT_SNIPPETS
        : filter === 'custom'
          ? customSnippets
          : allSnippets;
    const needle = query.trim().toLocaleLowerCase();
    if (!needle) return pool;
    return pool.filter(snippet =>
      `${snippet.title} ${snippet.category} ${snippet.body}`.toLocaleLowerCase().includes(needle),
    );
  }, [allSnippets, customSnippets, filter, query]);

  const clampedActive = visibleSnippets.length > 0 ? Math.max(0, Math.min(activeIndex, visibleSnippets.length - 1)) : -1;

  useEffect(() => {
    setActiveIndex(0);
  }, [filter, query]);

  useEffect(() => {
    if (clampedActive < 0) return;
    const node = listRef.current?.querySelector<HTMLElement>('[data-active="true"]');
    node?.scrollIntoView?.({ block: 'nearest' });
  }, [clampedActive, visibleSnippets.length]);

  function openCreateForm() {
    setCreating(true);
    setDraftTitle('');
    setDraftCategory(PROMPT_SNIPPET_CATEGORIES[0]);
    setDraftBody(currentDraft.trim());
    setFormError(null);
    window.requestAnimationFrame(() => {
      titleInputRef.current?.focus({ preventScroll: true });
    });
  }

  function closeCreateForm() {
    setCreating(false);
    setFormError(null);
    window.requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
  }

  function handleSaveCustom() {
    const title = draftTitle.trim();
    const body = draftBody.trim();
    if (!title) {
      setFormError('请填写模板名称。');
      titleInputRef.current?.focus({ preventScroll: true });
      return;
    }
    if (!body) {
      setFormError('请填写模板内容。');
      bodyTextareaRef.current?.focus({ preventScroll: true });
      return;
    }
    const created = saveCustomSnippet({ title, category: draftCategory, body });
    setCustomSnippets(current => [created, ...current.filter(item => item.id !== created.id)]);
    setCreating(false);
    setFormError(null);
    setQuery('');
    setFilter('custom');
    setActiveIndex(0);
    setAnnouncement(`已保存模板「${created.title}」`);
    window.requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
  }

  function handleDeleteCustom(snippet: PromptSnippet) {
    const updated = deleteCustomSnippet(snippet.id);
    setCustomSnippets(updated);
    setAnnouncement(`已删除模板「${snippet.title}」`);
    window.requestAnimationFrame(() => {
      searchInputRef.current?.focus({ preventScroll: true });
    });
  }

  function handleSearchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (isImeKeyEvent(event)) return;
    if (event.key === 'ArrowDown' && visibleSnippets.length > 0) {
      event.preventDefault();
      setActiveIndex(current => (current + 1) % visibleSnippets.length);
      return;
    }
    if (event.key === 'ArrowUp' && visibleSnippets.length > 0) {
      event.preventDefault();
      setActiveIndex(current => (current - 1 + visibleSnippets.length) % visibleSnippets.length);
      return;
    }
    if (event.key === 'Enter') {
      event.preventDefault();
      if (!creating && clampedActive >= 0 && visibleSnippets[clampedActive]) {
        onInsert(visibleSnippets[clampedActive]);
      }
    }
  }

  const canSaveDraft = draftTitle.trim().length > 0 && draftBody.trim().length > 0;

  return (
    <div
      ref={popoverRef}
      id={id}
      className="prompt-snippets-popover"
      role="dialog"
      aria-label="提示词模板"
      aria-modal="false"
    >
      <header className="prompt-snippets-header">
        <div className="prompt-snippets-heading">
          <BookMarked size={14} strokeWidth={1.75} aria-hidden="true" />
          <span>提示词模板</span>
        </div>
        <button
          type="button"
          className="prompt-snippets-close"
          aria-label="关闭提示词模板"
          title="关闭（Esc）"
          onClick={() => onClose(true)}
        >
          <X size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </header>

      <div className="prompt-snippets-controls">
        <div className="prompt-snippets-search">
          <Search size={14} strokeWidth={1.75} aria-hidden="true" />
          <input
            ref={searchInputRef}
            type="search"
            value={query}
            placeholder="搜索模板"
            aria-label="搜索模板"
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

        <div className="prompt-snippets-bar">
          <div className="prompt-snippets-filters" role="group" aria-label="模板来源筛选">
            <button
              type="button"
              className="prompt-snippets-filter"
              aria-pressed={filter === 'all'}
              onClick={() => setFilter('all')}
            >
              <span>全部</span>
              <span className="prompt-snippets-filter-count">{allSnippets.length}</span>
            </button>
            <button
              type="button"
              className="prompt-snippets-filter"
              aria-pressed={filter === 'builtin'}
              onClick={() => setFilter('builtin')}
            >
              <span>内置</span>
            </button>
            <button
              type="button"
              className="prompt-snippets-filter"
              aria-pressed={filter === 'custom'}
              onClick={() => setFilter('custom')}
            >
              <span>我的模板</span>
              {customSnippets.length > 0 && (
                <span className="prompt-snippets-filter-count">{customSnippets.length}</span>
              )}
            </button>
          </div>

          <button
            type="button"
            className="prompt-snippets-create-toggle"
            aria-expanded={creating}
            onClick={() => (creating ? closeCreateForm() : openCreateForm())}
          >
            <Plus size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>存为模板</span>
          </button>
        </div>
      </div>

      {creating && (
        <div className="prompt-snippets-form" role="group" aria-label="保存模板">
          <div className="prompt-snippets-form-row">
            <input
              ref={titleInputRef}
              type="text"
              className="prompt-snippets-input"
              maxLength={60}
              value={draftTitle}
              placeholder="如：消融实验对比"
              aria-label="模板名称"
              onChange={event => {
                setDraftTitle(event.target.value);
                if (formError) setFormError(null);
              }}
              onKeyDown={event => {
                if (isImeKeyEvent(event)) return;
                if (event.key === 'Enter') {
                  event.preventDefault();
                  if (draftBody.trim()) handleSaveCustom();
                  else bodyTextareaRef.current?.focus({ preventScroll: true });
                }
              }}
            />
            <select
              className="prompt-snippets-select"
              value={draftCategory}
              aria-label="模板分类"
              onChange={event => setDraftCategory(event.target.value)}
            >
              {CUSTOM_SNIPPET_CATEGORIES.map(category => (
                <option key={category} value={category}>
                  {category}
                </option>
              ))}
            </select>
          </div>

          <textarea
            ref={bodyTextareaRef}
            rows={3}
            maxLength={8000}
            className="prompt-snippets-textarea"
            value={draftBody}
            placeholder="正文，可用 {{占位符}}"
            aria-label="模板正文"
            onChange={event => {
              setDraftBody(event.target.value);
              if (formError) setFormError(null);
            }}
            onKeyDown={event => {
              if (isImeKeyEvent(event)) return;
              if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
                event.preventDefault();
                handleSaveCustom();
              }
            }}
          />

          {formError && (
            <p className="prompt-snippets-form-error" role="alert">
              {formError}
            </p>
          )}

          <div className="prompt-snippets-form-actions">
            <div className="prompt-snippets-form-buttons">
              <button type="button" className="prompt-snippets-btn-secondary" onClick={closeCreateForm}>
                取消
              </button>
              <button
                type="button"
                className="prompt-snippets-btn-primary"
                disabled={!canSaveDraft}
                onClick={handleSaveCustom}
              >
                保存模板
              </button>
            </div>
          </div>
        </div>
      )}

      <ul ref={listRef} className="prompt-snippets-list" aria-label="模板列表">
        {visibleSnippets.map((snippet, index) => {
          const isActive = index === clampedActive;
          const isCustom = snippet.source === 'custom';
          return (
            <li
              key={snippet.id}
              className="prompt-snippet-item"
              data-active={isActive ? 'true' : undefined}
              onMouseEnter={() => setActiveIndex(index)}
            >
              <button
                type="button"
                className="prompt-snippet-card"
                onClick={() => onInsert(snippet)}
              >
                <span className="prompt-snippet-card-head">
                  <strong className="prompt-snippet-title" title={snippet.title}>
                    {snippet.title}
                  </strong>
                  <span className={`prompt-snippet-badge${isCustom ? ' is-custom' : ''}`}>
                    {snippet.category}
                  </span>
                </span>
                <p className="prompt-snippet-excerpt">{snippet.body}</p>
              </button>
              {isCustom && (
                <button
                  type="button"
                  className="prompt-snippet-delete"
                  aria-label={`删除模板 ${snippet.title}`}
                  title="删除模板"
                  onClick={event => {
                    event.stopPropagation();
                    handleDeleteCustom(snippet);
                  }}
                >
                  <Trash2 size={14} strokeWidth={1.75} aria-hidden="true" />
                </button>
              )}
            </li>
          );
        })}

        {visibleSnippets.length === 0 && (
          <li className="prompt-snippets-empty">
            {filter === 'custom' && customSnippets.length === 0 && !query.trim() ? (
              <>
                <p>还没有自定义模板。</p>
                {!creating && (
                  <button
                    type="button"
                    className="prompt-snippets-btn-secondary"
                    onClick={openCreateForm}
                  >
                    <Plus size={12} strokeWidth={1.75} aria-hidden="true" />
                    <span>存为模板</span>
                  </button>
                )}
              </>
            ) : (
              <p>没有匹配「{query.trim()}」的模板。</p>
            )}
          </li>
        )}
      </ul>

      <footer className="prompt-snippets-footer" aria-hidden="true">
        <span>Enter 插入</span>
        <span>Esc 关闭</span>
      </footer>

      <span className="sr-only" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}
