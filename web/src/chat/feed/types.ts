import type { Message, MessageRetirement, TokenCoverage } from '../types';
import type { CostReservation, FrozenUsagePrice } from '../../pricing/types';

// DTOs for the phase-1 feed contract (.workflow/implementation/CONSOLE-2026-10-20-agent-chat-ui/API.md).
// Every string is redacted by the server before storage; the client never reveals or re-derives hidden values.

/** Decimal string counters (`rev`, `order`, `sequence`) compared with BigInt. */
export type Decimal = string;

export type FeedScope = 'main' | { task: string; run: string };
/** `since` (incremental) and `before` (older history window) are mutually exclusive; neither = latest window. */
export type FeedQuery = { scope: FeedScope; since?: Decimal | null; before?: Decimal | null; limit?: number };

export type FeedMessage = Message & { rev: Decimal; observed_at_ms: number | null };

export const TURN_STATES = ['planned', 'writing', 'accepted', 'running', 'completed', 'interrupted', 'failed', 'reconcile', 'abandoned'] as const;
export type TurnState = (typeof TURN_STATES)[number];
/**
 * Upstream usage. `scope` names which window the numbers describe (`null` for records written before the field
 * existed, or reports that never named one — never guessed from the runtime). `input_includes_cache` says whether
 * the input count contains cache reads (`null` when unreported). Numbers stay `null` when unknown; a reported 0 is known.
 * `cost_usd` is always this window's cost. `session_cost_usd` is the native session's running total when the runtime
 * reports only that (Claude); the server then derives `cost_usd` from it, and keeps it `null` when it cannot.
 */
export type TurnUsage = {
  source: 'upstream';
  scope: 'turn_total' | 'last_request' | 'last_message' | null;
  input_includes_cache: boolean | null;
  input_tokens: number | null; output_tokens: number | null; cost_usd: number | null;
  session_cost_usd?: number | null;
  cost_source?: 'native' | 'estimated' | 'unknown';
  estimated_cost_usd?: string | null;
  price_ref?: FrozenUsagePrice | null;
  /** Recognized accounting fields; decimal USD strings are separate from the legacy display floats. */
  metering?: {
    token_coverage: TokenCoverage | null; cache_read_tokens: number | null; cache_write_tokens: number | null;
    cost_usd: string | null; session_cost_usd: string | null; token_counter_regressed: boolean; cumulative_regressed: boolean;
    token_lower_bound?: { tokens: string; coverage: TokenCoverage }; cumulative_covered_order?: number;
    cost_lower_bound?: string; cost_counter_regressed?: boolean;
  };
};
export const TURN_ERROR_CATEGORIES = ['auth_required', 'model_unavailable', 'quota_exceeded', 'rate_limited', 'upstream_transient', 'other'] as const;
/**
 * Why a native turn failed (API.md TurnView.error). `message` is already redacted and bounded by the server
 * (`truncated` says a bound dropped text); `null` when the native side gave no usable reason, so only `code` names it.
 */
export type TurnError = {
  code: string;
  category: (typeof TURN_ERROR_CATEGORIES)[number] | (string & {});
  source: 'native' | 'stderr' | 'none' | (string & {});
  message: string | null;
  truncated: boolean;
};
/**
 * A native session's context-window reading, exactly as the runtime reported it. `used_tokens: null` = the runtime
 * said the count is unknown (just compacted); `window_tokens: null` = no window reported (never a Lab default).
 */
export type ContextReading = { used_tokens: number | null; window_tokens: number | null; observed_at_ms: number | null };
export type ContextReground = {
  reason: 'compacted' | 'resumed' | 'new_coordinator_session';
  state_version: string;
  delivered: boolean;
};
export type TurnView = {
  id: string; rev: Decimal; order: Decimal;
  role: 'coordinator' | 'executor'; instance_id: string;
  /** Lab session of this turn (absent from older servers); readings never cross sessions. */
  session_id?: string;
  /** Latest native context reading reported during or right after this turn; absent from older servers. */
  context?: ContextReading | null;
  /** Current Lab context carried by this input; only an explicit receipt establishes delivery. */
  context_reground?: ContextReground | null;
  /** Frozen admission amount and its actual settlement/release receipt; absent from older records. */
  cost_reservation?: CostReservation | null;
  task_id: string | null; run_id: string | null; revision: number | null;
  state: TurnState; summary_only: boolean;
  /** Input identities and explicit non-receipt permit redelivery without creating a second user message. */
  message_ids?: string[]; redelivered?: string[]; redeliverable?: boolean;
  /** Persisted same-session continuation links; the original failed state remains in history. */
  continuation_of?: string | null; auto_continued_by?: string | null;
  started_at_ms: number | null; ended_at_ms: number | null;
  /** Latest native output/activity observed in this turn, or its start; absent from older servers, null if unknown. */
  last_activity_at_ms?: number | null;
  usage: TurnUsage | null; error: TurnError | null;
  /**
   * The model this turn's process reported at its native handshake (Codex thread, Claude `system/init`, ACP session
   * response, Pi `get_state`); `null` when none was reported or the attempt predates observations, absent from older
   * servers. A resumed session reports the model it keeps, which may differ from the current native default.
   */
  observed_model?: string | null;
  header_capture?: import('../../api').NativeHeaderObservation | null;
  /** Exact attempt facts; never inferred from the current instance or from each other. */
  requested_effort?: string | null; observed_effort?: string | null;
};

