import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from 'react';
import { CircleAlert, CircleCheck, CircleDashed, GitBranch, LoaderCircle } from 'lucide-react';

export type LineageNodeRef = {
  conversationId: string;
  title: string;
  /** Optional source message snippet or turn label where the fork branched. */
  forkSourceLabel?: string | null;
  status?: 'running' | 'needs_user' | 'idle' | 'settled';
};

export type LineageNavStripProps = {
  current: LineageNodeRef;
  /** Ancestors from root down to direct parent (empty if root conversation). */
  ancestors: readonly LineageNodeRef[];
  /** Direct child forks created from this conversation (empty if none). */
  childrenForks: readonly LineageNodeRef[];
  onNavigate: (conversationId: string) => void;
  className?: string;
};

export type LineageBreadcrumbItem =
  | { kind: 'node'; node: LineageNodeRef; isCurrent: boolean }
  | { kind: 'gap'; hidden: number };

/**
 * A fork is a new Lab conversation on its own native session; the tooltip sits on the branch chip and
 * the strip repeats the rule quietly beside the trail, so neither line implies a shared session.
 */
export const LINEAGE_ISOLATION_TOOLTIP = '独立原生会话，分支修改与删除不影响原对话';
export const LINEAGE_ISOLATION_NOTE = '独立对话 · 删除分支不影响原对话';

/**
 * Root → … → parent → current. `maxVisible` counts conversation nodes, not the gap marker, and never
 * shrinks below root + parent + current: a lineage that hides its own origin or its direct parent is useless.
 */
export function buildLineageBreadcrumb(
  ancestors: readonly LineageNodeRef[],
  current: LineageNodeRef,
  maxVisible = 3,
): LineageBreadcrumbItem[] {
  const requested = Number.isFinite(maxVisible) ? Math.floor(maxVisible) : 3;
  const floor = ancestors.length === 0 ? 1 : ancestors.length === 1 ? 2 : 3;
  const limit = Math.max(requested, floor);
  const total = ancestors.length + 1;
  const currentItem: LineageBreadcrumbItem = { kind: 'node', node: current, isCurrent: true };

  if (total <= limit) {
    return [
      ...ancestors.map((node): LineageBreadcrumbItem => ({ kind: 'node', node, isCurrent: false })),
      currentItem,
    ];
  }

  // Only reachable with 3+ ancestors, so the tail below always has a root and a direct parent.
  const items: LineageBreadcrumbItem[] = [{ kind: 'node', node: ancestors[0], isCurrent: false }];
  const middle = ancestors.slice(1, -1);
  const keepCount = limit - 3;
  const kept = keepCount > 0 ? middle.slice(middle.length - keepCount) : [];
  const hidden = middle.length - kept.length;
  if (hidden > 0) items.push({ kind: 'gap', hidden });
  for (const node of kept) items.push({ kind: 'node', node, isCurrent: false });
  items.push({ kind: 'node', node: ancestors[ancestors.length - 1], isCurrent: false });
  items.push(currentItem);
  return items;
}

const STATUS_META = {
  running: { label: '运行中', Icon: LoaderCircle },
  needs_user: { label: '待你处理', Icon: CircleAlert },
  idle: { label: '空闲', Icon: CircleDashed },
  settled: { label: '已结束', Icon: CircleCheck },
} satisfies Record<NonNullable<LineageNodeRef['status']>, { label: string; Icon: typeof LoaderCircle }>;

function displayTitle(node: LineageNodeRef): string {
  return node.title.trim() || '未命名对话';
}

/**
 * Compact single-row lineage breadcrumb for the conversation header. Ordinary conversations render
 * nothing; branched ones show only the parent chain and their direct forks, never the left project tree.
 * Strict CSP: no inline styles, no CSS import — the stylesheet is registered centrally in `styles.css`.
 */
