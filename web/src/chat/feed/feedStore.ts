import type { SummaryReport } from '../types';
import type { ActivitySummary, Decimal, FeedMessage, FeedResponse, FeedScope, MessageDeliveryUpdate, RunActivity, TurnState, TurnView } from './types';

/** `RunActivity` carries no `rev`; the response `rev` it arrived with orders competing copies. */
export type RunEntry = RunActivity & { seen_rev: Decimal };
export type FeedState = {
  /** Highest response `rev` merged so far; the next request uses it as `since`. */
  rev: Decimal | null;
  /** Next `before` cursor (API.md `history_before`); `null` before the first window and once the start is reached. */
  history: Decimal | null;
  messages: Record<string, FeedMessage>;
  activities: Record<string, ActivitySummary>;
  turns: Record<string, TurnView>;
  runs: Record<string, RunEntry>;
};
export const emptyFeed: FeedState = { rev: null, history: null, messages: {}, activities: {}, turns: {}, runs: {} };

function toBigInt(value: Decimal) { try { return BigInt(value); } catch { return -1n; } }
function isCanonicalDigits(value: string): boolean {
  const len = value.length;
  if (len === 0) return false;
  for (let i = 0; i < len; i += 1) {
    const code = value.charCodeAt(i);
    if (code < 48 || code > 57) return false;
  }
  return len === 1 || value.charCodeAt(0) !== 48;
}
export function compareDecimal(left: Decimal, right: Decimal) {
  if (left === right) return 0;
  if (isCanonicalDigits(left) && isCanonicalDigits(right)) {
    if (left.length !== right.length) return left.length < right.length ? -1 : 1;
    return left < right ? -1 : 1;
  }
  const a = toBigInt(left); const b = toBigInt(right);
  return a < b ? -1 : a > b ? 1 : 0;
}
export function runKey(taskId: string, runId: string) { return `${taskId}\n${runId}`; }

function upsert<T extends { rev: Decimal }>(records: Record<string, T>, items: readonly T[], key: (item: T) => string) {
  let next = records;
  for (const item of items) {
    const id = key(item); const current = next[id];
    if (current && compareDecimal(item.rev, current.rev) <= 0) continue;
    if (next === records) next = { ...records };
    next[id] = item;
  }
  return next;
}

function sameDeliveryTarget(left: FeedMessage, right: FeedMessage | MessageDeliveryUpdate) {
  return left.id === right.id && left.target_run === right.target_run && left.recipient === right.recipient;
}
function newerDeliveryView(incoming: FeedMessage | MessageDeliveryUpdate, current: FeedMessage) {
  return incoming.delivery_view_rev !== undefined && (current.delivery_view_rev === undefined || compareDecimal(incoming.delivery_view_rev, current.delivery_view_rev) > 0);
}
function deliveryView(message: FeedMessage | MessageDeliveryUpdate) {
  return { effective_pending: message.effective_pending, retirement: message.retirement, delivery_view_rev: message.delivery_view_rev, current_delivery: message.current_delivery };
}
/** Body and delivery projections advance independently; neither cursor may roll back the other. */
function mergeMessages(records: Record<string, FeedMessage>, items: readonly FeedMessage[], updates: readonly MessageDeliveryUpdate[] = []) {
  let next = records;
  for (const item of items) {
    const current = next[item.id];
    let message = item;
    if (current) {
      const newerBody = compareDecimal(item.rev, current.rev) > 0;
      message = newerBody ? item : current;
      if (sameDeliveryTarget(current, item)) {
        if (newerDeliveryView(item, current)) message = newerBody ? item : { ...current, ...deliveryView(item) };
        else if (newerBody && current.delivery_view_rev !== undefined) message = { ...item, ...deliveryView(current) };
      }
    }
    if (message === current) continue;
    if (next === records) next = { ...records };
    next[item.id] = message;
  }
  for (const update of updates) {
    const current = next[update.id];
    if (!current || !sameDeliveryTarget(current, update) || !newerDeliveryView(update, current)) continue;
    if (next === records) next = { ...records };
    next[update.id] = { ...current, ...deliveryView(update) };
  }
  return next;
}

