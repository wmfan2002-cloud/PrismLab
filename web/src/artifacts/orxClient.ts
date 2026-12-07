/**
 * Factual `::orx::` research experiment stream parser, bounded aggregator,
 * pure-SVG sparkline coordinate helper, and Research Artifact Inspector types.
 *
 * Matches the Rust domain contract in:
 * - `crates/prismlab-domain/src/experiment_metrics.rs`
 * - `crates/prismlab-collaboration/src/context_manifest.rs`
 */

export const MAX_ORX_LINE_BYTES = 4_096;
export const DEFAULT_MAX_SERIES = 64;
export const DEFAULT_MAX_POINTS_PER_SERIES = 512;
export const DEFAULT_MAX_ARTIFACTS = 128;

export interface OrxMetricEvent {
  type: 'metric';
  step: number | null;
  metrics: Record<string, number>;
}

export interface OrxProgressEvent {
  type: 'progress';
  done: number;
  total: number;
  unit: string | null;
  etaSec: number | null;
}

export interface OrxArtifactEvent {
  type: 'artifact';
  path: string;
  kind: string | null;
  label: string | null;
}

export interface OrxStatusEvent {
  type: 'status';
  phase: string;
  note: string | null;
}

export type OrxEvent =
  | OrxMetricEvent
  | OrxProgressEvent
  | OrxArtifactEvent
  | OrxStatusEvent;

export interface OrxMetricPoint {
  step: number | null;
  value: number;
  observedAtMs: number;
}

export interface OrxMetricSeries {
  name: string;
  points: OrxMetricPoint[];
  min: number;
  max: number;
  latest: number;
  droppedPoints: number;
}

export interface OrxProgressSnapshot {
  done: number;
  total: number;
  unit: string | null;
  reportedEtaSec: number | null;
  estimatedEtaSec: number | null;
  observedAtMs: number;
}

export interface OrxArtifactItem {
  path: string;
  kind: string | null;
  label: string | null;
  observedAtMs: number;
}

export interface OrxStatusSnapshot {
  phase: string;
  note: string | null;
  observedAtMs: number;
}

export interface OrxAggregatedStream {
  series: OrxMetricSeries[];
  progress: OrxProgressSnapshot | null;
  artifacts: OrxArtifactItem[];
  latestStatus: OrxStatusSnapshot | null;
  droppedSeries: number;
  parsedLineCount: number;
}

/** Snake-case wire shape serialized by Rust `ExperimentMetricStream`. */
export interface RustExperimentMetricStream {
  series: Record<
    string,
    {
      name: string;
      points: readonly { step: number | null; value: number; observed_at_ms: number }[];
      min: number;
      max: number;
      latest: number;
      dropped_points: number;
    }
  >;
  progress: {
    done: number;
    total: number;
    unit: string | null;
    reported_eta_sec: number | null;
    estimated_eta_sec: number | null;
    observed_at_ms: number;
  } | null;
  artifacts: readonly {
    path: string;
    kind: string | null;
    label: string | null;
    observed_at_ms: number;
  }[];
  latest_status: {
    phase: string;
    note: string | null;
    observed_at_ms: number;
  } | null;
  dropped_series: number;
}

export type OrxLogLineInput =
  | string
  | {
      line: string;
      observedAtMs?: number;
      observed_at_ms?: number;
    };

export interface AggregateOrxOptions {
  defaultObservedAtMs?: number;
  maxSeries?: number;
  maxPointsPerSeries?: number;
  maxArtifacts?: number;
}

/** Team member recorded in a frozen Run `ContextManifest`. */
export interface ContextManifestMember {
  instance_id: string;
  role: string;
  display_name?: string | null;
  model?: string | null;
  thinking?: string | null;
}

/** Material version delivered in a frozen Run `ContextManifest`. */
export interface ContextManifestMaterial {
  material_id: string;
  version: number;
  display_name: string;
  content_sha256: string;
  injected_bytes: number;
}

export type SkillDeliveryMode = 'full_injected' | 'on_demand_reference';

/** Skill provenance and exact delivery mode recorded in `ContextManifest`. */
export interface ContextManifestSkill {
  skill_id: string;
  version?: string | null;
  delivery_mode: SkillDeliveryMode;
  reference_path: string;
  core_sha256?: string | null;
  injected_bytes: number;
}