export const ACTIVITY_KINDS = ['command', 'file_change', 'read', 'search', 'web', 'mcp', 'lab_tool', 'plan', 'reasoning', 'sub_agent', 'other'] as const;
export type ActivityKind = (typeof ACTIVITY_KINDS)[number];
export const ACTIVITY_STATUSES = ['pending', 'started', 'output_only', 'awaiting_approval', 'completed', 'failed', 'declined', 'unresolved'] as const;
export type ActivityStatus = (typeof ACTIVITY_STATUSES)[number];

export type ActivityField = { label: string; value: string | null; hidden: boolean };
export type OutputPreview = { text: string; total_bytes: number; truncated: boolean };
export type ActivityDuration = { ms: number; source: 'native' | 'lab' };
export type FileChangeKind = 'added' | 'modified' | 'deleted' | 'renamed' | 'unknown';
export type FileChange = { path: string | null; hidden: boolean; change: FileChangeKind; additions: number | null; deletions: number | null; detail_id: string | null };
export type PlanStep = { text: string; status: 'pending' | 'in_progress' | 'completed' };
export type ActivityFlags = { private_file: boolean; unsupported_shape: boolean; hidden_fields: number };

export type ActivitySummary = {
  id: string; rev: Decimal; order: Decimal; turn_id: string;
  /** Same-turn parent tool activity reported natively; absent from older records/servers. */
  parent_activity_id?: string | null;
  instance_id: string; role: 'coordinator' | 'executor';
  task_id: string | null; run_id: string | null; revision: number | null;
  // Unknown future values are displayed as `other` / an unknown status; the type stays open for them.
  kind: ActivityKind | (string & {});
  tool_name: string; summary: string;
  status: ActivityStatus | (string & {});
  input: ActivityField[];
  output_preview: OutputPreview | null;
  exit_code: number | null; cwd: string | null; duration: ActivityDuration | null;
  started_at_ms: number | null; ended_at_ms: number | null;
  files: FileChange[]; plan: PlanStep[] | null; approval_id: string | null;
  flags: ActivityFlags;
};

export type ActivityOutput = { head: string; tail: string; total_bytes: number; omitted_bytes: number; truncated: boolean };
export type ActivityDetailRef = { id: string; kind: 'diff' | 'reasoning'; file_path: string | null; bytes: number; truncated: boolean };
/** `GET activities/{id}`: every summary field, with the full head/tail output in place of `output_preview`. */
export type ActivityDetail = Omit<ActivitySummary, 'output_preview'> & { output: ActivityOutput | null; details: ActivityDetailRef[] };
/** `GET activities/{id}/details/{detail_id}`. */
export type ActivityDetailText = { id: string; kind: 'diff' | 'reasoning'; file_path: string | null; text: string; truncated: boolean };

export type RunActivity = {
  task_id: string; run_id: string; instance_id: string;
  turn_state: TurnState | null; latest_activity: ActivitySummary | null; active_since_ms: number | null;
  /** Activity of this Run's latest turn only, including executor prose omitted from the main transcript. */
  last_activity_at_ms?: number | null;
};

/** A delivery-only projection for an already displayed message; it does not replace the message body or rev. */
export type MessageDeliveryUpdate = {
  id: string; target_run: string | null; recipient: string | null;
  effective_pending: boolean; retirement: MessageRetirement | null; delivery_view_rev: Decimal;
  current_delivery?: import('../types').CurrentInputView;
};

export type FeedResponse = {
  rev: Decimal; more: boolean;
  messages: FeedMessage[]; activities: ActivitySummary[]; turns: TurnView[]; runs: RunActivity[];
  delivery_updates?: MessageDeliveryUpdate[];
  /** Window and `before` responses only: earliest `order` of the window (the next `before`), or `null` at the start. */
  history_before?: Decimal | null;
};
