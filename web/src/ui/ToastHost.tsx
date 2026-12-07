import { useEffect, useId, useSyncExternalStore } from 'react';
import { createPortal } from 'react-dom';
import { AlertCircle, AlertTriangle, Check, Info, LoaderCircle, X } from 'lucide-react';
import { motionReduced } from '../shell/motion';
import { CopyErrorButton } from './ErrorDetail';

export type ToastTone = 'info' | 'success' | 'warning' | 'error';

export type ToastOptions = {
  message: string;
  tone?: ToastTone;
  durationMs?: number;
  sticky?: boolean;
  id?: string;
  /** Raw error text (`errorDetail(error)`): the toast offers 「复制错误」 and stays up long enough to use it. */
  detail?: string;
  conversationId?: string;
  taskId?: string;
  projectId?: string;
};

export type ToastHistoryItem = {
  id: string;
  message: string;
  tone: ToastTone;
  timestamp: number;
  read: boolean;
  conversationId?: string;
  taskId?: string;
  projectId?: string;
};

export type NoticeHistoryInput = {
  id?: string;
  message: string;
  tone?: ToastTone;
  timestamp?: number;
  read?: boolean;
  conversationId?: string;
  taskId?: string;
  projectId?: string;
};

type ToastItem = {
  id: string;
  message: string;
  tone: ToastTone;
  sticky: boolean;
  leaving: boolean;
  detail?: string;
};

const DEFAULT_DURATION_MS = 4500;
/** A toast that offers 「复制错误」 stays at least this long, so the button can be reached before it leaves. */
const DETAIL_DURATION_MS = 8000;
const LEAVE_DURATION_MS = 160;
const MAX_TOASTS = 4;
const MAX_HISTORY = 50;

let nextToastSequence = 0;
let nextHistorySequence = 0;
let toasts: ToastItem[] = [];
let history: ToastHistoryItem[] = [];
const listeners = new Set<() => void>();
const historyListeners = new Set<() => void>();
const dismissTimers = new Map<string, number>();
const leaveTimers = new Map<string, number>();

let primaryHostId: string | null = null;
const fallbackHostIds: string[] = [];

function emit() {
  for (const listener of listeners) listener();
}

function emitHistory() {
  for (const listener of historyListeners) listener();
}

function subscribeHistory(listener: () => void) {
  historyListeners.add(listener);
  return () => { historyListeners.delete(listener); };
}

export function getToastHistory(): readonly ToastHistoryItem[] {
  return history;
}

export function recordNoticeHistory(input: NoticeHistoryInput): string {
  const message = input.message.trim();
  const id = input.id ?? `notice-${++nextHistorySequence}`;
  if (!message) return id;
  const entry: ToastHistoryItem = {
    id,
    message,
    tone: input.tone ?? 'info',
    timestamp: input.timestamp ?? Date.now(),
    read: input.read ?? false,
    ...(input.conversationId ? { conversationId: input.conversationId } : {}),
    ...(input.taskId ? { taskId: input.taskId } : {}),
    ...(input.projectId ? { projectId: input.projectId } : {}),
  };
  const filtered = input.id ? history.filter(item => item.id !== id) : history;
  history = [entry, ...filtered].slice(0, MAX_HISTORY);
  emitHistory();
  return id;
}

export function markToastRead(id: string): void {
  let changed = false;
  const next = history.map(item => {
    if (item.id !== id || item.read) return item;
    changed = true;
    return { ...item, read: true };
  });
  if (changed) {
    history = next;
    emitHistory();
  }
}

export function markAllToastsRead(): void {
  if (!history.some(item => !item.read)) return;
  history = history.map(item => (item.read ? item : { ...item, read: true }));
  emitHistory();
}

export function clearToastHistory(): void {
  if (history.length === 0) return;
  history = [];
  emitHistory();
}

export function useToastHistory(): readonly ToastHistoryItem[] {
  return useSyncExternalStore(subscribeHistory, getToastHistory, getToastHistory);
}

function clearTimers(id: string) {
  const dismissTimer = dismissTimers.get(id);
  if (dismissTimer !== undefined) {
    window.clearTimeout(dismissTimer);
    dismissTimers.delete(id);
  }
  const leaveTimer = leaveTimers.get(id);
  if (leaveTimer !== undefined) {
    window.clearTimeout(leaveTimer);
    leaveTimers.delete(id);
  }
}

function removeNow(id: string) {
  clearTimers(id);
  const next = toasts.filter(item => item.id !== id);
  if (next.length !== toasts.length) {
    toasts = next;
    emit();
  }
}

function expireToast(id: string) {
  clearTimers(id);
  const target = toasts.find(item => item.id === id);
  if (!target) return;
  if (motionReduced()) {
    removeNow(id);
    return;
  }
  toasts = toasts.map(item => item.id === id ? { ...item, leaving: true } : item);
  emit();
  const timer = window.setTimeout(() => removeNow(id), LEAVE_DURATION_MS);
  leaveTimers.set(id, timer);
}

