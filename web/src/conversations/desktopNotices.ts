import {
  getDesktopCapabilities,
  isTauriDesktop,
  listenDesktopEvent,
  sendDesktopNotification,
} from '../shell/desktopBridge';

export type DesktopNoticeTarget = {
  projectId: string;
  conversationId: string;
  category: 'attention' | 'failures' | 'completion';
  taskId?: string;
};
type Notice = DesktopNoticeTarget & { id: string; body: string; created: number };
type Bridge = { next: () => Notice | null; settle: (id: string, accepted: boolean) => void; open: (target: DesktopNoticeTarget) => void };
declare global {
  interface Window {
    __PRISMLAB_DESKTOP_NOTICES__?: Bridge;
    __PRISMLAB_DESKTOP_NOTICES_AVAILABLE__?: boolean;
    __PRISMLAB_DESKTOP_NOTICES_UNLISTEN__?: () => void;
  }
}
export const DESKTOP_NOTICES_CHANGED = 'prismlab:desktop-notices-ready';
const queue = new Map<string, { notice: Notice; done: (accepted: boolean) => void }>();

function dispatchOpenNotification(target: DesktopNoticeTarget): void {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new CustomEvent('prismlab:open-notification', { detail: target }));
}

export function bindDesktopNotificationActivation(): void {
  if (typeof window === 'undefined') return;
  window.__PRISMLAB_DESKTOP_NOTICES_UNLISTEN__?.();
  window.__PRISMLAB_DESKTOP_NOTICES_UNLISTEN__ = listenDesktopEvent(
    'desktop:notification-activated',
    target => {
      if (!target || typeof target !== 'object') return;
      dispatchOpenNotification(target);
    },
  );
}

if (typeof window !== 'undefined') {
  window.__PRISMLAB_DESKTOP_NOTICES__ = {
    next: () => {
      for (const [id, item] of queue) {
        if (Date.now() - item.notice.created > 15_000) { queue.delete(id); item.done(false); continue; }
        return item.notice;
      }
      return null;
    },
    settle: (id, accepted) => { const item = queue.get(id); if (item) { queue.delete(id); item.done(accepted); } },
    open: target => dispatchOpenNotification(target),
  };
  bindDesktopNotificationActivation();
}

export function desktopNotificationsAvailable(): boolean {
  if (isTauriDesktop()) return getDesktopCapabilities().notices;
  return typeof window !== 'undefined' && window.__PRISMLAB_DESKTOP_NOTICES_AVAILABLE__ === true;
}

/** Sends directly through native Tauri IPC in Desktop mode; retains legacy queue fallback for non-IPC tests. */
export function publishAttentionNotice(notice: Omit<Notice, 'id' | 'created'>): Promise<boolean> {
  if (isTauriDesktop()) {
    if (!desktopNotificationsAvailable()) return Promise.resolve(false);
    return sendDesktopNotification({
      id: crypto.randomUUID(),
      body: notice.body,
      projectId: notice.projectId,
      conversationId: notice.conversationId,
      category: notice.category,
      ...(notice.taskId !== undefined ? { taskId: notice.taskId } : {}),
    });
  }
  if (!desktopNotificationsAvailable() || queue.size >= 32) return Promise.resolve(false);
  const id = crypto.randomUUID();
  return new Promise(done => {
    const timeout = window.setTimeout(() => { if (queue.delete(id)) done(false); }, 20_000);
    queue.set(id, { notice: { ...notice, id, created: Date.now() }, done: accepted => { window.clearTimeout(timeout); done(accepted); } });
  });
}