const TERMINAL_ACTIVITY_STATUSES: ReadonlySet<string> = new Set(['completed', 'failed', 'declined', 'unresolved']);
export const RETAIN_FULL_ACTIVITY_COUNT = 150;
export const RETAIN_MEDIUM_ACTIVITY_COUNT = 400;
export const MAX_SETTLED_ACTIVITY_OUTPUT_CHARS = 16_384;
export const COMPACT_STALE_ACTIVITY_OUTPUT_CHARS = 2_048;
export const COMPACT_ANCIENT_ACTIVITY_OUTPUT_CHARS = 512;
export const MAX_SETTLED_ACTIVITY_FIELD_CHARS = 16_384;
export const COMPACT_STALE_ACTIVITY_FIELD_CHARS = 1_024;
export const COMPACT_ANCIENT_ACTIVITY_FIELD_CHARS = 256;
const LAB_TOOL_PRESERVE_OUTPUT_CHARS = 4_096;
const compactedActivityTier = new WeakMap<ActivitySummary, number>();

function sliceHeadSafe(text: string, limit: number): string {
  if (text.length <= limit) return text;
  const last = text.charCodeAt(limit - 1);
  const end = last >= 0xd800 && last <= 0xdbff ? limit - 1 : limit;
  return text.slice(0, end);
}

function sliceTailSafe(text: string, limit: number): string {
  if (text.length <= limit) return text;
  let start = text.length - limit;
  if (start < text.length) {
    const first = text.charCodeAt(start);
    if (first >= 0xdc00 && first <= 0xdfff) start += 1;
  }
  return text.slice(start);
}

function isSettledActivity(activity: ActivitySummary, turns: Record<string, TurnView>): boolean {
  if (!TERMINAL_ACTIVITY_STATUSES.has(activity.status)) return false;
  const turn = turns[activity.turn_id];
  return !turn || !isActiveTurnState(turn.state);
}

function compactActivity(activity: ActivitySummary, outputLimit: number, fieldLimit: number, tier = 0): ActivitySummary {
  if (tier > 0 && (compactedActivityTier.get(activity) ?? 0) >= tier) return activity;
  let outputPreview = activity.output_preview;
  if (outputPreview) {
    const effectiveLimit = activity.kind === 'lab_tool' && !outputPreview.truncated
      ? Math.max(outputLimit, LAB_TOOL_PRESERVE_OUTPUT_CHARS)
      : outputLimit;
    if (outputPreview.text.length > effectiveLimit) {
      const text = activity.kind === 'reasoning'
        ? sliceHeadSafe(outputPreview.text, effectiveLimit)
        : sliceTailSafe(outputPreview.text, effectiveLimit);
      outputPreview = {
        text,
        total_bytes: Math.max(outputPreview.total_bytes, outputPreview.text.length),
        truncated: true,
      };
    }
  }

  let input = activity.input;
  for (let index = 0; index < activity.input.length; index++) {
    const field = activity.input[index];
    if (field.value !== null && field.value.length > fieldLimit) {
      if (input === activity.input) input = activity.input.slice();
      input[index] = { ...field, value: `${sliceHeadSafe(field.value, fieldLimit)}…` };
    }
  }

  if (outputPreview === activity.output_preview && input === activity.input) {
    if (tier > 0) compactedActivityTier.set(activity, tier);
    return activity;
  }
  const compacted: ActivitySummary = { ...activity, output_preview: outputPreview, input };
  if (tier > 0) compactedActivityTier.set(compacted, tier);
  return compacted;
}

/**
 * Bound JS heap retained by verbose settled tool outputs while preserving full details for
 * active runs, the most recent 150 activities (up to 16KB), medium history (2KB), ancient history (512B),
 * and all visible message text.
 */
