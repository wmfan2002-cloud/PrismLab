import { vi } from 'vitest';
import type { FeedSource, FeedStreamOpen } from '../chat/feed/feedApi';
import type { FeedResponse } from '../chat/feed/types';

/** A server-sent body the test writes into, recording whether the client cancelled it. */
export function controlledBody() {
  let controller!: ReadableStreamDefaultController<Uint8Array>;
  const cancelled = vi.fn();
  const body = new ReadableStream<Uint8Array>({ start(value) { controller = value; }, cancel(reason) { cancelled(reason); } });
  const encoder = new TextEncoder();
  return {
    body, cancelled,
    send(text: string) { controller.enqueue(encoder.encode(text)); },
    end() { controller.close(); },
    fail() { controller.error(new TypeError('connection reset')); },
  };
}
export type ControlledBody = ReturnType<typeof controlledBody>;

export function invalidation(rev: string) { return `id: ${rev}\nevent: invalidate\ndata: {"rev":"${rev}"}\n\n`; }
export const READY = ': ready\n\n';
export const KEEPALIVE = ': keepalive\n\n';
export const CLOSING = 'event: closing\ndata: {"reason":"service_stopping"}\n\n';

/**
 * A FeedSource with a push stream. Each open records its arguments and gets a fresh body, unless a refusal was
 * queued (an object with `status`, as ApiClient throws).
 */
export function streamingSource(feed: () => Promise<FeedResponse> = async () => { throw new Error('no feed in this test'); }) {
  const opens: (FeedStreamOpen & { projectId: string; stream: ControlledBody })[] = [];
  const refusals: unknown[] = [];
  const feedStream = vi.fn(async (projectId: string, open: FeedStreamOpen) => {
    if (refusals.length) throw refusals.shift();
    const stream = controlledBody(); opens.push({ ...open, projectId, stream });
    return stream.body;
  });
  const source = { feed: vi.fn<FeedSource['feed']>().mockImplementation(feed), activity: vi.fn<FeedSource['activity']>(), activityDetail: vi.fn<FeedSource['activityDetail']>(), feedStream } satisfies FeedSource;
  return { source, opens, refusals, latest: () => opens[opens.length - 1] };
}

/** Lets stream reads and promise chains run under fake timers without moving the clock. */
export async function settle(rounds = 8) { for (let round = 0; round < rounds; round++) await vi.advanceTimersByTimeAsync(0); }
