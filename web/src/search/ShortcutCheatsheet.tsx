import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { Command, Compass, Keyboard, LayoutPanelLeft, MessageSquare, Search, X, type LucideIcon } from 'lucide-react';
import { Button, EmptyState, IconButton, Modal } from '../ui';
import {
  SHORTCUT_GROUPS,
  formatShortcutKeys,
  isPrimaryModifier,
  shortcutSearchText,
  type ShortcutEntry,
  type ShortcutGroup,
  type ShortcutGroupId,
} from './commands';

export type ShortcutCheatsheetProps = {
  open: boolean;
  onClose: () => void;
  onOpenCommandPalette?: () => void;
};

const GROUP_ICONS: Record<ShortcutGroupId, LucideIcon> = {
  navigation: Compass,
  conversation: MessageSquare,
  workspace: LayoutPanelLeft,
};

function isEditableTarget(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  if (!node) return false;
  if (node instanceof HTMLElement && node.isContentEditable) return true;
  return !!node.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]');
}

function isInCanvasScope(target: EventTarget | null): boolean {
  const node = target instanceof Element ? target : document.activeElement;
  return !!node?.closest('[data-shortcut-scope="canvas"], .ds-canvas-wrap');
}

function hasOtherOpenModal(): boolean {
  const hasLayout = document.body.getClientRects().length > 0;
  const dialogs = document.querySelectorAll<HTMLElement>('dialog[open], [role="dialog"]');
  for (const node of dialogs) {
    if (node.classList.contains('shortcut-cheatsheet')) continue;
    if (node.closest('[hidden], [inert]')) continue;
    if (node.getClientRects().length > 0 || (!hasLayout && getComputedStyle(node).display !== 'none')) return true;
  }
  return false;
}

function normalizeSearchValue(value: string): string {
  return value.replace(/−/g, '-').toLocaleLowerCase();
}

function entrySearchHaystack(group: ShortcutGroup, item: ShortcutEntry): string {
  const formattedSpaced = item.combos.map(combo => formatShortcutKeys(combo).join(' ')).join(' ');
  const formattedPlus = item.combos.map(combo => formatShortcutKeys(combo).join('+')).join(' ');
  const linked = item.shortcutId ? shortcutSearchText(item.shortcutId) : '';
  return normalizeSearchValue([
    group.title,
    group.description,
    item.label,
    item.description ?? '',
    item.context ?? '',
    item.keywords ?? '',
    item.combos.join(' '),
    formattedSpaced,
    formattedPlus,
    linked,
  ].join(' '));
}

/**
 * Reusable global keyboard trigger for the Shortcut Cheatsheet:
 * - `Ctrl+/` (Windows/Linux) or `⌘+/` (macOS) works anywhere unless `blocked` or another modal is open.
 * - Bare `?` works outside editable controls (`input`, `textarea`, `select`, `[contenteditable]`).
 * Strictly guards against IME composition (`isComposing` / `keyCode === 229`) and open modals.
 */
export function useShortcutCheatsheetKey(onToggle: () => void, blocked = false): void {
  const toggleRef = useRef(onToggle);
  toggleRef.current = onToggle;
  const blockedRef = useRef(blocked);
  blockedRef.current = blocked;

  useEffect(() => {
    let composing = false;
    const onCompositionStart = () => { composing = true; };
    const onCompositionEnd = () => { composing = false; };

    const onKeyDown = (event: KeyboardEvent) => {
      if (blockedRef.current) return;
      if (document.visibilityState === 'hidden') return;
      if (composing || event.isComposing || event.keyCode === 229) return;
      if (event.defaultPrevented || event.repeat) return;

      const isPrimarySlash =
        !event.altKey
        && !event.shiftKey
        && isPrimaryModifier(event)
        && (event.key === '/' || event.code === 'Slash');

      const isBareQuestion =
        !event.ctrlKey
        && !event.metaKey
        && !event.altKey
        && event.key === '?';

      if (!isPrimarySlash && !isBareQuestion) return;
      if (isBareQuestion && (isEditableTarget(event.target) || isInCanvasScope(event.target))) return;
      if (hasOtherOpenModal()) return;

      event.preventDefault();
      toggleRef.current();
    };

    document.addEventListener('keydown', onKeyDown);
    document.addEventListener('compositionstart', onCompositionStart, true);
    document.addEventListener('compositionend', onCompositionEnd, true);
    return () => {
      document.removeEventListener('keydown', onKeyDown);
      document.removeEventListener('compositionstart', onCompositionStart, true);
      document.removeEventListener('compositionend', onCompositionEnd, true);
    };
  }, []);
}

function KeycapCombo({ combo, inline = false }: { combo: string; inline?: boolean }) {
  const caps = formatShortcutKeys(combo);
  const keycapClass = inline ? 'shortcut-keycap shortcut-keycap-inline' : 'shortcut-keycap';
  return (
    <span className="shortcut-combo">
      {caps.map((cap, index) => (
        <kbd key={`${combo}-${index}`} className={keycapClass}>
          {cap}
        </kbd>
      ))}
    </span>
  );
}

/**
 * Categorized keyboard shortcut reference modal with instant search filtering and platform-aware keycaps.
 */