function compactSettledActivities(
  activities: Record<string, ActivitySummary>,
  turns: Record<string, TurnView>,
): Record<string, ActivitySummary> {
  const entries = Object.values(activities);
  if (entries.length === 0) return activities;

  let next = activities;
  if (entries.length <= RETAIN_FULL_ACTIVITY_COUNT) {
    for (const item of entries) {
      if ((compactedActivityTier.get(item) ?? 0) >= 1) continue;
      if (!isSettledActivity(item, turns)) continue;
      const compacted = compactActivity(item, MAX_SETTLED_ACTIVITY_OUTPUT_CHARS, MAX_SETTLED_ACTIVITY_FIELD_CHARS, 1);
      if (compacted !== item) {
        if (next === activities) next = { ...activities };
        next[item.id] = compacted;
      }
    }
    return next;
  }

  const ordered = entries.slice().sort((left, right) => (
    compareDecimal(right.order, left.order) || (left.id < right.id ? -1 : left.id > right.id ? 1 : 0)
  ));
  for (let index = 0; index < ordered.length; index++) {
    const item = ordered[index];
    const tier = index < RETAIN_FULL_ACTIVITY_COUNT ? 1 : index < RETAIN_MEDIUM_ACTIVITY_COUNT ? 2 : 3;
    if ((compactedActivityTier.get(item) ?? 0) >= tier) continue;
    if (!isSettledActivity(item, turns)) continue;
    const outputLimit = tier === 1
      ? MAX_SETTLED_ACTIVITY_OUTPUT_CHARS
      : tier === 2
        ? COMPACT_STALE_ACTIVITY_OUTPUT_CHARS
        : COMPACT_ANCIENT_ACTIVITY_OUTPUT_CHARS;
    const fieldLimit = tier === 1
      ? MAX_SETTLED_ACTIVITY_FIELD_CHARS
      : tier === 2
        ? COMPACT_STALE_ACTIVITY_FIELD_CHARS
        : COMPACT_ANCIENT_ACTIVITY_FIELD_CHARS;
    const compacted = compactActivity(item, outputLimit, fieldLimit, tier);
    if (compacted !== item) {
      if (next === activities) next = { ...activities };
      next[item.id] = compacted;
    }
  }
  return next;
}

function anyTurnSettled(previousTurns: Record<string, TurnView>, nextTurns: Record<string, TurnView>): boolean {
  if (previousTurns === nextTurns) return false;
  for (const id of Object.keys(nextTurns)) {
    const next = nextTurns[id];
    const prev = previousTurns[id];
    if (!isActiveTurnState(next.state) && (!prev || isActiveTurnState(prev.state))) return true;
  }
  return false;
}

function merge(
  state: FeedState,
  response: FeedResponse,
  rev: Decimal | null,
  history: Decimal | null,
  deferCompaction = false,
): FeedState {
  const messages = mergeMessages(state.messages, response.messages, response.delivery_updates);
  const rawActivities = upsert(state.activities, response.activities, item => item.id);
  const turns = upsert(state.turns, response.turns, item => item.id);
  const shouldCompact = !deferCompaction
    && (rawActivities !== state.activities || anyTurnSettled(state.turns, turns));
  const activities = shouldCompact
    ? compactSettledActivities(rawActivities, turns)
    : rawActivities;
  const runs = mergeRuns(state.runs, response.runs, response.rev);
  if (messages === state.messages && activities === state.activities && turns === state.turns && runs === state.runs && rev === state.rev && history === state.history) return state;
  return { rev, history, messages, activities, turns, runs };
}

/**
 * Compact verbose settled activities once after a batch of `applyFeed(..., { deferCompaction: true })` merges.
 * Returns the same `FeedState` reference when no activity needed compaction.
 */
export function compactFeedState(state: FeedState): FeedState {
  const activities = compactSettledActivities(state.activities, state.turns);
  return activities === state.activities ? state : { ...state, activities };
}

/**
 * Merge a `since` page, or the latest window (`window: true`, the request without `since`/`before`), which also
 * sets the history cursor from `history_before`. Body records require a strictly higher `rev`; exact delivery
 * projections require a strictly higher `delivery_view_rev`. The `since` cursor never moves backwards.
 */
