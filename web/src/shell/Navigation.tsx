import { createContext, useEffect, useId, useRef, useState, type ReactNode, type Ref } from 'react';
import { ChevronDown, Settings2, type LucideIcon } from 'lucide-react';
import { IconButton } from '../ui/Button';

/**
 * One entry of the workbench navigation rail. Top-level pages are data: a later page is one more entry in the
 * caller's list (see `channelSettingsEntry`), with no change to the rail itself.
 */
export type NavEntry = { id: string; label: string; shortLabel?: string; icon: LucideIcon; active?: boolean; disabled?: boolean; onSelect: () => void };
export const NavigationSectionActions = createContext<HTMLElement | null>(null);

export function NavList({ items, label = '工作台导航', compact = false }: { items: NavEntry[]; label?: string; compact?: boolean }) {
  return <nav className={`nav-group${compact ? ' compact-nav' : ''}`} aria-label={label}>{items.map(item => <button key={item.id} className={`nav-item ${item.active ? 'active' : ''}`} aria-label={item.label} title={compact ? item.label : undefined} aria-current={item.active ? 'page' : undefined} disabled={item.disabled} onClick={item.onSelect}><item.icon size={14} strokeWidth={1.75}/><span>{compact ? item.shortLabel ?? item.label : item.label}</span>{item.active && <span className="nav-marker"/>}</button>)}</nav>;
}

/** Groups remain mounted: collapsing navigation must not discard drafts or the Ctrl-K listener. */
export function NavSection({ label, icon: Icon, expanded, current, disabled, compact, count, onToggle, children }: {
  label: string; icon: LucideIcon; expanded: boolean; current?: string; disabled?: boolean; compact?: boolean; count?: number; onToggle: () => void; children: ReactNode;
}) {
  const id = useId();
  const [actions, setActions] = useState<HTMLDivElement | null>(null);
  return <section className={`navigation-section${current ? ' current-section' : ''}`}><div className="navigation-section-head"><button type="button" className="navigation-section-trigger" aria-label={label} aria-expanded={expanded && !compact} aria-controls={id} disabled={disabled} onClick={onToggle}><Icon size={14} strokeWidth={1.75}/><span><strong>{label}</strong>{current && !expanded && !compact && <small>{current}</small>}</span>{!!count && !expanded && <span className="navigation-section-count">{count}</span>}<ChevronDown size={12} strokeWidth={1.75}/></button><div ref={setActions} className="navigation-section-actions" hidden={!expanded || compact}/></div><div id={id} className="navigation-section-body" hidden={!expanded || compact}><NavigationSectionActions.Provider value={actions}>{children}</NavigationSectionActions.Provider></div></section>;
}

/** Small grouped navigation, not a modal or an execution decision. Tab stays native; Escape returns to its trigger. */
export function NavigationMenu({ label, title, icon, disabled = false, children, className = '', chatFocus = false, triggerRef }: { label: string; title?: string; icon?: ReactNode; disabled?: boolean; children: ReactNode; className?: string; chatFocus?: boolean; triggerRef?: Ref<HTMLButtonElement> }) {
  const id = useId(); const [open, setOpen] = useState(false); const root = useRef<HTMLDivElement>(null); const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    root.current?.querySelector<HTMLElement>('.navigation-menu-panel button:not(:disabled)')?.focus();
    const outside = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
    document.addEventListener('pointerdown', outside); return () => document.removeEventListener('pointerdown', outside);
  }, [open]);
  const triggerProps = { ref: (element: HTMLButtonElement | null) => { trigger.current = element; if (typeof triggerRef === 'function') triggerRef(element); else if (triggerRef) triggerRef.current = element; }, 'data-chat-focus': chatFocus || undefined, 'aria-expanded': open && !disabled, 'aria-controls': id, disabled, onClick: () => setOpen(value => !value) };
  return <div ref={root} className={`navigation-menu ${className}`} onKeyDown={event => { if (open && event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setOpen(false); trigger.current?.focus(); } }}>{icon ? <IconButton {...triggerProps} className="navigation-menu-icon" label={label} icon={icon}/> : <button type="button" className="button quiet small navigation-menu-trigger" aria-label={label} {...triggerProps}>{title ?? label}<ChevronDown size={14} strokeWidth={1.75}/></button>}{open && !disabled && <div id={id} className="navigation-menu-panel" role="group" aria-label={label} onClick={event => { if ((event.target as Element).closest('button:not(:disabled)')) { setOpen(false); trigger.current?.focus(); } }}>{children}</div>}</div>;
}

