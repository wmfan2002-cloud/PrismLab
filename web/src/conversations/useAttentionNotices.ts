import { useCallback, useEffect, useRef, useState } from 'react';
import type { ApiClient, TaskStatus } from '../api';
import type { TeamDetail, TeamOverview } from './types';
import { getAppPreferences, useAppPreferences, type NotificationCategory } from '../settings/preferences';
import { DESKTOP_NOTICES_CHANGED, desktopNotificationsAvailable, publishAttentionNotice } from './desktopNotices';
import { playNotificationChime, type NotificationChimeKind } from './notificationSound';
import { subscribeTeamOverview, type TeamOverviewSubscription } from './teamOverviewStore';
import { publishStatusBarMetrics } from '../shell/statusBarContext';
import { syncDesktopShellMetrics } from '../shell/desktopBridge';

const ENABLED = 'prismlab:notify-when-away';
const CHANGED = 'prismlab:notify-when-away-changed';
const browserSupported = () => typeof window !== 'undefined' && 'Notification' in window;
const supported = () => desktopNotificationsAvailable() || browserSupported();
const permissionGranted = () => desktopNotificationsAvailable() || browserSupported() && Notification.permission === 'granted';
const permissionRefused = () => !desktopNotificationsAvailable() && browserSupported() && Notification.permission === 'denied';
const away = () => document.visibilityState === 'hidden' || !document.hasFocus();
export const ATTENTION_NOTIFICATION_OPEN = 'prismlab:open-notification';
export type AttentionNotificationTarget = {
  projectId: string;
  conversationId: string;
  category: NotificationCategory;
  taskId?: string;
};
let sessionChoice: boolean | undefined;

type OriginalFavicon = { href: string; type: string; created: boolean };
let originalFavicon: OriginalFavicon | null = null;
let faviconBaseImage: HTMLImageElement | null = null;
let faviconBaseLoaded = false;
let currentBadgeKey = '';
let activeBadgeState: { count: number; urgent: boolean } = { count: 0, urgent: false };

function ensureFaviconLink(): HTMLLinkElement | null {
  if (typeof document === 'undefined' || !document.head) return null;
  let link = document.querySelector<HTMLLinkElement>('link[rel="icon"], link[rel="shortcut icon"]');
  if (!originalFavicon) {
    if (link) {
      originalFavicon = {
        href: link.getAttribute('href') ?? '/favicon.svg',
        type: link.getAttribute('type') ?? 'image/svg+xml',
        created: false,
      };
    } else {
      link = document.createElement('link');
      link.rel = 'icon';
      document.head.append(link);
      originalFavicon = { href: '/favicon.svg', type: 'image/svg+xml', created: true };
    }
  } else if (!link) {
    link = document.createElement('link');
    link.rel = 'icon';
    document.head.append(link);
  }
  return link;
}

function drawFallbackPrismIcon(ctx: CanvasRenderingContext2D) {
  ctx.save();
  ctx.scale(4, 4);
  ctx.fillStyle = '#f5f1e9';
  ctx.beginPath();
  ctx.roundRect(0, 0, 16, 16, 3.5);
  ctx.fill();

  ctx.fillStyle = '#292938';
  ctx.fill(new Path2D('M5.5 2.95 8 1.5l2.5 1.45-1 1.73L8 3.82l-1.5.86Z M11.3 3.42 13.8 4.86V7h-2V6l-1.5-.86Z M13.8 9v2.14l-2.5 1.44-1-1.72 1.5-.86V9Z M10.5 13.05 8 14.5l-2.5-1.45 1-1.73 1.5.86 1.5-.86Z M4.7 12.58 2.2 11.14V9h2v1l1.5.86Z M2.2 7V4.86L4.7 3.42l1 1.72L4.2 6v1Z'));
  ctx.fillStyle = '#5144c7';
  ctx.fill(new Path2D('M8 5.18 10.44 6.59v2.82L8 10.82 5.56 9.41V6.59Z'));
  ctx.fillStyle = '#b0a4ff';
  ctx.fill(new Path2D('M8 5.18v.95L6.52 8 5.56 6.59Z'));
  ctx.fillStyle = '#332a91';
  ctx.fill(new Path2D('M8 6.13l2.44.46L9.48 8ZM5.56 9.41 6.52 8 8 9.87Z'));
  ctx.fillStyle = '#8068f0';
  ctx.fill(new Path2D('M9.48 8l.96 1.41L8 9.87Z'));
  ctx.fillStyle = '#685bdf';
  ctx.fill(new Path2D('M8 6.13 9.48 8 8 9.87 6.52 8Z'));
  ctx.restore();
}