export function applyFeed(
  state: FeedState,
  response: FeedResponse,
  { window = false, deferCompaction = false }: { window?: boolean; deferCompaction?: boolean } = {},
): FeedState {
  const rev = state.rev === null || compareDecimal(response.rev, state.rev) > 0 ? response.rev : state.rev;
  return merge(state, response, rev, window ? response.history_before ?? null : state.history, deferCompaction);
}
/**
 * Merge a `before` page (API.md §3). Its `rev` is only the server's current value and never advances the `since`
 * cursor (records changed meanwhile in the newer window would otherwise be skipped). `history_before` becomes the
 * next cursor. A cursor that does not move backwards is retained for an explicit retry; the request owner reports
 * that page as a read failure rather than presenting it as the start of the conversation.
 */
export function applyHistory(state: FeedState, response: FeedResponse): FeedState {
  const next = response.history_before ?? null;
  const history = next !== null && state.history !== null && compareDecimal(next, state.history) >= 0 ? state.history : next;
  return merge(state, response, state.rev, history);
}
function mergeRuns(records: Record<string, RunEntry>, runs: readonly RunActivity[], rev: Decimal) {
  let next = records;
  for (const run of runs) {
    const key = runKey(run.task_id, run.run_id); const current = next[key];
    if (current && compareDecimal(rev, current.seen_rev) <= 0) continue;
    if (next === records) next = { ...records };
    let latestActivity = run.latest_activity;
    if (latestActivity && !isActiveTurnState(run.turn_state) && TERMINAL_ACTIVITY_STATUSES.has(latestActivity.status)) {
      latestActivity = compactActivity(latestActivity, MAX_SETTLED_ACTIVITY_OUTPUT_CHARS, MAX_SETTLED_ACTIVITY_FIELD_CHARS);
    }
    next[key] = latestActivity === run.latest_activity
      ? { ...run, seen_rev: rev }
      : { ...run, latest_activity: latestActivity, seen_rev: rev };
  }
  return next;
}

const ACTIVE: ReadonlySet<string> = new Set<TurnState>(['writing', 'accepted', 'running']);
/** API.md §7: a turn in `writing/accepted/running` keeps the fast polling cadence. */
export function isActiveTurnState(state: TurnState | null | undefined) { return !!state && ACTIVE.has(state); }
export function feedIsActive(state: FeedState) {
  return Object.values(state.turns).some(turn => isActiveTurnState(turn.state)) || Object.values(state.runs).some(run => isActiveTurnState(run.turn_state));
}
/** Latest turn by first-observed order, optionally filtered (e.g. the coordinator's own turns). */
export function latestTurn(state: FeedState, accept: (turn: TurnView) => boolean = () => true) {
  let latest: TurnView | null = null;
  for (const turn of Object.values(state.turns)) if (accept(turn) && (!latest || compareDecimal(turn.order, latest.order) > 0)) latest = turn;
  return latest;
}

const NATIVE_KINDS: ReadonlySet<string> = new Set(['text', 'tool', 'status']);

/** The main chat keeps this Run's resource selection beside its task card. Mirrors the server scope predicate. */
function runResourceNotice(message: FeedMessage) {
  if (message.author !== 'lab' || message.kind !== 'status' || !message.task_id || !message.run_id
    || !message.recipient || !message.delivery_applicable || message.target_run !== message.run_id) return false;
  try {
    const value: unknown = JSON.parse(message.text);
    if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
    const record = value as Record<string, unknown>;
    return record.kind === 'resource_routing' && record.version === 1
      && record.task_id === message.task_id && record.run_id === message.run_id
      && record.instance_id === message.recipient;
  } catch { return false; }
}
/**
 * Defensive scope guard on top of the server filter: the main conversation never shows executor turns or tool
 * traces (each Run is one RunReference card), and a run view never shows another Run's records.
 */
