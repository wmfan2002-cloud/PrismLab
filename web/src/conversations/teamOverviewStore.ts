import { ApiClient, ApiError, asApiError } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import type { TeamOverview } from './types';

export type TeamOverviewSubscriber = {
  intervalMs: number;
  background: boolean;
  onData?: (overview: TeamOverview, receivedAt: number) => void;
  onError?: (error: ApiError) => void;
  onLoadingChange?: (loading: boolean) => void;
};

export type TeamOverviewSubscription = {
  unsubscribe: () => void;
  update: (patch: Partial<Pick<TeamOverviewSubscriber, 'intervalMs' | 'background'>>) => void;
  refresh: () => Promise<void>;
};

const FRESH_REUSE_MS = 1000;
export const MAX_BACKOFF_MS = 60_000;
export const LIVE_SAFETY_INTERVAL_MS = 60_000;
export const PUSH_DEBOUNCE_MS = 300;
export const IDLE_OVERVIEW_INTERVAL_MS = 20_000;
export const IDLE_RELAX_MIN_BASE_MS = 8_000;
const documentVisible = () => typeof document === 'undefined' || document.visibilityState !== 'hidden';

/** Bounded exponential backoff: `base -> 2x -> 4x ...`, capped at 60s (never shorter than `base`). */
export function teamOverviewBackoffDelay(baseIntervalMs: number, consecutiveFailures: number): number {
  const scaled = baseIntervalMs * 2 ** Math.max(0, consecutiveFailures - 1);
  return Math.max(baseIntervalMs, Math.min(MAX_BACKOFF_MS, scaled));
}

/** True when every conversation in the overview has no running execution and no pending attention items. */
export function isTeamOverviewIdle(overview: TeamOverview | null): boolean {
  if (!overview) return false;
  for (const item of overview.items) {
    if (item.status === 'running' || item.status === 'needs_attention') return false;
    const detail = item.detail;
    if (!detail) continue;
    if (detail.execution_active) return false;
    const counts = detail.task_counts;
    if (
      counts
      && (
        (counts.running ?? 0) > 0
        || (counts.pending_execution ?? 0) > 0
        || (counts.awaiting_authorization ?? 0) > 0
        || (counts.needs_attention ?? 0) > 0
      )
    ) {
      return false;
    }
    const attention = detail.attention;
    if (attention && (attention.questions > 0 || attention.approvals > 0 || attention.recoveries > 0)) {
      return false;
    }
  }
  return true;
}

class TeamOverviewEntry {
  readonly subscribers = new Set<TeamOverviewSubscriber>();
  timer: number | undefined;
  private pushDebounceTimer: number | undefined;
  private eventUnsubs: Array<() => void> = [];
  inFlight: Promise<void> | null = null;
  lastData: TeamOverview | null = null;
  lastAt = 0;
  private consecutiveFailures = 0;
  private authBlocked = false;
  private attached = false;

  constructor(
    private readonly api: ApiClient,
    private readonly projectId: string,
    private readonly onEmpty: () => void,
  ) {}

  private hasBackgroundSubscriber() {
    for (const sub of this.subscribers) {
      if (sub.background) return true;
    }
    return false;
  }

  private canRead() {
    return documentVisible() || this.hasBackgroundSubscriber();
  }

  private activeIntervalMs(): number | null {
    if (this.subscribers.size === 0) return null;
    const visible = documentVisible();
    let shortest = Infinity;
    for (const sub of this.subscribers) {
      if (!visible && !sub.background) continue;
      if (sub.intervalMs < shortest) shortest = sub.intervalMs;
    }
    return Number.isFinite(shortest) ? shortest : null;
  }

  private nextDelayMs(): number | null {
    if (this.authBlocked) return null;
    const base = this.activeIntervalMs();
    if (base === null) return null;
    if (this.consecutiveFailures > 0) {
      return teamOverviewBackoffDelay(base, this.consecutiveFailures);
    }
    if (getServiceStreamStatus() === 'live') {
      return Math.max(base, LIVE_SAFETY_INTERVAL_MS);
    }
    if (base >= IDLE_RELAX_MIN_BASE_MS && isTeamOverviewIdle(this.lastData)) {
      return Math.max(base, IDLE_OVERVIEW_INTERVAL_MS);
    }
    return base;
  }

  private stopTimer() {
    if (this.timer !== undefined) {
      window.clearTimeout(this.timer);
      this.timer = undefined;
    }
  }

  private stopPushDebounce() {
    if (this.pushDebounceTimer !== undefined) {
      window.clearTimeout(this.pushDebounceTimer);
      this.pushDebounceTimer = undefined;
    }
  }

  private schedulePushRefresh() {
    if (this.subscribers.size === 0 || this.authBlocked || !this.canRead()) return;
    this.stopPushDebounce();
    this.pushDebounceTimer = window.setTimeout(() => {
      this.pushDebounceTimer = undefined;
      if (this.subscribers.size > 0 && !this.authBlocked && this.canRead()) {
        void this.read();
      }
    }, PUSH_DEBOUNCE_MS);
  }

  schedule() {
    this.stopTimer();
    if (this.subscribers.size === 0 || this.inFlight) return;
    const delay = this.nextDelayMs();
    if (delay === null) return;
    this.timer = window.setTimeout(() => {
      this.timer = undefined;
      void this.read();
    }, delay);
  }