/** Approved MCP server metadata exposed to one Run (zero credentials). */
export interface ContextManifestMcpServer {
  server_id: string;
  display_name: string;
  tools: readonly string[];
  injected_bytes: number;
}

/**
 * Frontend view matching Rust `ContextManifest` (`crates/prismlab-collaboration/src/context_manifest.rs`).
 * Accepts either `members` or `team_members` so both API projections and raw serde payloads bind cleanly.
 */
export interface ContextManifestView {
  manifest_version?: number;
  run_id: string;
  task_id?: string;
  revision?: number;
  captured_at_ms?: number;
  coordinator_instance?: string | null;
  executor_instance?: string;
  digest_sha256?: string | null;
  members?: readonly ContextManifestMember[];
  team_members?: readonly ContextManifestMember[];
  materials: readonly ContextManifestMaterial[];
  skills: readonly ContextManifestSkill[];
  mcp_servers: readonly ContextManifestMcpServer[];
  total_injected_bytes: number;
  truncated?: boolean;
}

export type ArtifactReviewSeverity = 'blocker' | 'major' | 'minor' | 'note';

/** Structured independent review finding for one Run submission. */
export interface ArtifactReviewNote {
  id: string;
  severity: ArtifactReviewSeverity;
  summary: string;
  evidencePath?: string | null;
  evidenceLine?: number | null;
  evidenceEndLine?: number | null;
  evidenceExcerpt?: string | null;
  suggestion?: string | null;
  reviewerLabel: string;
  reviewedAtMs?: number | null;
}

/** Code artifact produced or modified by a Run. */
export interface ArtifactCodeItem {
  id?: string;
  path: string;
  language?: string | null;
  additions?: number | null;
  deletions?: number | null;
  snippet?: string | null;
  summary?: string | null;
}

/** One raw execution log entry (plain text or timestamped record). */
export type ArtifactLogLine =
  | string
  | {
      id?: string;
      text: string;
      observedAtMs?: number | null;
      stream?: 'stdout' | 'stderr' | 'system';
    };

/** Chronological Run/Task cross-agent message excerpt. */
export interface ArtifactMessageItem {
  id: string;
  senderLabel: string;
  receiverLabel: string;
  deliveryStatus: 'delivered' | 'queued' | 'failed' | 'reconcile' | 'writing' | string;
  timestampMs?: number | null;
  text: string;
  kindLabel?: string | null;
}

/** Factual execution environment metadata for one Run. */
export interface ArtifactEnvInfo {
  runtime?: string | null;
  model?: string | null;
  reasoningEffort?: string | null;
  workingDir?: string | null;
  runId?: string | null;
  sessionId?: string | null;
  startedAtMs?: number | null;
}

const IDENTIFIER_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
const TOKEN_RE = /^[A-Za-z0-9_.\-/]+$/;
const FINITE_DECIMAL_RE = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/;
const NON_NEGATIVE_INT_RE = /^\d+$/;
const DRIVE_PREFIX_RE = /^[A-Za-z]:/;

function utf8ByteLength(value: string): number {
  let bytes = 0;
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code < 0x80) {
      bytes += 1;
    } else if (code < 0x800) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < value.length) {
      const next = value.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
  }
  return bytes;
}

function isControlCharCode(code: number): boolean {
  return code <= 0x1f || (code >= 0x7f && code <= 0x9f);
}

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    if (isControlCharCode(value.charCodeAt(i))) return true;
  }
  return false;
}

function isWhitespaceChar(ch: string): boolean {
  return /\s/.test(ch);
}

function isIdentifier(value: string, maxChars: number): boolean {
  if (!value || value.length > maxChars) return false;
  return IDENTIFIER_RE.test(value);
}

function isToken(value: string): boolean {
  return value.length > 0 && TOKEN_RE.test(value);
}

function parseFiniteNumber(raw: string): number | null {
  if (!FINITE_DECIMAL_RE.test(raw)) return null;
  const parsed = Number(raw);
  return Number.isFinite(parsed) ? parsed : null;
}

function parseNonNegativeInt(raw: string): number | null {
  if (!NON_NEGATIVE_INT_RE.test(raw)) return null;
  const parsed = Number(raw);
  return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : null;
}