export function scopeFeed(state: FeedState, scope: FeedScope): FeedState {
  // Run scope: turns and traces must carry exactly this Task/Run; task-level messages (no run) of the task stay.
  const keep = (record: { role?: string; task_id: string | null; run_id: string | null }) => scope === 'main'
    ? record.role !== 'executor'
    : record.task_id === scope.task && record.run_id === scope.run;
  const keepMessage = (record: FeedMessage) => scope !== 'main' && record.task_id === scope.task && (record.run_id === null || record.run_id === scope.run)
    && (record.target_run == null || record.target_run === scope.run);
  const pick = <T extends { task_id: string | null; run_id: string | null }>(records: Record<string, T>, accept: (record: T) => boolean) => {
    const entries = Object.entries(records); const kept = entries.filter(([, record]) => accept(record));
    return kept.length === entries.length ? records : Object.fromEntries(kept);
  };
  const turns = pick(state.turns, keep); const activities = pick(state.activities, keep);
  // Main keeps routed executor records (`recipient` set, even once a delivered copy picks up a turn id, or `turn_id`
  // null) but never an executor's own native-turn prose, tool or status lines. Run-bound Lab status stays in the Run
  // view, except its exact resource-routing receipt, which is useful beside the main task card. Mirrors the server.
  const keepMain = (message: FeedMessage) => !(message.author === 'executor' && message.turn_id !== null && message.recipient === null && NATIVE_KINDS.has(message.kind))
    && !(message.author === 'lab' && message.kind === 'status' && message.run_id !== null && !runResourceNotice(message));
  const messages = pick(state.messages, scope === 'main' ? keepMain : keepMessage);
  const runs = scope === 'main' || !Object.keys(state.runs).length ? state.runs : {};
  return turns === state.turns && activities === state.activities && messages === state.messages && runs === state.runs ? state : { ...state, turns, activities, messages, runs };
}

export type TurnItem =
  | { kind: 'text'; message: FeedMessage }
  | { kind: 'message'; message: FeedMessage }
  | { kind: 'legacy_tool'; message: FeedMessage }
  | { kind: 'activity'; activity: ActivitySummary };
export type TranscriptEntry =
  | { kind: 'turn'; key: string; turn: TurnView; items: TurnItem[]; report: SummaryReport | null }
  | { kind: 'message'; key: string; message: FeedMessage }
  | { kind: 'legacy_tool'; key: string; message: FeedMessage }
  | { kind: 'activity'; key: string; activity: ActivitySummary }
  | { kind: 'summary'; key: string; report: SummaryReport }
  | { kind: 'run'; key: string; run: RunEntry };

function itemOrder(item: TurnItem) { return item.kind === 'activity' ? item.activity.order : item.message.sequence; }
function itemId(item: TurnItem) { return item.kind === 'activity' ? item.activity.id : item.message.id; }
function byOrder<T>(order: (item: T) => Decimal, id: (item: T) => string) {
  return (left: T, right: T) => compareDecimal(order(left), order(right)) || (id(left) < id(right) ? -1 : id(left) > id(right) ? 1 : 0);
}
/** Routed inputs stay full messages even when their author and instance match the receiving turn. */
function ownMessage(message: FeedMessage, turn: { role: string; instance_id: string | null }) {
  return message.recipient === null && message.author === turn.role && (message.instance_id === null || turn.instance_id === null || message.instance_id === turn.instance_id);
}

type TurnTranscriptEntry = Extract<TranscriptEntry, { kind: 'turn' }>;

const activityItemCache = new WeakMap<ActivitySummary, Extract<TurnItem, { kind: 'activity' }>>();
const textItemCache = new WeakMap<FeedMessage, Extract<TurnItem, { kind: 'text' }>>();
const messageItemCache = new WeakMap<FeedMessage, Extract<TurnItem, { kind: 'message' }>>();
const legacyToolItemCache = new WeakMap<FeedMessage, Extract<TurnItem, { kind: 'legacy_tool' }>>();