export function ShortcutCheatsheet({ open, onClose, onOpenCommandPalette }: ShortcutCheatsheetProps) {
  const id = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const composingRef = useRef(false);
  const [query, setQuery] = useState('');

  useEffect(() => {
    if (!open) setQuery('');
  }, [open]);

  const trimmed = query.trim();
  const filteredGroups = useMemo(() => {
    if (!trimmed) return SHORTCUT_GROUPS;
    const words = normalizeSearchValue(trimmed).split(/\s+/).filter(Boolean);
    return SHORTCUT_GROUPS.map(group => ({
      ...group,
      items: group.items.filter(item => {
        const haystack = entrySearchHaystack(group, item);
        return words.every(word => haystack.includes(word));
      }),
    })).filter(group => group.items.length > 0);
  }, [trimmed]);

  const totalMatches = useMemo(
    () => filteredGroups.reduce((sum, group) => sum + group.items.length, 0),
    [filteredGroups],
  );

  if (!open) return null;

  function handleOpenCommandPalette() {
    const openPalette = onOpenCommandPalette;
    onClose();
    if (openPalette) {
      window.requestAnimationFrame(() => {
        openPalette();
      });
    }
  }

  return (
    <Modal
      title="快捷键一览"
      onClose={onClose}
      wide
      trackWork={false}
      className="shortcut-cheatsheet"
    >
      <div className="shortcut-cheatsheet-search">
        <Search size={16} aria-hidden />
        <input
          ref={inputRef}
          type="search"
          data-autofocus
          value={query}
          placeholder="搜索快捷键"
          aria-label="搜索快捷键"
          onChange={event => setQuery(event.target.value)}
          onCompositionStart={() => { composingRef.current = true; }}
          onCompositionEnd={() => { composingRef.current = false; }}
          onKeyDown={event => {
            if (composingRef.current || event.nativeEvent.isComposing || event.keyCode === 229) {
              if (event.key === 'Escape' || event.key === 'Enter') event.stopPropagation();
              return;
            }
            if (event.key === 'Escape' && query) {
              event.preventDefault();
              event.stopPropagation();
              setQuery('');
            }
          }}
        />
        {trimmed && (
          <span className="shortcut-search-count" role="status">
            {totalMatches} 项
          </span>
        )}
        {query && (
          <IconButton
            size="sm"
            label="清空筛选"
            icon={<X size={16} />}
            onClick={() => { setQuery(''); inputRef.current?.focus(); }}
          />
        )}
      </div>

      <div className="shortcut-cheatsheet-body">
        {filteredGroups.length > 0 ? (
          <div className="shortcut-group-grid" data-group-count={filteredGroups.length}>
            {filteredGroups.map(group => {
              const GroupIcon = GROUP_ICONS[group.id];
              return (
                <section
                  key={group.id}
                  className="shortcut-group"
                  aria-labelledby={`${id}-group-${group.id}`}
                >
                  <header className="shortcut-group-header">
                    <div className="shortcut-group-title">
                      <GroupIcon size={14} aria-hidden />
                      <h3 id={`${id}-group-${group.id}`}>{group.title}</h3>
                    </div>
                    <span className="shortcut-group-count">{group.items.length}</span>
                  </header>
                  <ul className="shortcut-list" data-single-item={group.items.length === 1 || undefined}>
                    {group.items.map(item => (
                      <li key={item.id} className="shortcut-row">
                        <div className="shortcut-row-info">
                          <div className="shortcut-row-label">
                            <span className="shortcut-name">{item.label}</span>
                            {item.context && (
                              <span className="shortcut-context-pill">{item.context}</span>
                            )}
                          </div>
                          {item.description && (
                            <p className="shortcut-desc">{item.description}</p>
                          )}
                        </div>
                        <div className="shortcut-keys">
                          {item.combos.map((combo, comboIndex) => (
                            <span key={`${item.id}-${combo}`} className="shortcut-combo-group">
                              {comboIndex > 0 && (
                                <span className="shortcut-combo-sep" aria-hidden="true">
                                  {item.comboJoiner ?? '/'}
                                </span>
                              )}
                              <KeycapCombo combo={combo} />
                            </span>
                          ))}
                        </div>
                      </li>
                    ))}
                  </ul>
                </section>
              );
            })}
          </div>
        ) : (
          <EmptyState
            compact
            role="status"
            media="plain"
            icon={<Keyboard size={16} />}
            title={`没有匹配“${trimmed}”的快捷键`}
            action={(
              <Button size="sm" onClick={() => { setQuery(''); inputRef.current?.focus(); }}>
                清空筛选
              </Button>
            )}
          />
        )}
      </div>

      <footer className="shortcut-cheatsheet-footer">
        {onOpenCommandPalette && (
          <Button
            size="sm"
            variant="secondary"
            className="shortcut-palette-trigger"
            icon={<Command size={14} aria-hidden />}
            onClick={handleOpenCommandPalette}
          >
            <span>命令面板</span>
            <KeycapCombo combo="Ctrl+K" inline />
          </Button>
        )}
      </footer>
    </Modal>
  );
}

export default ShortcutCheatsheet;