  private readonly handleVisibility = () => {
    if (!documentVisible()) {
      if (!this.hasBackgroundSubscriber()) {
        this.stopPushDebounce();
      }
      this.schedule();
    } else if (!this.authBlocked) {
      this.consecutiveFailures = 0;
      void this.read();
    }
  };

  private readonly handleFocus = () => {
    if (documentVisible() && !this.authBlocked) {
      this.consecutiveFailures = 0;
      void this.read();
    }
  };

  private attach() {
    if (this.attached || typeof document === 'undefined' || typeof window === 'undefined') return;
    document.addEventListener('visibilitychange', this.handleVisibility);
    window.addEventListener('focus', this.handleFocus);
    this.eventUnsubs = [
      subscribeServiceEvent('conversation', payload => {
        if (payload.project_id === this.projectId) {
          this.schedulePushRefresh();
        }
      }),
      subscribeServiceEvent('projects', payload => {
        if (!payload.project_id || payload.project_id === this.projectId) {
          this.schedulePushRefresh();
        }
      }),
      subscribeServiceEvent('resync', () => {
        this.schedulePushRefresh();
      }),
      subscribeServiceStreamStatus(() => {
        this.schedule();
      }),
    ];
    this.attached = true;
  }

  private detach() {
    if (!this.attached || typeof document === 'undefined' || typeof window === 'undefined') return;
    document.removeEventListener('visibilitychange', this.handleVisibility);
    window.removeEventListener('focus', this.handleFocus);
    this.stopPushDebounce();
    while (this.eventUnsubs.length > 0) {
      this.eventUnsubs.pop()?.();
    }
    this.attached = false;
  }

  read(force = false): Promise<void> {
    if (this.subscribers.size === 0) return Promise.resolve();
    if (this.inFlight) return this.inFlight;
    if (force) {
      this.authBlocked = false;
      this.consecutiveFailures = 0;
    } else if (this.authBlocked) {
      this.stopTimer();
      this.stopPushDebounce();
      return Promise.resolve();
    }
    if (!force && !this.canRead()) {
      this.schedule();
      return Promise.resolve();
    }
    this.stopTimer();
    this.stopPushDebounce();
    for (const sub of [...this.subscribers]) sub.onLoadingChange?.(true);
    const request = (async () => {
      try {
        const result = await this.api.teamOverview(this.projectId);
        const receivedAt = Date.now();
        this.consecutiveFailures = 0;
        this.authBlocked = false;
        this.lastData = result;
        this.lastAt = receivedAt;
        for (const sub of [...this.subscribers]) sub.onData?.(result, receivedAt);
      } catch (failure) {
        const error = asApiError(failure);
        if (error.status === 401) {
          this.authBlocked = true;
        } else {
          this.consecutiveFailures += 1;
        }
        for (const sub of [...this.subscribers]) sub.onError?.(error);
      } finally {
        this.inFlight = null;
        for (const sub of [...this.subscribers]) sub.onLoadingChange?.(false);
        this.schedule();
      }
    })();
    this.inFlight = request;
    return request;
  }

  add(subscriber: TeamOverviewSubscriber): TeamOverviewSubscription {
    this.subscribers.add(subscriber);
    this.attach();
    if (this.inFlight) {
      subscriber.onLoadingChange?.(true);
    } else if (this.lastData !== null && Date.now() - this.lastAt < FRESH_REUSE_MS) {
      subscriber.onData?.(this.lastData, this.lastAt);
      this.schedule();
    } else if (this.canRead() && !this.authBlocked) {
      void this.read();
    } else {
      this.schedule();
    }
    let active = true;
    return {
      unsubscribe: () => {
        if (!active) return;
        active = false;
        this.subscribers.delete(subscriber);
        if (this.subscribers.size === 0) {
          this.stopTimer();
          this.detach();
          this.onEmpty();
        } else {
          this.schedule();
        }
      },
      update: patch => {
        if (!active) return;
        if (patch.intervalMs !== undefined) subscriber.intervalMs = patch.intervalMs;
        if (patch.background !== undefined) subscriber.background = patch.background;
        this.schedule();
      },
      refresh: () => active ? this.read(true) : Promise.resolve(),
    };
  }
}

const entriesByApi = new WeakMap<ApiClient, Map<string, TeamOverviewEntry>>();

function getEntry(api: ApiClient, projectId: string): TeamOverviewEntry {
  let byProject = entriesByApi.get(api);
  if (!byProject) {
    byProject = new Map<string, TeamOverviewEntry>();
    entriesByApi.set(api, byProject);
  }
  let entry = byProject.get(projectId);
  if (!entry) {
    entry = new TeamOverviewEntry(api, projectId, () => {
      const currentMap = entriesByApi.get(api);
      if (currentMap && currentMap.get(projectId) === entry) {
        currentMap.delete(projectId);
      }
    });
    byProject.set(projectId, entry);
  }
  return entry;
}

/**
 * Deduplicated subscription store for `api.teamOverview(projectId)`.
 * Keeps at most one in-flight request per `(api, projectId)` using the shortest active
 * interval and pauses while hidden unless a subscriber opts into `background: true`.
 */
export function subscribeTeamOverview(
  api: ApiClient,
  projectId: string,
  subscriber: TeamOverviewSubscriber,
): TeamOverviewSubscription {
  return getEntry(api, projectId).add({ ...subscriber });
}