const topMessageEntryCache = new WeakMap<FeedMessage, Extract<TranscriptEntry, { kind: 'message' }>>();
const topLegacyEntryCache = new WeakMap<FeedMessage, Extract<TranscriptEntry, { kind: 'legacy_tool' }>>();
const topActivityEntryCache = new WeakMap<ActivitySummary, Extract<TranscriptEntry, { kind: 'activity' }>>();
const topSummaryEntryCache = new WeakMap<SummaryReport, Extract<TranscriptEntry, { kind: 'summary' }>>();
const topRunEntryCache = new WeakMap<RunEntry, Extract<TranscriptEntry, { kind: 'run' }>>();
const turnEntryCache = new WeakMap<TurnView, TurnTranscriptEntry>();
const transcriptResultCache = new WeakMap<FeedState, { reports: readonly SummaryReport[]; entries: TranscriptEntry[] }>();

function cachedActivityItem(activity: ActivitySummary): Extract<TurnItem, { kind: 'activity' }> {
  let item = activityItemCache.get(activity);
  if (!item) { item = { kind: 'activity', activity }; activityItemCache.set(activity, item); }
  return item;
}
function cachedTextItem(message: FeedMessage): Extract<TurnItem, { kind: 'text' }> {
  let item = textItemCache.get(message);
  if (!item) { item = { kind: 'text', message }; textItemCache.set(message, item); }
  return item;
}
function cachedMessageItem(message: FeedMessage): Extract<TurnItem, { kind: 'message' }> {
  let item = messageItemCache.get(message);
  if (!item) { item = { kind: 'message', message }; messageItemCache.set(message, item); }
  return item;
}
function cachedLegacyToolItem(message: FeedMessage): Extract<TurnItem, { kind: 'legacy_tool' }> {
  let item = legacyToolItemCache.get(message);
  if (!item) { item = { kind: 'legacy_tool', message }; legacyToolItemCache.set(message, item); }
  return item;
}
function cachedTopMessageEntry(message: FeedMessage): TranscriptEntry {
  if (message.kind === 'tool') {
    let entry = topLegacyEntryCache.get(message);
    if (!entry) { entry = { kind: 'legacy_tool', key: `legacy:${message.id}`, message }; topLegacyEntryCache.set(message, entry); }
    return entry;
  }
  let entry = topMessageEntryCache.get(message);
  if (!entry) { entry = { kind: 'message', key: `message:${message.id}`, message }; topMessageEntryCache.set(message, entry); }
  return entry;
}
function cachedTopActivityEntry(activity: ActivitySummary): Extract<TranscriptEntry, { kind: 'activity' }> {
  let entry = topActivityEntryCache.get(activity);
  if (!entry) { entry = { kind: 'activity', key: `activity:${activity.id}`, activity }; topActivityEntryCache.set(activity, entry); }
  return entry;
}
function cachedTopSummaryEntry(report: SummaryReport): Extract<TranscriptEntry, { kind: 'summary' }> {
  let entry = topSummaryEntryCache.get(report);
  if (!entry) { entry = { kind: 'summary', key: `summary:${report.turn_id}`, report }; topSummaryEntryCache.set(report, entry); }
  return entry;
}
function cachedRunEntry(run: RunEntry): Extract<TranscriptEntry, { kind: 'run' }> {
  let entry = topRunEntryCache.get(run);
  if (!entry) { entry = { kind: 'run', key: `run:${runKey(run.task_id, run.run_id)}`, run }; topRunEntryCache.set(run, entry); }
  return entry;
}
function sameTurnItems(left: readonly TurnItem[], right: readonly TurnItem[]): boolean {
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}
function sameReportList(left: readonly SummaryReport[], right: readonly SummaryReport[]): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

/**
 * Group the merged feed into transcript entries with structural sharing: unchanged historical turns preserve
 * identical `TranscriptEntry` and `items` array references across streaming updates. Native text and tool traces
 * of a turn's own instance are nested in that turn. An incoming record after that turn began is a visible boundary
 * inside it; initial input stays before the turn. SummaryOnly turns (or turns with a formal report) replace their
 * own streamed prose only.
 */
