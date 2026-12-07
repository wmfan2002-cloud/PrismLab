import { useEffect, useRef } from 'react';

export type PaneShortcutTarget = 'summary' | 'files' | 'diff' | 'timetravel' | 'browser';

export type SnapLayoutPreset = 'focus' | 'split' | 'wide';

export interface SnapLayoutPresetMeta {
  readonly id: SnapLayoutPreset;
  readonly label: string;
  readonly description: string;
}

export const SNAP_LAYOUT_PRESETS: readonly SnapLayoutPresetMeta[] = [
  {
    id: 'focus',
    label: '专注对话',
    description: '专注对话 · 收起右侧工作区',
  },
  {
    id: 'split',
    label: '双栏协作',
    description: '双栏协作 · 对话与工作区并排',
  },
  {
    id: 'wide',
    label: '宽工作区',
    description: '宽工作区 · 扩展右侧面板视野',
  },
];

export type PaneShortcutKey = 'b' | 't' | 'f' | 'd' | 's';

export interface PaneShortcutHint {
  readonly target: PaneShortcutTarget;
  readonly key: Uppercase<PaneShortcutKey>;
  readonly label: string;
  readonly description: string;
}

export const DEFAULT_PANE_SHORTCUT_MAP: Readonly<Record<PaneShortcutKey, PaneShortcutTarget>> = {
  b: 'browser',
  t: 'timetravel',
  f: 'files',
  d: 'diff',
  s: 'summary',
};

export const PANE_SHORTCUT_HINTS: Readonly<Record<PaneShortcutTarget, PaneShortcutHint>> = {
  summary: {
    target: 'summary',
    key: 'S',
    label: '协作概览',
    description: '切换到协作概览',
  },
  files: {
    target: 'files',
    key: 'F',
    label: '工作区文件',
    description: '切换到工作区文件',
  },
  diff: {
    target: 'diff',
    key: 'D',
    label: '代码改动',
    description: '切换到代码改动 / Git',
  },
  timetravel: {
    target: 'timetravel',
    key: 'T',
    label: '时间线',
    description: '切换到快照时间线 / 任务',
  },
  browser: {
    target: 'browser',
    key: 'B',
    label: '内置浏览器',
    description: '切换到内置浏览器',
  },
};

export interface UsePaneShortcutsOptions {
  /** Invoked when a safe single-key pane shortcut matches. */
  onShortcut: (target: PaneShortcutTarget, event: KeyboardEvent) => void;
  /** Toggle shortcut handling on or off (default: `true`). */
  enabled?: boolean;
  /** Optional custom single-character key mapping (case-insensitive). Defaults to B/T/F/D/S. */
  keyMap?: Readonly<Record<string, PaneShortcutTarget>>;
  /** Whether to call `event.preventDefault()` on matched shortcuts (default: `true`). */
  preventDefault?: boolean;
  /** Optional custom event target (defaults to `window`). */
  target?: Window | Document | HTMLElement | null;
}

const EDITABLE_SELECTOR = [
  'input',
  'textarea',
  'select',
  '[contenteditable="true"]',
  '[contenteditable=""]',
  '[contenteditable="plaintext-only"]',
  '[role="textbox"]',
].join(', ');

const BLOCKING_OVERLAY_SELECTOR = [
  'dialog[open]',
  '[role="dialog"]',
  '[aria-modal="true"]',
  '[role="menu"]',
  '[role="listbox"]',
].join(', ');

function isNodeVisible(node: Element): boolean {
  if (node.closest('[hidden], [inert], [aria-hidden="true"]')) {
    return false;
  }
  const win = node.ownerDocument?.defaultView;
  if (win && typeof win.getComputedStyle === 'function') {
    const computed = win.getComputedStyle(node);
    if (computed.display === 'none' || computed.visibility === 'hidden') {
      return false;
    }
  }
  return true;
}

/**
 * Returns `true` when `node` is an editable input/textarea/select/contenteditable control
 * or resides inside one. Checks both DOM property and raw attribute for jsdom compatibility.
 */
export function isEditableElement(node: EventTarget | null): boolean {
  if (!(node instanceof Element)) return false;

  if (node instanceof HTMLElement) {
    const explicitCe = node.getAttribute('contenteditable');
    if (explicitCe !== null) {
      const normalized = explicitCe.trim().toLowerCase();
      if (normalized === '' || normalized === 'true' || normalized === 'plaintext-only') {
        return true;
      }
      if (normalized === 'false' && !node.matches('input, textarea, select, [role="textbox"]')) {
        return false;
      }
    }
    if (node.isContentEditable) {
      return true;
    }
  }

  return node.closest(EDITABLE_SELECTOR) !== null;
}

/**
 * Returns `true` when `node` is inside a dialog, modal, menu, or listbox, OR when any
 * visible blocking overlay is currently open in the document.
 */