function renderFaviconBadge(count: number, urgent: boolean) {
  try {
    const link = ensureFaviconLink();
    if (!link) return;
    if (count <= 0) {
      if (originalFavicon?.created) {
        link.remove();
      } else if (originalFavicon) {
        link.type = originalFavicon.type;
        link.href = originalFavicon.href;
      }
      return;
    }

    if (!faviconBaseImage && originalFavicon?.href && typeof Image !== 'undefined') {
      const img = new Image();
      img.onload = () => {
        faviconBaseLoaded = true;
        if (activeBadgeState.count > 0) {
          renderFaviconBadge(activeBadgeState.count, activeBadgeState.urgent);
        }
      };
      img.onerror = () => { faviconBaseLoaded = false; };
      img.src = originalFavicon.href;
      faviconBaseImage = img;
    }

    const canvas = document.createElement('canvas');
    canvas.width = 64;
    canvas.height = 64;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    ctx.clearRect(0, 0, 64, 64);
    if (faviconBaseLoaded && faviconBaseImage) {
      ctx.drawImage(faviconBaseImage, 0, 0, 64, 64);
    } else {
      drawFallbackPrismIcon(ctx);
    }

    const label = count > 99 ? '99+' : String(count);
    const cx = 44;
    const cy = 44;
    const radius = 18;

    ctx.beginPath();
    ctx.arc(cx, cy, radius + 3, 0, Math.PI * 2);
    ctx.fillStyle = '#ffffff';
    ctx.fill();

    ctx.beginPath();
    ctx.arc(cx, cy, radius, 0, Math.PI * 2);
    ctx.fillStyle = urgent ? '#d97706' : '#3b82f6';
    ctx.fill();

    ctx.fillStyle = '#ffffff';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    const fontSize = label.length >= 3 ? 14 : label.length === 2 ? 18 : 22;
    ctx.font = `700 ${fontSize}px -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`;
    ctx.fillText(label, cx, cy + 1);

    link.type = 'image/png';
    link.href = canvas.toDataURL('image/png');
  } catch {
    // Ignore canvas/favicon failures in headless or restricted environments.
  }
}

function syncAttentionChrome(count: number, urgent: boolean, activeAgents = 0, failures = 0, pendingCount = count) {
  const safeCount = Math.max(0, Math.floor(count));
  const safeActiveAgents = Math.max(0, Math.floor(activeAgents));
  const safeFailures = Math.max(0, Math.floor(failures));
  const safePending = Math.max(0, Math.floor(pendingCount));
  const effectiveUrgent = safeCount > 0 && urgent;
  activeBadgeState = { count: safeCount, urgent: effectiveUrgent };
  if (typeof document !== 'undefined') {
    document.documentElement.dataset.attentionCount = String(safeCount);
    document.documentElement.dataset.attentionUrgent = effectiveUrgent ? '1' : '0';
    document.documentElement.dataset.activeAgents = String(safeActiveAgents);
    document.documentElement.dataset.attentionFailures = String(safeFailures);
  }
  publishStatusBarMetrics({
    activeAgents: safeActiveAgents,
    pendingCount: safePending,
    attentionFailures: safeFailures,
  });
  syncDesktopShellMetrics({
    activeAgents: safeActiveAgents,
    attentionCount: safeCount,
    attentionUrgent: effectiveUrgent,
    attentionFailures: safeFailures,
  });
  const key = `${safeCount}:${effectiveUrgent ? 1 : 0}`;
  if (key !== currentBadgeKey) {
    currentBadgeKey = key;
    renderFaviconBadge(safeCount, effectiveUrgent);
  }
}