export function buildTranscript(state: FeedState, reports: readonly SummaryReport[] = []): TranscriptEntry[] {
  const cachedResult = transcriptResultCache.get(state);
  if (cachedResult && sameReportList(cachedResult.reports, reports)) {
    return cachedResult.entries;
  }
  const reportByTurn = new Map(reports.map(report => [report.turn_id, report]));
  const buckets = new Map<string, TurnItem[]>(Object.keys(state.turns).map(id => [id, []]));
  const top: { entry: TranscriptEntry; order: Decimal }[] = [];
  const detachedSummary = new Map<string, Decimal>();
  for (const message of Object.values(state.messages)) {
    const turn = message.turn_id ? state.turns[message.turn_id] : undefined;
    const report = message.turn_id ? reportByTurn.get(message.turn_id) : undefined;
    if (turn && ownMessage(message, turn)) {
      const prose = message.kind === 'text' && message.display_text == null;
      if ((turn.summary_only || report) && (prose || message.kind === 'status')) continue;
      buckets.get(turn.id)!.push(message.kind === 'tool' ? cachedLegacyToolItem(message) : prose ? cachedTextItem(message) : cachedMessageItem(message));
    } else if (turn && compareDecimal(message.sequence, turn.order) > 0
      && (message.author === 'user' || message.author === 'lab' || message.recipient === turn.instance_id)) {
      // The recorded turn id, not the author label or message text, places an interjection/feedback in time.
      // It remains a full message, never native prose or a foldable tool trace.
      buckets.get(turn.id)!.push(cachedMessageItem(message));
    } else if (!turn && report && ownMessage(message, { role: 'coordinator', instance_id: report.coordinator_id }) && (message.kind === 'text' || message.kind === 'status')) {
      const previous = detachedSummary.get(report.turn_id);
      if (!previous || compareDecimal(message.sequence, previous) < 0) detachedSummary.set(report.turn_id, message.sequence);
    } else top.push({ entry: cachedTopMessageEntry(message), order: message.sequence });
  }
  for (const activity of Object.values(state.activities)) {
    const bucket = buckets.get(activity.turn_id); const turn = state.turns[activity.turn_id];
    // Reasoning of a SummaryOnly turn is streamed native text too; only the formal report represents that turn.
    if (bucket && activity.kind === 'reasoning' && (turn.summary_only || reportByTurn.has(turn.id))) continue;
    if (bucket) bucket.push(cachedActivityItem(activity));
    else top.push({ entry: cachedTopActivityEntry(activity), order: activity.order });
  }
  const sortTurnItems = byOrder(itemOrder, itemId);
  for (const turn of Object.values(state.turns)) {
    const items = buckets.get(turn.id)!.sort(sortTurnItems);
    const report = reportByTurn.get(turn.id) ?? null;
    const prev = turnEntryCache.get(turn);
    let entry: TurnTranscriptEntry;
    if (prev && prev.report === report && sameTurnItems(prev.items, items)) {
      entry = prev;
    } else {
      entry = { kind: 'turn', key: `turn:${turn.id}`, turn, items, report };
      turnEntryCache.set(turn, entry);
    }
    top.push({ entry, order: turn.order });
  }
  for (const report of reports) if (!state.turns[report.turn_id]) top.push({ entry: cachedTopSummaryEntry(report), order: detachedSummary.get(report.turn_id) ?? report.sequence });
  const entries = top.sort(byOrder(item => item.order, item => item.entry.key)).map(item => item.entry);
  const result = placeRuns(entries, state);
  transcriptResultCache.set(state, { reports, entries: result });
  return result;
}

/**
 * A Run card follows the first record bound to that Task/Run (usually the dispatch projection inside the coordinator
 * turn). Runs without an anchor in the loaded window are appended only while their latest turn is still active.
 * Pre-indexes earliest message anchors in O(entries + messages + runs).
 */