export function hasBlockingOverlay(node: EventTarget | null, doc: Document | null = typeof document !== 'undefined' ? document : null): boolean {
  if (node instanceof Element) {
    const enclosingOverlay = node.closest(BLOCKING_OVERLAY_SELECTOR);
    if (enclosingOverlay && isNodeVisible(enclosingOverlay)) {
      return true;
    }
  }

  if (!doc) return false;
  const overlays = doc.querySelectorAll(BLOCKING_OVERLAY_SELECTOR);
  for (let index = 0; index < overlays.length; index += 1) {
    if (isNodeVisible(overlays[index])) {
      return true;
    }
  }
  return false;
}

/**
 * Evaluates all strict safety guards for single-key workspace pane shortcuts.
 */
export function shouldIgnorePaneShortcutEvent(
  event: KeyboardEvent,
  options?: { isComposing?: boolean; doc?: Document | null },
): boolean {
  if (event.defaultPrevented) return true;
  if (event.repeat) return true;
  if (event.isComposing || options?.isComposing || event.keyCode === 229) return true;
  if (event.ctrlKey || event.metaKey || event.altKey) return true;

  const doc = options?.doc ?? (typeof document !== 'undefined' ? document : null);
  if (doc && doc.visibilityState === 'hidden') return true;

  const activeElement = doc?.activeElement ?? null;
  if (isEditableElement(event.target) || isEditableElement(activeElement)) {
    return true;
  }

  if (hasBlockingOverlay(event.target, doc) || hasBlockingOverlay(activeElement, doc)) {
    return true;
  }

  return false;
}

/**
 * Resolves a single-letter key to its mapped pane shortcut target (case-insensitive).
 */
export function resolvePaneShortcutTarget(
  key: string,
  keyMap: Readonly<Record<string, PaneShortcutTarget>> = DEFAULT_PANE_SHORTCUT_MAP,
): PaneShortcutTarget | null {
  if (key.length !== 1) return null;
  const normalized = key.toLowerCase();
  if (Object.prototype.hasOwnProperty.call(keyMap, normalized)) {
    return keyMap[normalized] ?? null;
  }
  const upper = key.toUpperCase();
  if (Object.prototype.hasOwnProperty.call(keyMap, upper)) {
    return keyMap[upper] ?? null;
  }
  return null;
}

/**
 * Registers safe non-input single-key shortcuts (`B`/`T`/`F`/`D`/`S`) for switching right-pane tabs.
 *
 * Strictly ignores keystrokes when modifiers (`Ctrl`/`Meta`/`Alt`) are held, during IME composition,
 * on key repeat, on already-prevented events, when focus/target is an editable control, or when
 * any dialog, modal, menu, or listbox overlay is open.
 */
export function usePaneShortcuts({
  onShortcut,
  enabled = true,
  keyMap = DEFAULT_PANE_SHORTCUT_MAP,
  preventDefault = true,
  target,
}: UsePaneShortcutsOptions): void {
  const onShortcutRef = useRef(onShortcut);
  onShortcutRef.current = onShortcut;

  const keyMapRef = useRef(keyMap);
  keyMapRef.current = keyMap;

  const preventDefaultRef = useRef(preventDefault);
  preventDefaultRef.current = preventDefault;

  useEffect(() => {
    if (!enabled) return;
    const listenerTarget = target ?? (typeof window !== 'undefined' ? window : null);
    if (!listenerTarget) return;

    const ownerDoc =
      listenerTarget instanceof Document
        ? listenerTarget
        : listenerTarget instanceof HTMLElement
          ? listenerTarget.ownerDocument
          : typeof document !== 'undefined'
            ? document
            : null;

    let composing = false;
    const handleCompositionStart = () => {
      composing = true;
    };
    const handleCompositionEnd = () => {
      composing = false;
    };

    const handleKeyDown = (rawEvent: Event) => {
      const event = rawEvent as KeyboardEvent;
      if (shouldIgnorePaneShortcutEvent(event, { isComposing: composing, doc: ownerDoc })) {
        return;
      }

      const matched = resolvePaneShortcutTarget(event.key, keyMapRef.current);
      if (!matched) return;

      if (preventDefaultRef.current) {
        event.preventDefault();
      }
      onShortcutRef.current(matched, event);
    };

    listenerTarget.addEventListener('keydown', handleKeyDown);
    ownerDoc?.addEventListener('compositionstart', handleCompositionStart, true);
    ownerDoc?.addEventListener('compositionend', handleCompositionEnd, true);

    return () => {
      listenerTarget.removeEventListener('keydown', handleKeyDown);
      ownerDoc?.removeEventListener('compositionstart', handleCompositionStart, true);
      ownerDoc?.removeEventListener('compositionend', handleCompositionEnd, true);
    };
  }, [enabled, target]);
}

export default usePaneShortcuts;
