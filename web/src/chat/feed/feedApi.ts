import type { ActivityDetail, ActivityDetailText, FeedQuery, FeedResponse } from './types';

/** Opening the push stream (API.md §9): the counter already announced, and the abort for the whole stream. */
export type FeedStreamOpen = { lastEventId: string | null; signal: AbortSignal };

/**
 * The three read-only feed endpoints and the optional push stream. `ApiClient` implements this structurally (it
 * carries the authenticated GET), so this module only holds the contract paths and stays free of runtime imports
 * from `api.ts`.
 */
export type FeedSource = {
  /** An immutable team identity, absent for legacy/default routes. Token renewal does not change it. */
  readonly conversationId?: string;
  feed(projectId: string, query: FeedQuery): Promise<FeedResponse>;
  activity(projectId: string, activityId: string): Promise<ActivityDetail>;
  activityDetail(projectId: string, activityId: string, detailId: string): Promise<ActivityDetailText>;
  /**
   * The SSE body once the server answered 200 with `text/event-stream`; otherwise rejects with an error carrying the
   * HTTP `status` (0 for a network failure). Without it the feed only polls.
   */
  feedStream?(projectId: string, open: FeedStreamOpen): Promise<ReadableStream<Uint8Array>>;
};

const segment = encodeURIComponent;
function projectPath(projectId: string) { return `/projects/${segment(projectId)}`; }

/** API.md §3. `since` wins over `before` (they are mutually exclusive); neither requests the latest window. */
export function feedPath(projectId: string, { scope, since, before, limit }: FeedQuery) {
  const params = new URLSearchParams();
  if (scope === 'main') params.set('scope', 'main');
  else { params.set('scope', 'run'); params.set('task', scope.task); params.set('run', scope.run); }
  if (since) params.set('since', since);
  else if (before) params.set('before', before);
  if (limit !== undefined) params.set('limit', String(limit));
  return `${projectPath(projectId)}/feed?${params}`;
}
/** API.md §9: no query string; the token and the known counter travel only in headers. */
export function feedStreamPath(projectId: string) { return `${projectPath(projectId)}/feed/stream`; }
export function activityPath(projectId: string, activityId: string) { return `${projectPath(projectId)}/activities/${segment(activityId)}`; }
export function activityDetailPath(projectId: string, activityId: string, detailId: string) { return `${activityPath(projectId, activityId)}/details/${segment(detailId)}`; }