function placeRuns(entries: TranscriptEntry[], state: FeedState): TranscriptEntry[] {
  const runs = Object.values(state.runs);
  if (!runs.length) return entries;
  const earliestByRun = new Map<string, { index: number; order: Decimal }>();
  const considerMessage = (message: FeedMessage, index: number) => {
    if (!message.task_id || !message.run_id) return;
    const key = runKey(message.task_id, message.run_id);
    const previous = earliestByRun.get(key);
    if (!previous || compareDecimal(message.sequence, previous.order) < 0) {
      earliestByRun.set(key, { index, order: message.sequence });
    }
  };
  for (let index = 0; index < entries.length; index += 1) {
    const entry = entries[index];
    if (entry.kind === 'turn') {
      for (const item of entry.items) {
        if (item.kind !== 'activity') considerMessage(item.message, index);
      }
    } else if (entry.kind === 'message' || entry.kind === 'legacy_tool') {
      considerMessage(entry.message, index);
    }
  }
  const anchors = new Map<number, { run: RunEntry; order: Decimal }[]>();
  const trailing: RunEntry[] = [];
  for (const run of runs) {
    const anchor = earliestByRun.get(runKey(run.task_id, run.run_id));
    if (anchor) {
      const list = anchors.get(anchor.index);
      if (list) list.push({ run, order: anchor.order });
      else anchors.set(anchor.index, [{ run, order: anchor.order }]);
    } else if (isActiveTurnState(run.turn_state)) {
      trailing.push(run);
    }
  }
  if (anchors.size === 0 && trailing.length === 0) return entries;
  const placed: TranscriptEntry[] = [];
  const sortAnchor = byOrder<{ run: RunEntry; order: Decimal }>(
    item => item.order,
    item => runKey(item.run.task_id, item.run.run_id),
  );
  entries.forEach((entry, index) => {
    placed.push(entry);
    const anchored = anchors.get(index);
    if (anchored) {
      anchored.sort(sortAnchor);
      for (const { run } of anchored) placed.push(cachedRunEntry(run));
    }
  });
  if (trailing.length > 0) {
    trailing.sort((left, right) => (left.active_since_ms ?? 0) - (right.active_since_ms ?? 0));
    for (const run of trailing) placed.push(cachedRunEntry(run));
  }
  return placed;
}

export type TurnRenderItem = TurnItem | { kind: 'group'; key: string; activities: ActivitySummary[] };
const GROUPABLE: ReadonlySet<string> = new Set(['read', 'search', 'command', 'file_change', 'web', 'mcp', 'reasoning', 'plan', 'sub_agent']);
const PROCESS_STATUSES: ReadonlySet<string> = new Set(['pending', 'started', 'output_only', 'completed', 'failed', 'declined', 'unresolved']);
/** Known activity shares stable process rows; approvals and unknown shapes stay outside. Outcomes remain distinct. */
export function isGroupableActivity(activity: ActivitySummary) {
  if (!GROUPABLE.has(activity.kind) || activity.flags.unsupported_shape) return false;
  if (activity.kind === 'reasoning' || activity.kind === 'plan') return activity.status === 'completed' || activity.status === 'started';
  return PROCESS_STATUSES.has(activity.status);
}
/** Display-only grouping: each leaf retains its identity, exact outcome and independently expandable output. */
export function groupTurnItems(items: readonly TurnItem[]): TurnRenderItem[] {
  const grouped: TurnRenderItem[] = []; let pending: ActivitySummary[] = [];
  const flush = () => {
    if (pending.length >= 2) grouped.push({ kind: 'group', key: `group:${pending[0].id}`, activities: pending });
    else grouped.push(...pending.map(activity => ({ kind: 'activity' as const, activity })));
    pending = [];
  };
  for (const item of items) {
    if (item.kind === 'activity' && isGroupableActivity(item.activity)) pending.push(item.activity);
    else { flush(); grouped.push(item); }
  }
  flush();
  return grouped;
}