/** Stable navigation id of the user-level settings page. */
export const CHANNEL_SETTINGS = 'settings-channels';
export function channelSettingsEntry(active: boolean, disabled: boolean, onSelect: () => void): NavEntry {
  return { id: CHANNEL_SETTINGS, label: '设置', icon: Settings2, active, disabled, onSelect };
}

const NAVIGATE = 'prismlab:navigate';
/**
 * Ask the application shell to open a top-level page by its navigation id, e.g. `requestNavigation(CHANNEL_SETTINGS)`
 * from another view. The shell decides: while navigation is locked (an unresolved command or an open dialog/flow) the
 * request is ignored. Returns whether the shell opened the page.
 */
export function requestNavigation(id: string): boolean { return !window.dispatchEvent(new CustomEvent<string>(NAVIGATE, { detail: id, cancelable: true })); }
const activeNavigationCancels = new Set<() => void>();
let navigationListenerCount = 0;

function cancelPendingNavigationRetries() {
  for (const cancel of [...activeNavigationCancels]) cancel();
}

/**
 * For a dialog's link that closes the dialog and leaves: the closing dialog itself still holds the navigation lock until
 * the shell has re-rendered, so the request is repeated briefly. If another lock remains (an enclosing flow or a pending
 * command), it is dropped and the user stays where the dialog was opened.
 */
export function requestNavigationAfterClose(
  id: string,
  attempts = 20,
  interval = 25,
  completion?: { signal?: AbortSignal; onResult: (opened: boolean) => void },
): () => void {
  if (completion?.signal?.aborted) return () => {};
  const deadline = Date.now() + attempts * interval;
  let timerId: number | null = null;
  let cancelled = false;

  const cleanup = () => {
    if (timerId !== null) {
      window.clearTimeout(timerId);
      timerId = null;
    }
    completion?.signal?.removeEventListener('abort', cancel);
    activeNavigationCancels.delete(cancel);
  };

  const cancel = () => {
    if (cancelled) return;
    cancelled = true;
    cleanup();
  };

  activeNavigationCancels.add(cancel);
  completion?.signal?.addEventListener('abort', cancel, { once: true });

  const attempt = (left: number) => {
    timerId = null;
    if (cancelled || completion?.signal?.aborted) {
      cancel();
      return;
    }
    if (left < attempts && Date.now() > deadline) {
      cleanup();
      completion?.onResult(false);
      return;
    }
    const opened = requestNavigation(id);
    if (cancelled || completion?.signal?.aborted) {
      cancel();
      return;
    }
    // Always try once; drop subsequent retries once the deadline expires so an old dialog never redirects a later view.
    if (!opened && left > 1 && Date.now() <= deadline) {
      timerId = window.setTimeout(() => attempt(left - 1), interval);
    } else {
      cleanup();
      completion?.onResult(opened);
    }
  };
  timerId = window.setTimeout(() => attempt(attempts), 0);
  return cancel;
}
/** `handler` returns true when it opened the page, which `requestNavigation` reports to the caller. */
export function useNavigationRequests(handler: (id: string) => boolean) {
  const latest = useRef(handler); latest.current = handler;
  useEffect(() => {
    navigationListenerCount += 1;
    const listener = (event: Event) => { const id = (event as CustomEvent<unknown>).detail; if (typeof id === 'string' && latest.current(id)) event.preventDefault(); };
    window.addEventListener(NAVIGATE, listener);
    return () => {
      window.removeEventListener(NAVIGATE, listener);
      navigationListenerCount = Math.max(0, navigationListenerCount - 1);
      if (navigationListenerCount === 0) cancelPendingNavigationRetries();
    };
  }, []);
}