export function LineageNavStrip({
  current,
  ancestors,
  childrenForks,
  onNavigate,
  className,
}: LineageNavStripProps) {
  const menuId = useId();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [menuOpen, setMenuOpen] = useState(false);

  const closeMenu = useCallback((restoreFocus = false) => {
    setMenuOpen(false);
    if (restoreFocus) {
      window.requestAnimationFrame(() => triggerRef.current?.focus({ preventScroll: true }));
    }
  }, []);

  const navigate = useCallback((conversationId: string) => {
    setMenuOpen(false);
    onNavigate(conversationId);
  }, [onNavigate]);

  // Popovers belong to one fork list and one conversation; neither may leave an orphan panel behind.
  useEffect(() => {
    setMenuOpen(false);
  }, [current.conversationId]);

  useEffect(() => {
    if (childrenForks.length === 0) setMenuOpen(false);
  }, [childrenForks.length]);

  // Outside pointerdown and Escape dismissal, plus first-item focus for keyboard users.
  useEffect(() => {
    if (!menuOpen) return;
    menuRef.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus({ preventScroll: true });

    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (menuRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      closeMenu(false);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      if (event.isComposing || event.keyCode === 229) return;
      // A modal owns Escape; the fork menu must not close under it as a second dismissal.
      if (document.querySelector('[role="dialog"][aria-modal="true"]:not([hidden]):not([inert])')) return;
      event.preventDefault();
      closeMenu(true);
      event.stopPropagation();
    };

    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [menuOpen, closeMenu]);

  const forkSource = (current.forkSourceLabel ?? '').trim();
  if (ancestors.length === 0 && childrenForks.length === 0 && !forkSource) return null;

  const crumbs = buildLineageBreadcrumb(ancestors, current);
  const forksNeedingYou = childrenForks.filter(child => child.status === 'needs_user').length;
  const stripClass = ['lineage-nav-strip', className].filter(Boolean).join(' ');

  const onMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Tab') {
      // Backwards Tab would otherwise step past the trigger the menu is about to focus.
      if (event.shiftKey) event.preventDefault();
      setMenuOpen(false);
      triggerRef.current?.focus({ preventScroll: true });
      return;
    }
    const items = Array.from(menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []);
    if (items.length === 0) return;
    const activeIndex = items.indexOf(document.activeElement as HTMLButtonElement);
    let nextIndex: number | null = null;
    if (event.key === 'ArrowDown') nextIndex = activeIndex < 0 ? 0 : (activeIndex + 1) % items.length;
    else if (event.key === 'ArrowUp') nextIndex = activeIndex < 0 ? items.length - 1 : (activeIndex - 1 + items.length) % items.length;
    else if (event.key === 'Home') nextIndex = 0;
    else if (event.key === 'End') nextIndex = items.length - 1;
    if (nextIndex === null) return;
    event.preventDefault();
    items[nextIndex]?.focus();
  };

  return (
    <nav className={stripClass} aria-label="对话血缘">
      <div className="lineage-nav-scroll">
        <GitBranch className="lineage-nav-route" size={11} aria-hidden="true" />
        <ol className="lineage-nav-trail">
          {crumbs.map((item, index) => item.kind === 'gap' ? (
            <li className="lineage-nav-crumb" key={`gap-${index}`}>
              <span className="lineage-nav-gap" aria-hidden="true" title={`省略 ${item.hidden} 层祖先`}>…</span>
              <span className="sr-only">省略 {item.hidden} 层祖先</span>
            </li>
          ) : (
            <li className="lineage-nav-crumb" key={`${item.node.conversationId}-${index}`}>
              {item.isCurrent ? (
                <span
                  className="lineage-nav-node lineage-nav-current"
                  aria-current="page"
                  title={displayTitle(item.node)}
                >
                  {displayTitle(item.node)}
                </span>
              ) : (
                <button
                  type="button"
                  className="lineage-nav-node"
                  title={displayTitle(item.node)}
                  onClick={() => navigate(item.node.conversationId)}
                >
                  {displayTitle(item.node)}
                </button>
              )}
            </li>
          ))}
        </ol>
        {forkSource ? (
          <span className="lineage-nav-fork" title={LINEAGE_ISOLATION_TOOLTIP}>{`分叉自 · ${forkSource}`}</span>
        ) : null}
      </div>
      <div className="lineage-nav-end">
        <span className="lineage-nav-isolation">{LINEAGE_ISOLATION_NOTE}</span>
        {childrenForks.length > 0 ? (
          <div className="lineage-nav-branches">
            <button
              ref={triggerRef}
              type="button"
              className="lineage-nav-branch-pill"
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              aria-controls={menuOpen ? menuId : undefined}
              data-attention={forksNeedingYou > 0 ? 'needs_user' : undefined}
              onClick={() => setMenuOpen(open => !open)}
            >
              <GitBranch size={11} aria-hidden="true" />
              分支 ({childrenForks.length})
              {forksNeedingYou > 0 ? (
                <span className="sr-only">，{forksNeedingYou} 个分支待你处理</span>
              ) : null}
            </button>
            {menuOpen ? (
              <div
                id={menuId}
                ref={menuRef}
                className="lineage-nav-menu"
                role="menu"
                aria-label="子分支对话"
                onKeyDown={onMenuKeyDown}
              >
                {childrenForks.map(child => {
                  const statusMeta = child.status ? STATUS_META[child.status] : null;
                  const StatusIcon = statusMeta?.Icon;
                  return (
                    <button
                      key={child.conversationId}
                      type="button"
                      role="menuitem"
                      tabIndex={-1}
                      className="lineage-nav-menu-item"
                      title={displayTitle(child)}
                      onClick={() => navigate(child.conversationId)}
                    >
                      <span className="lineage-nav-menu-title">{displayTitle(child)}</span>
                      {statusMeta && StatusIcon ? (
                        <span className="lineage-nav-menu-status" data-status={child.status}>
                          <span className="lineage-nav-status-glyph">
                            <StatusIcon
                              size={12}
                              aria-hidden="true"
                              className={child.status === 'running' ? 'lineage-nav-spin' : undefined}
                            />
                          </span>
                          <span className="lineage-nav-status-label">{statusMeta.label}</span>
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
            ) : null}
          </div>
        ) : null}
      </div>
    </nav>
  );
}

export default LineageNavStrip;