export function normalizeOrxRelativePath(value: string): string | null {
  if (!value || hasControlChars(value)) return null;
  const normalized = value.replace(/\\/g, '/');
  if (normalized.startsWith('/')) return null;

  const firstSlash = normalized.indexOf('/');
  const firstComponent = firstSlash === -1 ? normalized : normalized.slice(0, firstSlash);
  if (DRIVE_PREFIX_RE.test(firstComponent)) return null;

  const components: string[] = [];
  for (const component of normalized.split('/')) {
    if (component === '' || component === '.') continue;
    if (component === '..') return null;
    components.push(component);
  }
  return components.length > 0 ? components.join('/') : null;
}

function tokenizeAssignments(input: string): Array<[string, string]> | null {
  const chars = Array.from(input);
  let index = 0;
  const assignments: Array<[string, string]> = [];

  while (index < chars.length) {
    while (index < chars.length && isWhitespaceChar(chars[index]!)) {
      index += 1;
    }
    if (index === chars.length) break;

    const keyStart = index;
    while (index < chars.length && chars[index] !== '=' && !isWhitespaceChar(chars[index]!)) {
      index += 1;
    }
    if (chars[index] !== '=') return null;

    const key = chars.slice(keyStart, index).join('');
    if (!isIdentifier(key, 64)) return null;
    index += 1;

    let value = '';
    if (chars[index] === '"') {
      index += 1;
      let closed = false;
      while (index < chars.length) {
        const ch = chars[index]!;
        index += 1;
        if (ch === '"') {
          closed = true;
          break;
        }
        if (ch === '\\') {
          if (index >= chars.length) return null;
          const escaped = chars[index]!;
          index += 1;
          if (escaped === '"' || escaped === '\\') {
            value += escaped;
          } else {
            return null;
          }
        } else if (isControlCharCode(ch.charCodeAt(0))) {
          return null;
        } else {
          value += ch;
        }
      }
      if (!closed) return null;
      if (index < chars.length && !isWhitespaceChar(chars[index]!)) {
        return null;
      }
    } else {
      while (index < chars.length) {
        const ch = chars[index]!;
        if (isWhitespaceChar(ch)) break;
        if (ch === '"' || isControlCharCode(ch.charCodeAt(0))) {
          return null;
        }
        value += ch;
        index += 1;
      }
    }

    assignments.push([key, value]);
  }

  return assignments;
}

function parseMetricAssignments(assignments: Array<[string, string]>): OrxMetricEvent | null {
  let step: number | null = null;
  let sawStep = false;
  const entries = new Map<string, number>();

  for (const [key, rawValue] of assignments) {
    if (key === 'step') {
      if (sawStep) return null;
      sawStep = true;
      const parsedStep = parseNonNegativeInt(rawValue);
      if (parsedStep === null) return null;
      step = parsedStep;
      continue;
    }
    if (!isIdentifier(key, 64) || entries.has(key)) return null;
    const numeric = parseFiniteNumber(rawValue);
    if (numeric === null) return null;
    entries.set(key, numeric);
  }

  if (entries.size === 0) return null;

  const sortedMetrics: Record<string, number> = {};
  for (const key of Array.from(entries.keys()).sort()) {
    sortedMetrics[key] = entries.get(key)!;
  }
  return { type: 'metric', step, metrics: sortedMetrics };
}

function parseProgressAssignments(assignments: Array<[string, string]>): OrxProgressEvent | null {
  let done: number | null = null;
  let total: number | null = null;
  let unit: string | null = null;
  let etaSec: number | null = null;
  const seen = new Set<string>();

  for (const [key, value] of assignments) {
    if (seen.has(key)) return null;
    seen.add(key);

    switch (key) {
      case 'done': {
        const parsed = parseFiniteNumber(value);
        if (parsed === null || parsed < 0) return null;
        done = parsed;
        break;
      }
      case 'total': {
        const parsed = parseFiniteNumber(value);
        if (parsed === null || parsed <= 0) return null;
        total = parsed;
        break;
      }
      case 'unit': {
        if (!value) return null;
        unit = value;
        break;
      }
      case 'eta_sec': {
        const parsed = parseNonNegativeInt(value);
        if (parsed === null) return null;
        etaSec = parsed;
        break;
      }
      default:
        return null;
    }
  }

  if (done === null || total === null) return null;
  return { type: 'progress', done, total, unit, etaSec };
}

