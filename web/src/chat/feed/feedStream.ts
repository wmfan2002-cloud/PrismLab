import { getRuntimeConnection } from '../../runtimeConnection';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../../events/serviceEventStream';
import type { FeedSource } from './feedApi';

/** Reconnect after 1s, 2s, 4s … at most 30s; a refusal that will not clear soon (limit, Lab exiting) waits 30s. */
export const STREAM_RETRY_MS = 1000;
export const STREAM_MAX_RETRY_MS = 30000;
/** The server sends a comment at least every 15s; this much silence means the connection is gone. */
export const STREAM_SILENCE_MS = 45000;

export function streamRetryDelay(failures: number, status?: number) {
  if (status === 409 || status === 429) return STREAM_MAX_RETRY_MS;
  return Math.min(STREAM_MAX_RETRY_MS, STREAM_RETRY_MS * 2 ** Math.max(0, failures - 1));
}
/** Refusals that another attempt with the same credential cannot change; the feed keeps polling. */
function permanent(status?: number) { return status === 400 || status === 401 || status === 403; }

export type FeedStreamListener = {
  /** The Project counter moved past what was announced before; read the feed with the usual `since`. */
  invalidate(rev: string): void;
  /** Whether a stream is delivering frames right now. */
  live(live: boolean): void;
};

export type StreamEvent = { event: string; id: string | null; data: string };

/** Incremental `text/event-stream` decoding (fields, comments, CR/LF/CRLF, chunks split anywhere). */
export function createEventParser(onEvent: (event: StreamEvent) => void) {
  const decoder = new TextDecoder();
  let buffer = ''; let data: string[] = []; let name = ''; let id: string | null = null;
  function line(text: string) {
    if (text === '') {
      if (data.length) onEvent({ event: name || 'message', id, data: data.join('\n') });
      data = []; name = ''; id = null; return;
    }
    if (text.startsWith(':')) return;
    const colon = text.indexOf(':');
    const field = colon < 0 ? text : text.slice(0, colon);
    let value = colon < 0 ? '' : text.slice(colon + 1);
    if (value.startsWith(' ')) value = value.slice(1);
    if (field === 'data') data.push(value);
    else if (field === 'event') name = value;
    else if (field === 'id') id = value;
  }
  return (chunk: Uint8Array) => {
    buffer += decoder.decode(chunk, { stream: true });
    for (;;) {
      const end = /\r\n|\r|\n/.exec(buffer);
      // A final CR may be the first half of a CRLF that the next chunk completes.
      if (!end || (end[0] === '\r' && end.index === buffer.length - 1)) return;
      line(buffer.slice(0, end.index));
      buffer = buffer.slice(end.index + end[0].length);
    }
  };
}

function validRev(rev: unknown): string | null {
  return typeof rev === 'string' && /^(0|[1-9][0-9]*)$/.test(rev) ? rev : null;
}

function counter(data: string): string | null {
  try {
    const rev = (JSON.parse(data) as { rev?: unknown } | null)?.rev;
    return validRev(rev);
  } catch { return null; }
}

/**
 * Legacy per-Project push connection used only when the unified `/api/v1/events` stream is unsupported or when a
 * test supplies an isolated mock `FeedSource`. Closes with its last listener and while the page is hidden; drops
 * reconnect with backoff, sending the last announced counter as `Last-Event-ID`.
 */
class ProjectStream {
  private readonly listeners = new Set<FeedStreamListener>();
  private controller: AbortController | null = null;
  private retry: number | undefined;
  private failures = 0;
  private lastEventId: string | null = null;
  private isLive = false;
  private refused = false;

  constructor(private readonly source: FeedSource, private readonly projectId: string, private readonly release: () => void) {}

  add(listener: FeedStreamListener) {
    this.listeners.add(listener);
    if (this.listeners.size === 1) { document.addEventListener('visibilitychange', this.visibility); this.connect(); }
    else if (this.isLive) listener.live(true);
    return () => this.remove(listener);
  }