function clearAllToasts() {
  for (const id of [...dismissTimers.keys()]) clearTimers(id);
  for (const id of [...leaveTimers.keys()]) clearTimers(id);
  if (toasts.length > 0) {
    toasts = [];
    emit();
  }
}

function activeHostId() {
  return primaryHostId ?? fallbackHostIds[0] ?? null;
}

function registerHost(id: string, fallback: boolean) {
  if (fallback) {
    if (!fallbackHostIds.includes(id)) fallbackHostIds.push(id);
  } else {
    primaryHostId = id;
  }
  emit();
  return () => {
    if (fallback) {
      const index = fallbackHostIds.indexOf(id);
      if (index >= 0) fallbackHostIds.splice(index, 1);
    } else if (primaryHostId === id) {
      primaryHostId = null;
    }
    if (primaryHostId === null && fallbackHostIds.length === 0) {
      clearAllToasts();
    } else {
      emit();
    }
  };
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

function getSnapshot() {
  return toasts;
}

function getActiveHostSnapshot() {
  return activeHostId();
}

export function publishToast(options: ToastOptions): string {
  const id = options.id ?? `toast-${++nextToastSequence}`;
  const tone: ToastTone = options.tone ?? 'info';
  const sticky = options.sticky === true;
  const detail = options.detail?.trim() || undefined;
  const requested = options.durationMs ?? DEFAULT_DURATION_MS;
  const durationMs = detail && requested > 0 ? Math.max(requested, DETAIL_DURATION_MS) : requested;
  clearTimers(id);
  const item: ToastItem = { id, message: options.message, tone, sticky, leaving: false, ...(detail ? { detail } : {}) };
  const existingIndex = toasts.findIndex(entry => entry.id === id);
  let next = existingIndex >= 0
    ? toasts.map(entry => entry.id === id ? item : entry)
    : [...toasts, item];
  while (next.length > MAX_TOASTS) {
    const evictIndex = next.findIndex(entry => !entry.sticky && entry.id !== id);
    if (evictIndex < 0) break;
    clearTimers(next[evictIndex].id);
    next = [...next.slice(0, evictIndex), ...next.slice(evictIndex + 1)];
  }
  toasts = next;
  emit();
  recordNoticeHistory({
    id,
    message: options.message,
    tone,
    conversationId: options.conversationId,
    taskId: options.taskId,
    projectId: options.projectId,
  });
  if (!sticky && durationMs > 0 && typeof window !== 'undefined') {
    const timer = window.setTimeout(() => expireToast(id), durationMs);
    dismissTimers.set(id, timer);
  }
  return id;
}

export function dismissToast(id?: string): void {
  if (id === undefined) {
    clearAllToasts();
    return;
  }
  removeNow(id);
}

/**
 * Portal toast host mounted once in `App.tsx`. Feature surfaces that may also render
 * standalone (e.g., standalone TaskWorkbench or unit tests) can pass `fallback` so a
 * single portal still exists without duplicating when mounted inside `App`.
 * Toasts sit above hover hints (ui/context-surface.css), so the close button carries no hint of its own — it would
 * open under the card; t3code's toast dismiss button has none either (components/ui/toast.tsx:681-693).
 */
export function ToastHost({ fallback = false }: { fallback?: boolean }) {
  const hostId = useId();
  useEffect(() => registerHost(hostId, fallback), [hostId, fallback]);
  const owner = useSyncExternalStore(subscribe, getActiveHostSnapshot, getActiveHostSnapshot);
  const items = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  if (owner !== hostId || items.length === 0 || typeof document === 'undefined') return null;
  return createPortal(
    <div className="toast-host" aria-label="系统提示">
      {items.map(toast => (
        <div
          key={toast.id}
          className={`toast-card ${toast.tone}${toast.leaving ? ' leaving' : ''}`}
          data-tone={toast.tone}
          data-state={toast.leaving ? 'leaving' : 'open'}
          role={toast.tone === 'error' ? 'alert' : 'status'}
        >
          {toast.sticky
            ? <LoaderCircle size={16} className="spin" aria-hidden/>
            : toast.tone === 'error'
              ? <AlertCircle size={16} aria-hidden/>
              : toast.tone === 'warning'
                ? <AlertTriangle size={16} aria-hidden/>
                : toast.tone === 'info'
                  ? <Info size={16} aria-hidden/>
                  : <Check size={16} aria-hidden/>}
          <span className="toast-card-message">{toast.message}</span>
          {toast.detail && <CopyErrorButton className="toast-card-copy" text={toast.detail}/>}
          {!toast.sticky && <button type="button" className="icon-button xsmall" aria-label="关闭提示" onClick={() => dismissToast(toast.id)}><X size={14} strokeWidth={1.75} aria-hidden/></button>}
        </div>
      ))}
    </div>,
    document.body,
  );
}