function parseArtifactAssignments(assignments: Array<[string, string]>): OrxArtifactEvent | null {
  let path: string | null = null;
  let kind: string | null = null;
  let label: string | null = null;
  const seen = new Set<string>();

  for (const [key, value] of assignments) {
    if (seen.has(key)) return null;
    seen.add(key);

    switch (key) {
      case 'path': {
        const normalized = normalizeOrxRelativePath(value);
        if (normalized === null) return null;
        path = normalized;
        break;
      }
      case 'kind': {
        if (!isToken(value)) return null;
        kind = value;
        break;
      }
      case 'label': {
        if (!value) return null;
        label = value;
        break;
      }
      default:
        return null;
    }
  }

  if (path === null) return null;
  return { type: 'artifact', path, kind, label };
}

function parseStatusAssignments(assignments: Array<[string, string]>): OrxStatusEvent | null {
  let phase: string | null = null;
  let note: string | null = null;
  const seen = new Set<string>();

  for (const [key, value] of assignments) {
    if (seen.has(key)) return null;
    seen.add(key);

    switch (key) {
      case 'phase': {
        if (!isToken(value)) return null;
        phase = value;
        break;
      }
      case 'note': {
        if (!value) return null;
        note = value;
        break;
      }
      default:
        return null;
    }
  }

  if (phase === null) return null;
  return { type: 'status', phase, note };
}

/**
 * Parse one structured `::orx::` log line (`metric`, `progress`, `artifact`, `status`).
 * Rejects oversized lines (> 4096 chars/bytes), non-finite numbers, malformed quoting,
 * duplicate/unknown fields, and unsafe artifact paths (`..`, absolute, drive letters).
 */
export function parseOrxLine(line: string): OrxEvent | null {
  if (line.length > MAX_ORX_LINE_BYTES || utf8ByteLength(line) > MAX_ORX_LINE_BYTES) {
    return null;
  }

  const trimmed = line.trim();
  if (!trimmed.startsWith('::orx::')) return null;

  const body = trimmed.slice('::orx::'.length).trimStart();
  if (!body) return null;

  let eventEnd = body.length;
  for (let i = 0; i < body.length; i += 1) {
    if (isWhitespaceChar(body[i]!)) {
      eventEnd = i;
      break;
    }
  }

  const eventName = body.slice(0, eventEnd);
  const fields = body.slice(eventEnd).trimStart();
  const assignments = tokenizeAssignments(fields);
  if (assignments === null) return null;

  switch (eventName) {
    case 'metric':
      return parseMetricAssignments(assignments);
    case 'progress':
      return parseProgressAssignments(assignments);
    case 'artifact':
      return parseArtifactAssignments(assignments);
    case 'status':
      return parseStatusAssignments(assignments);
    default:
      return null;
  }
}

interface ProgressObservation {
  done: number;
  observedAtMs: number;
}

function estimateFactualEtaSec(
  previous: ProgressObservation,
  done: number,
  total: number,
  observedAtMs: number,
): number | null {
  if (done <= previous.done || observedAtMs <= previous.observedAtMs || done >= total) {
    return null;
  }

  const deltaDone = done - previous.done;
  const deltaMs = observedAtMs - previous.observedAtMs;
  const seconds = ((total - done) / deltaDone) * (deltaMs / 1_000);
  if (!Number.isFinite(seconds) || seconds < 0) return null;
  return Math.ceil(seconds);
}

/**
 * Aggregate a sequence of raw or timestamped log lines into a bounded, factual `OrxAggregatedStream`.
 * `estimatedEtaSec` is computed ONLY when >= 2 observations have strictly increasing `done` and
 * `observedAtMs` with `done < total` (and `0` when `done >= total`); missing timestamps never invent ETA.
 */