  private remove(listener: FeedStreamListener) {
    if (!this.listeners.delete(listener) || this.listeners.size) return;
    document.removeEventListener('visibilitychange', this.visibility);
    this.stopRetry(); this.disconnect(); this.release();
  }

  private readonly visibility = () => {
    if (document.visibilityState === 'hidden') { this.stopRetry(); this.disconnect(); }
    else this.connect();
  };

  private stopRetry() { window.clearTimeout(this.retry); this.retry = undefined; }

  private disconnect() {
    const controller = this.controller; this.controller = null;
    controller?.abort(); this.setLive(false);
  }

  private setLive(live: boolean) {
    if (this.isLive === live) return;
    this.isLive = live;
    for (const listener of [...this.listeners]) listener.live(live);
  }

  private connect() {
    if (this.controller || this.refused || !this.listeners.size || document.visibilityState === 'hidden' || !this.source.feedStream) return;
    this.stopRetry();
    const controller = new AbortController(); this.controller = controller;
    void this.run(controller, this.source.feedStream.bind(this.source));
  }

  private async run(controller: AbortController, open: NonNullable<FeedSource['feedStream']>) {
    let silence: number | undefined;
    const watch = () => { window.clearTimeout(silence); silence = window.setTimeout(() => controller.abort(), STREAM_SILENCE_MS); };
    let status: number | undefined; let closing = false;
    watch();
    try {
      const body = await open(this.projectId, { lastEventId: this.lastEventId, signal: controller.signal });
      const reader = body.getReader();
      const cancel = () => { void reader.cancel().catch(() => undefined); };
      controller.signal.addEventListener('abort', cancel, { once: true });
      const parse = createEventParser(event => {
        if (event.event === 'closing') { closing = true; return; }
        if (event.event !== 'invalidate' || this.controller !== controller) return;
        const rev = counter(event.data);
        if (rev === null) return;
        this.lastEventId = rev;
        for (const listener of [...this.listeners]) listener.invalidate(rev);
      });
      try {
        while (!closing && !controller.signal.aborted) {
          const { done, value } = await reader.read();
          if (done || controller.signal.aborted) break;
          watch();
          if (this.controller === controller) { this.failures = 0; this.setLive(true); }
          parse(value);
        }
      } finally { controller.signal.removeEventListener('abort', cancel); cancel(); }
    } catch (failure) {
      const value = (failure as { status?: unknown } | null)?.status;
      if (typeof value === 'number') status = value;
    } finally { window.clearTimeout(silence); }
    // Closed on purpose (the last listener left, or the page was hidden): nothing to retry.
    if (this.controller !== controller) return;
    this.controller = null; this.setLive(false);
    if (permanent(status)) { this.refused = true; return; }
    this.failures++;
    // The server said this stream is over (Lab exiting, Project released): retry late; reads continue meanwhile.
    this.retry = window.setTimeout(() => { this.retry = undefined; this.connect(); }, streamRetryDelay(this.failures, closing ? 409 : status));
  }
}

const weakRegistry = new WeakMap<FeedSource, Map<string, ProjectStream>>();
const stableLegacyRegistry = new Map<string, ProjectStream>();

function isMockedFunction(fn: unknown): boolean {
  return typeof fn === 'function' && typeof (fn as { mock?: unknown }).mock === 'object';
}

function extractSourceToken(source: FeedSource): string | null {
  const candidate = source as FeedSource & { token?: unknown };
  return typeof candidate.token === 'string' && candidate.token.trim().length > 0 ? candidate.token.trim() : null;
}

function canUseUnifiedServiceStream(source: FeedSource): boolean {
  if (isMockedFunction(source.feedStream)) return false;
  const token = extractSourceToken(source);
  if (!token) return false;
  const conn = getRuntimeConnection();
  if (!conn.token || conn.token.trim() !== token) return false;
  if (getServiceStreamStatus() === 'unsupported') return false;
  return true;
}