function clearAttentionChrome() {
  activeBadgeState = { count: 0, urgent: false };
  if (typeof document !== 'undefined') {
    delete document.documentElement.dataset.attentionCount;
    delete document.documentElement.dataset.attentionUrgent;
    delete document.documentElement.dataset.activeAgents;
    delete document.documentElement.dataset.attentionFailures;
  }
  publishStatusBarMetrics({
    activeAgents: 0,
    pendingCount: 0,
    attentionFailures: 0,
  });
  syncDesktopShellMetrics({
    activeAgents: 0,
    attentionCount: 0,
    attentionUrgent: false,
    attentionFailures: 0,
  });
  if (currentBadgeKey !== '' && currentBadgeKey !== '0:0') {
    renderFaviconBadge(0, false);
  }
  currentBadgeKey = '';
}

function stored() {
  if (sessionChoice !== undefined) return sessionChoice;
  try { return window.localStorage.getItem(ENABLED) === '1'; } catch { return false; }
}

/**
 * The viewer's choice to get a system notification while this window is in the background. A per-browser convenience:
 * the title count works without it.
 */
export function useNotifyWhenAway() {
  const [enabled, setEnabled] = useState(() => stored() && permissionGranted());
  const [refused, setRefused] = useState(permissionRefused);
  const [available, setAvailable] = useState(supported);
  const [pending, setPending] = useState(false); const requesting = useRef(false); const [error, setError] = useState('');
  useEffect(() => {
    const sync = () => { setEnabled(stored() && permissionGranted()); setRefused(permissionRefused()); setAvailable(supported()); };
    const storage = (event: StorageEvent) => { if (event.key === ENABLED || event.key === null) { sessionChoice = undefined; sync(); } };
    window.addEventListener(CHANGED, sync); window.addEventListener('storage', storage); window.addEventListener('focus', sync); window.addEventListener(DESKTOP_NOTICES_CHANGED, sync);
    return () => { window.removeEventListener(CHANGED, sync); window.removeEventListener('storage', storage); window.removeEventListener('focus', sync); window.removeEventListener(DESKTOP_NOTICES_CHANGED, sync); };
  }, []);
  const toggle = useCallback(async () => {
    if (!supported() || requesting.current) return;
    requesting.current = true; setPending(true); setError('');
    try {
      let next = !enabled;
      if (next && !desktopNotificationsAvailable() && Notification.permission !== 'granted') next = await Notification.requestPermission() === 'granted';
      sessionChoice = next;
      try { window.localStorage.setItem(ENABLED, next ? '1' : '0'); } catch { /* the choice lasts for this page only */ }
      window.dispatchEvent(new Event(CHANGED));
    } catch { setError('未能申请通知权限，请在系统或浏览器设置中允许通知后重试。'); }
    finally { requesting.current = false; setPending(false); }
  }, [enabled]);
  return { supported: available, enabled, refused, toggle, pending, error };
}

type Seen = { status: string; asks: number | null; requests: Set<string> | null; counts: TeamDetail['task_counts'] | null; work: Map<string, TaskStatus> };
const POLL_MS = 8000;

function requestIds(attention: TeamDetail['attention'] | undefined): Set<string> | null {
  if (!attention?.question_ids || !attention.approval_ids) return null;
  return new Set([
    ...attention.question_ids.map(id => `question:${id}`),
    ...attention.approval_ids.map(id => `approval:${id}`),
  ]);
}

/**
 * Calls the user back while this window is hidden: when a conversation of the Project starts waiting for an answer or
 * an approval, or finishes a round, the tab title gets a count and, if the viewer allowed it, a system notification is
 * shown. Reads only the Project's overview, the same one the completion marks use.
 */