export function aggregateOrxLines(
  lines: readonly OrxLogLineInput[],
  options: AggregateOrxOptions = {},
): OrxAggregatedStream {
  const defaultObservedAtMs = options.defaultObservedAtMs ?? 0;
  const maxSeries = options.maxSeries ?? DEFAULT_MAX_SERIES;
  const maxPointsPerSeries = options.maxPointsPerSeries ?? DEFAULT_MAX_POINTS_PER_SERIES;
  const maxArtifacts = options.maxArtifacts ?? DEFAULT_MAX_ARTIFACTS;

  const seriesMap = new Map<string, OrxMetricSeries>();
  let progress: OrxProgressSnapshot | null = null;
  let previousProgress: ProgressObservation | null = null;
  const artifacts: OrxArtifactItem[] = [];
  let latestStatus: OrxStatusSnapshot | null = null;
  let droppedSeries = 0;
  let parsedLineCount = 0;

  for (const entry of lines) {
    const rawLine = typeof entry === 'string' ? entry : entry.line;
    const rawTimestamp =
      typeof entry === 'string'
        ? defaultObservedAtMs
        : entry.observedAtMs ?? entry.observed_at_ms ?? defaultObservedAtMs;
    const observedAtMs =
      typeof rawTimestamp === 'number' && Number.isFinite(rawTimestamp) && rawTimestamp >= 0
        ? rawTimestamp
        : defaultObservedAtMs;

    const event = parseOrxLine(rawLine);
    if (!event) continue;
    parsedLineCount += 1;

    switch (event.type) {
      case 'metric': {
        for (const [name, value] of Object.entries(event.metrics)) {
          let series = seriesMap.get(name);
          if (!series) {
            if (seriesMap.size >= maxSeries) {
              droppedSeries += 1;
              continue;
            }
            series = {
              name,
              points: [],
              min: value,
              max: value,
              latest: value,
              droppedPoints: 0,
            };
            seriesMap.set(name, series);
          }
          if (series.points.length >= maxPointsPerSeries) {
            series.points.shift();
            series.droppedPoints += 1;
          }
          series.points.push({
            step: event.step,
            value,
            observedAtMs,
          });
          series.min = Math.min(series.min, value);
          series.max = Math.max(series.max, value);
          series.latest = value;
        }
        break;
      }
      case 'progress': {
        const estimatedEtaSec =
          event.done >= event.total
            ? 0
            : previousProgress
              ? estimateFactualEtaSec(previousProgress, event.done, event.total, observedAtMs)
              : null;

        previousProgress = { done: event.done, observedAtMs };
        progress = {
          done: event.done,
          total: event.total,
          unit: event.unit,
          reportedEtaSec: event.etaSec,
          estimatedEtaSec,
          observedAtMs,
        };
        break;
      }
      case 'artifact': {
        const item: OrxArtifactItem = {
          path: event.path,
          kind: event.kind,
          label: event.label,
          observedAtMs,
        };
        const existingIndex = artifacts.findIndex(existing => existing.path === item.path);
        if (existingIndex >= 0) {
          artifacts[existingIndex] = item;
        } else {
          if (artifacts.length >= maxArtifacts) {
            artifacts.shift();
          }
          artifacts.push(item);
        }
        break;
      }
      case 'status': {
        latestStatus = {
          phase: event.phase,
          note: event.note,
          observedAtMs,
        };
        break;
      }
    }
  }

  const series = Array.from(seriesMap.values()).sort((a, b) => a.name.localeCompare(b.name));
  return {
    series,
    progress,
    artifacts,
    latestStatus,
    droppedSeries,
    parsedLineCount,
  };
}

export function isOrxAggregatedStream(
  value: OrxAggregatedStream | RustExperimentMetricStream,
): value is OrxAggregatedStream {
  return Array.isArray(value.series);
}