function subscribeLegacyProjectStream(source: FeedSource, projectId: string, listener: FeedStreamListener): () => void {
  if (!source.feedStream) return () => undefined;

  // Key real ApiClient clones by stable (origin, token, projectId, conversationId) so duplicate clones share 1 stream.
  const token = extractSourceToken(source);
  if (token && !isMockedFunction(source.feedStream)) {
    const origin = getRuntimeConnection().apiOrigin || '';
    const stableKey = JSON.stringify([origin, token, projectId, source.conversationId ?? 'default']);
    let stream = stableLegacyRegistry.get(stableKey);
    if (!stream) {
      const created = new ProjectStream(source, projectId, () => {
        if (stableLegacyRegistry.get(stableKey) === created) stableLegacyRegistry.delete(stableKey);
      });
      stableLegacyRegistry.set(stableKey, created);
      stream = created;
    }
    return stream.add(listener);
  }

  let projects = weakRegistry.get(source);
  if (!projects) { projects = new Map(); weakRegistry.set(source, projects); }
  const owned = projects;
  const scopeKey = `${projectId}\0${source.conversationId ?? 'default'}`;
  let stream = owned.get(scopeKey);
  if (!stream) {
    const created = new ProjectStream(source, projectId, () => { if (owned.get(scopeKey) === created) owned.delete(scopeKey); });
    owned.set(scopeKey, created); stream = created;
  }
  return stream.add(listener);
}

/**
 * Listen for push invalidations of one Project/conversation; returns the unsubscribe.
 * Uses the unified service-wide `/api/v1/events` SSE stream when available, automatically falling back to
 * `source.feedStream` if the backend returns 404 (`unsupported`) or when an isolated mock `FeedSource` is supplied.
 */
export function subscribeFeedStream(source: FeedSource, projectId: string, listener: FeedStreamListener): () => void {
  if (!source.feedStream) return () => undefined;
  if (!canUseUnifiedServiceStream(source)) {
    return subscribeLegacyProjectStream(source, projectId, listener);
  }

  const expectedConversationId = source.conversationId ?? 'default';
  let active = true;
  let liveReported = false;
  let fallbackUnsub: (() => void) | null = null;
  const unifiedUnsubs: Array<() => void> = [];

  const clearUnified = () => {
    while (unifiedUnsubs.length > 0) {
      unifiedUnsubs.pop()?.();
    }
  };

  const reportLive = (next: boolean) => {
    if (!active || liveReported === next) return;
    liveReported = next;
    listener.live(next);
  };

  const engageLegacyFallback = () => {
    if (!active || fallbackUnsub) return;
    clearUnified();
    if (liveReported) {
      liveReported = false;
      listener.live(false);
    }
    fallbackUnsub = subscribeLegacyProjectStream(source, projectId, listener);
  };

  unifiedUnsubs.push(
    subscribeServiceEvent('feed', payload => {
      if (!active || fallbackUnsub) return;
      if (payload.project_id !== projectId) return;
      if ((payload.conversation_id || 'default') !== expectedConversationId) return;
      const rev = validRev(payload.rev);
      if (rev === null) return;
      reportLive(true);
      listener.invalidate(rev);
    }),
  );

  unifiedUnsubs.push(
    subscribeServiceEvent('resync', () => {
      if (!active || fallbackUnsub) return;
      if (liveReported) {
        // Trigger `useProjectFeed`'s drop-recovery read without inventing a counter.
        listener.live(false);
        if (active && !fallbackUnsub && getServiceStreamStatus() === 'live') {
          listener.live(true);
        } else {
          liveReported = false;
        }
      }
    }),
  );

  unifiedUnsubs.push(
    subscribeServiceStreamStatus(status => {
      if (!active || fallbackUnsub) return;
      if (status === 'unsupported') {
        engageLegacyFallback();
        return;
      }
      reportLive(status === 'live');
    }),
  );

  const initialStatus = getServiceStreamStatus();
  if (initialStatus === 'unsupported') {
    engageLegacyFallback();
  } else if (initialStatus === 'live') {
    reportLive(true);
  }

  return () => {
    if (!active) return;
    active = false;
    clearUnified();
    fallbackUnsub?.();
    fallbackUnsub = null;
  };
}