export function useAttentionNotices(api: ApiClient, projectId: string | null | undefined, connected: boolean) {
  const { preferences } = useAppPreferences();
  const anyNotificationCategoryEnabled = preferences.notifications.attention
    || preferences.notifications.failures
    || preferences.notifications.completion;
  const backgroundRef = useRef(anyNotificationCategoryEnabled);
  backgroundRef.current = anyNotificationCategoryEnabled;
  const subscriptionRef = useRef<TeamOverviewSubscription | null>(null);

  useEffect(() => {
    subscriptionRef.current?.update({ background: anyNotificationCategoryEnabled });
  }, [anyNotificationCategoryEnabled]);

  useEffect(() => {
    if (!connected || !projectId) {
      subscriptionRef.current = null;
      return;
    }
    const activeProjectId = projectId;
    let alive = true; let pending = 0; let title: string | null = null;
    let liveUrgent = 0; let livePending = 0; let liveActiveAgents = 0; let liveFailures = 0; let awayFailures = 0; let awayCompletions = 0;
    const seen = new Map<string, Seen>();
    const notifications = new Set<Notification>();
    const back = () => {
      if (away()) return;
      if (title !== null) {
        document.title = title; title = null;
      }
      pending = 0;
      awayFailures = 0;
      awayCompletions = 0;
      syncAttentionChrome(liveUrgent, liveUrgent > 0, liveActiveAgents, liveFailures, livePending);
    };
    function observe(result: TeamOverview) {
      if (!alive || result.project_id !== activeProjectId) return;
      const hidden = away();
      const enabled = getAppPreferences().notifications;
      let nextLiveUrgent = 0;
      let nextLivePending = 0;
      let nextActiveAgents = 0;
      let nextFailures = 0;
      let batchChime: NotificationChimeKind | null = null;
      for (const item of result.items) {
        if (item.project_id !== activeProjectId) continue;
        const attention = item.detail?.attention;
        const asks = attention ? attention.questions + attention.approvals : null;
        if (asks !== null) {
          nextLivePending += asks;
          if (enabled.attention) nextLiveUrgent += asks;
        }
        const runningTasks = item.detail?.task_counts?.running ?? 0;
        nextActiveAgents += Math.max(runningTasks, item.status === 'running' || item.detail?.execution_active ? 1 : 0);
        const failedTasks = item.detail?.task_counts?.needs_attention ?? 0;
        const recoveries = attention?.recoveries ?? 0;
        nextFailures += Math.max(failedTasks + recoveries, item.status === 'needs_attention' ? 1 : 0);
        const requests = requestIds(attention);
        const before = seen.get(item.conversation_id);
        const previousRequests = before?.requests;
        const added = before && asks !== null && (requests && previousRequests
          ? [...requests].some(id => !previousRequests.has(id))
          : before.asks !== null && asks > before.asks);
        // Remember observed identities, not just the previous count: replacements at the same count are new, while
        // a reordered or repeated snapshot and a closed team's absent detail do not make old requests new again.
        const observed = previousRequests ?? (requests ? new Set<string>() : null);
        if (requests && observed) for (const id of requests) observed.add(id);
        const counts = item.detail?.task_counts ?? before?.counts ?? null;
        const work = before?.work ?? new Map<string, TaskStatus>();
        const enteredTaskId = (status: TaskStatus) => item.detail?.work.find(task => task.status === status && work.has(task.task_id) && work.get(task.task_id) !== status)?.task_id;
        const taskEntered = (status: TaskStatus) => enteredTaskId(status) !== undefined
          || !!(item.detail && counts && before?.counts && (counts[status] ?? 0) > (before.counts[status] ?? 0));
        const submittedTaskId = enteredTaskId('awaiting_review');
        const completedTaskId = enteredTaskId('completed');
        const failedTaskId = enteredTaskId('needs_attention');
        const submitted = taskEntered('awaiting_review'); const completed = taskEntered('completed'); const needsAttention = taskEntered('needs_attention');
        for (const task of item.detail?.work ?? []) work.set(task.task_id, task.status);
        seen.set(item.conversation_id, { status: item.status, asks: asks ?? before?.asks ?? null, requests: observed, counts, work });
        if (!before || !hidden) continue;
        const events: { category: NotificationCategory; text: string; taskId?: string }[] = [];
        if (added && enabled.attention) events.push({ category: 'attention', text: `有 ${asks} 项问题或审批待处理` });
        if (enabled.failures && (needsAttention || item.status === 'needs_attention' && before.status !== 'needs_attention')) events.push({ category: 'failures', text: '有工作需要核对，请查看具体状态', taskId: failedTaskId });
        if (enabled.completion) {
          if (submitted) events.push({ category: 'completion', text: '有任务已提交，等待验收', taskId: submittedTaskId });
          else if (completed) events.push({ category: 'completion', text: '有任务已完成', taskId: completedTaskId });
          else if (before.status === 'running' && item.status === 'idle') events.push({ category: 'completion', text: '这一轮已结束' });
        }
        if (!events.length) continue;
        if (events.some(event => event.category === 'failures')) awayFailures += 1;
        if (events.some(event => event.category === 'completion')) awayCompletions += 1;
        if (events.some(event => event.category === 'attention' || event.category === 'failures')) {
          batchChime = 'attention';
        } else if (batchChime === null) {
          batchChime = 'completion';
        }
        const text = `“${item.name}”${events.map(event => event.text).join('；')}`;
        if (title === null) title = document.title;
        pending += 1; document.title = `(${pending}) ${title}`;
        if (stored() && permissionGranted()) {
          const primary = events[0];
          const target: AttentionNotificationTarget = {
            projectId: activeProjectId,
            conversationId: item.conversation_id,
            category: primary.category,
            ...(primary.taskId ? { taskId: primary.taskId } : {}),
          };
          void publishAttentionNotice({ body: text, ...target }).then(accepted => {
            if (accepted || !alive || !away() || !stored() || !getAppPreferences().notifications[target.category] || !browserSupported() || Notification.permission !== 'granted') return;
            try {
              const notification = new Notification('PrismLab', { body: text, tag: `prismlab-${activeProjectId}-${item.conversation_id}` });
              notifications.add(notification); notification.onclose = () => notifications.delete(notification);
              notification.onclick = () => {
                window.focus(); notification.close();
                window.dispatchEvent(new CustomEvent<AttentionNotificationTarget>(ATTENTION_NOTIFICATION_OPEN, { detail: target }));
              };
            } catch { /* the title still carries it */ }
          });
        }
      }
      liveUrgent = nextLiveUrgent;
      livePending = nextLivePending;
      liveActiveAgents = nextActiveAgents;
      liveFailures = nextFailures;
      const totalFailures = Math.max(liveFailures, awayFailures);
      const totalBadgeCount = Math.max(liveUrgent + awayFailures + awayCompletions, pending);
      const badgeUrgent = liveUrgent > 0 || totalFailures > 0;
      syncAttentionChrome(totalBadgeCount, badgeUrgent, liveActiveAgents, totalFailures, livePending);
      if (hidden && batchChime && enabled.sound) {
        playNotificationChime(batchChime);
      }
    }
    const subscription = subscribeTeamOverview(api, activeProjectId, {
      intervalMs: POLL_MS,
      background: backgroundRef.current,
      onData: observe,
    });
    subscriptionRef.current = subscription;
    document.addEventListener('visibilitychange', back); window.addEventListener('focus', back);
    return () => {
      alive = false;
      subscriptionRef.current = null;
      subscription.unsubscribe();
      for (const notification of notifications) notification.close();
      document.removeEventListener('visibilitychange', back); window.removeEventListener('focus', back);
      if (title !== null) document.title = title;
      clearAttentionChrome();
    };
  }, [api, projectId, connected]);
}