/** Normalize either a frontend `OrxAggregatedStream` or Rust `ExperimentMetricStream` payload. */
export function normalizeOrxStream(
  input: OrxAggregatedStream | RustExperimentMetricStream | null | undefined,
): OrxAggregatedStream {
  if (!input) {
    return {
      series: [],
      progress: null,
      artifacts: [],
      latestStatus: null,
      droppedSeries: 0,
      parsedLineCount: 0,
    };
  }
  if (isOrxAggregatedStream(input)) return input;

  const series: OrxMetricSeries[] = Object.values(input.series)
    .map(item => ({
      name: item.name,
      points: item.points
        .filter(point => Number.isFinite(point.value))
        .map(point => ({
          step: point.step,
          value: point.value,
          observedAtMs: point.observed_at_ms,
        })),
      min: item.min,
      max: item.max,
      latest: item.latest,
      droppedPoints: item.dropped_points,
    }))
    .sort((a, b) => a.name.localeCompare(b.name));

  const progress: OrxProgressSnapshot | null = input.progress
    ? {
        done: input.progress.done,
        total: input.progress.total,
        unit: input.progress.unit,
        reportedEtaSec: input.progress.reported_eta_sec,
        estimatedEtaSec: input.progress.estimated_eta_sec,
        observedAtMs: input.progress.observed_at_ms,
      }
    : null;

  const artifacts: OrxArtifactItem[] = input.artifacts.map(item => ({
    path: item.path,
    kind: item.kind,
    label: item.label,
    observedAtMs: item.observed_at_ms,
  }));

  const latestStatus: OrxStatusSnapshot | null = input.latest_status
    ? {
        phase: input.latest_status.phase,
        note: input.latest_status.note,
        observedAtMs: input.latest_status.observed_at_ms,
      }
    : null;

  return {
    series,
    progress,
    artifacts,
    latestStatus,
    droppedSeries: input.dropped_series,
    parsedLineCount:
      series.reduce((sum, item) => sum + item.points.length, 0) +
      (progress ? 1 : 0) +
      artifacts.length +
      (latestStatus ? 1 : 0),
  };
}

export function hasOrxSignals(stream: OrxAggregatedStream): boolean {
  return (
    stream.series.length > 0 ||
    stream.progress !== null ||
    stream.artifacts.length > 0 ||
    stream.latestStatus !== null
  );
}

/**
 * Compute pure SVG `<polyline points="...">` coordinates for a metric series.
 * Strict CSP: geometry lives solely in SVG attributes, zero inline CSS.
 */
export function buildSparklinePoints(
  points: readonly OrxMetricPoint[],
  width = 120,
  height = 28,
  pad = 2,
): string {
  const finite = points.filter(point => Number.isFinite(point.value));
  if (finite.length === 0) return '';

  const innerW = Math.max(1, width - pad * 2);
  const innerH = Math.max(1, height - pad * 2);
  const midY = (height / 2).toFixed(1);

  if (finite.length === 1) {
    return `${pad.toFixed(1)},${midY} ${(width - pad).toFixed(1)},${midY}`;
  }

  let min = finite[0]!.value;
  let max = finite[0]!.value;
  for (let i = 1; i < finite.length; i += 1) {
    const val = finite[i]!.value;
    if (val < min) min = val;
    if (val > max) max = val;
  }

  const span = max - min;
  const coords: string[] = [];
  const lastIndex = finite.length - 1;
  for (let i = 0; i < finite.length; i += 1) {
    const x = pad + (i / lastIndex) * innerW;
    const y = span === 0 ? height / 2 : pad + (1 - (finite[i]!.value - min) / span) * innerH;
    coords.push(`${x.toFixed(1)},${y.toFixed(1)}`);
  }
  return coords.join(' ');
}

export function formatDurationSec(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '—';
  const rounded = Math.round(seconds);
  if (rounded < 60) return `${rounded}s`;
  const mins = Math.floor(rounded / 60);
  const remSec = rounded % 60;
  if (mins < 60) {
    return remSec > 0 ? `${mins}m ${remSec}s` : `${mins}m`;
  }
  const hours = Math.floor(mins / 60);
  const remMin = mins % 60;
  return remMin > 0 ? `${hours}h ${remMin}m` : `${hours}h`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function shortSha256(digest: string | null | undefined, length = 12): string {
  if (!digest) return '—';
  const trimmed = digest.trim();
  if (!trimmed) return '—';
  return trimmed.length <= length ? trimmed : trimmed.slice(0, length);
}

export function formatMetricValue(value: number): string {
  if (!Number.isFinite(value)) return '—';
  if (Number.isInteger(value) && Math.abs(value) < 1e9) return String(value);
  const abs = Math.abs(value);
  if (abs > 0 && (abs < 1e-4 || abs >= 1e7)) {
    return value.toExponential(3);
  }
  return Number(value.toPrecision(5)).toString();
}
