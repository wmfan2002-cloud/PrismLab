import { ApiError, asApiError, readToken } from '../api';
import { resolveApiUrl } from '../runtimeConnection';
import type {
  BrowserActionLedgerEntry,
  BrowserAgentAction,
  BrowserAgentActionPhase,
  BrowserCandidate,
  BrowserControlMode,
  BrowserDiagnosticsResponse,
  BrowserDialog,
  BrowserFrame,
  BrowserHistoryAction,
  BrowserInputPayload,
  BrowserPickResult,
  BrowserRect,
  BrowserScreenshotResult,
  BrowserStatus,
  BrowserTabSummary,
  BrowserViewportConfig,
  BrowserViewportPreset,
} from './types';

export type DisplayUrlParts = {
  security: 'https' | 'local' | 'http' | 'other';
  host: string;
  path: string;
  full: string;
  canOpenExternal: boolean;
};

const LOCAL_HOST_RE = /^(localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\]|::1|192\.168\.\d+\.\d+|10\.\d+\.\d+\.\d+)(:\d+)?(\/|$|\?|#)/i;
const PORT_ONLY_RE = /^:\d+(\/.*)?$/;

/** Normalizes omnibox input: prefixes `http://` for local hosts and `https://` for remote domains. */
export function normalizeBrowserUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return '';
  if (/^[a-zA-Z][a-zA-Z\d+\-.]*:/.test(trimmed)) {
    return trimmed;
  }
  if (PORT_ONLY_RE.test(trimmed)) {
    return `http://localhost${trimmed}`;
  }
  if (LOCAL_HOST_RE.test(trimmed)) {
    return `http://${trimmed}`;
  }
  return `https://${trimmed}`;
}

/** Splits a URL into security classification, bold host, and muted path for the split omnibox. */
export function splitDisplayUrl(rawUrl: string): DisplayUrlParts {
  const full = rawUrl.trim();
  if (!full) {
    return { security: 'other', host: '', path: '', full: '', canOpenExternal: false };
  }
  try {
    const parsed = new URL(full);
    const protocol = parsed.protocol.toLowerCase();
    const isHttp = protocol === 'http:' || protocol === 'https:';
    const hostname = parsed.hostname.toLowerCase();
    const isLocal =
      hostname === 'localhost' ||
      hostname === '127.0.0.1' ||
      hostname === '::1' ||
      hostname === '[::1]' ||
      hostname === '0.0.0.0';
    const security: DisplayUrlParts['security'] = !isHttp
      ? 'other'
      : isLocal
        ? 'local'
        : protocol === 'https:'
          ? 'https'
          : 'http';
    const host = parsed.host || full;
    const rawPath = `${parsed.pathname}${parsed.search}${parsed.hash}`;
    const path = rawPath === '/' ? '' : rawPath;
    return { security, host, path, full, canOpenExternal: isHttp };
  } catch {
    return { security: 'other', host: full, path: '', full, canOpenExternal: false };
  }
}

/** Builds the conversation-scoped browser API root, falling back to project scope when no conversation is active. */
export function browserBasePath(projectId: string, conversationId?: string | null): string {
  const project = `/api/v1/projects/${encodeURIComponent(projectId)}`;
  if (conversationId && conversationId.trim().length > 0) {
    return `${project}/conversations/${encodeURIComponent(conversationId)}/browser`;
  }
  return `${project}/browser`;
}

export type BrowserMutationResponse = Partial<BrowserStatus> & {
  tab?: BrowserTabSummary;
  status?: BrowserStatus;
  ok?: boolean;
};

export type BrowserActionLedgerResponse = {
  actions: BrowserActionLedgerEntry[];
};

export type BrowserClearActionsResponse = {
  cleared: number;
};

function asViewportPreset(value: unknown): BrowserViewportPreset | undefined {
  if (value === 'desktop' || value === 'tablet' || value === 'mobile') return value;
  return undefined;
}

export function normalizeBrowserDialog(raw: unknown, fallbackTabId = ''): BrowserDialog | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  // Supports both `{ tab_id, dialog: { dialog_type, message, default_prompt } | null }` (routes.rs SSE)
  // and flat `{ tab_id, kind|dialog_type, message, default_prompt }`.
  if ('dialog' in obj) {
    const inner = obj.dialog;
    if (!inner || typeof inner !== 'object') return null;
    const innerObj = inner as Record<string, unknown>;
    return {
      tab_id: typeof obj.tab_id === 'string' ? obj.tab_id : fallbackTabId,
      kind:
        typeof innerObj.kind === 'string'
          ? innerObj.kind
          : typeof innerObj.dialog_type === 'string'
            ? innerObj.dialog_type
            : 'alert',
      message: typeof innerObj.message === 'string' ? innerObj.message : '',
      default_prompt: typeof innerObj.default_prompt === 'string' ? innerObj.default_prompt : null,
    };
  }
  const message = typeof obj.message === 'string' ? obj.message : null;
  const kind =
    typeof obj.kind === 'string'
      ? obj.kind
      : typeof obj.dialog_type === 'string'
        ? obj.dialog_type
        : null;
  if (message === null && kind === null) return null;
  return {
    tab_id: typeof obj.tab_id === 'string' ? obj.tab_id : fallbackTabId,
    kind: kind ?? 'alert',
    message: message ?? '',
    default_prompt: typeof obj.default_prompt === 'string' ? obj.default_prompt : null,
  };
}

export function normalizeTabSummary(raw: unknown): BrowserTabSummary | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  const id = typeof obj.id === 'string' ? obj.id : typeof obj.tab_id === 'string' ? obj.tab_id : null;
  if (!id) return null;
  const nestedViewport =
    obj.viewport && typeof obj.viewport === 'object' ? (obj.viewport as Record<string, unknown>) : null;
  return {
    id,
    title: typeof obj.title === 'string' ? obj.title : '',
    url: typeof obj.url === 'string' ? obj.url : '',
    loading: typeof obj.loading === 'boolean' ? obj.loading : undefined,
    can_go_back: typeof obj.can_go_back === 'boolean' ? obj.can_go_back : undefined,
    can_go_forward: typeof obj.can_go_forward === 'boolean' ? obj.can_go_forward : undefined,
    viewport_preset: asViewportPreset(obj.viewport_preset ?? nestedViewport?.preset),
    viewport_width:
      typeof obj.viewport_width === 'number'
        ? obj.viewport_width
        : typeof nestedViewport?.width === 'number'
          ? nestedViewport.width
          : undefined,
    viewport_height:
      typeof obj.viewport_height === 'number'
        ? obj.viewport_height
        : typeof nestedViewport?.height === 'number'
          ? nestedViewport.height
          : undefined,
    agent_active: typeof obj.agent_active === 'boolean' ? obj.agent_active : undefined,
    agent_label: typeof obj.agent_label === 'string' && obj.agent_label.trim() ? obj.agent_label : null,
    error_count: typeof obj.error_count === 'number' ? obj.error_count : undefined,
    console_count: typeof obj.console_count === 'number' ? obj.console_count : undefined,
    network_count: typeof obj.network_count === 'number' ? obj.network_count : undefined,
    console_seq: typeof obj.console_seq === 'number' ? obj.console_seq : undefined,
    network_seq: typeof obj.network_seq === 'number' ? obj.network_seq : undefined,
  };
}

export function normalizeBrowserStatus(raw: unknown): BrowserStatus | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  if (!Array.isArray(obj.tabs)) return null;
  if (typeof obj.running !== 'boolean' && typeof obj.available !== 'boolean') return null;

  const rawBrowsers = Array.isArray(obj.browsers)
    ? obj.browsers
    : Array.isArray(obj.available_browsers)
      ? obj.available_browsers
      : [];
  const browsers: BrowserCandidate[] = rawBrowsers
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === 'object'))
    .map(item => ({
      id: typeof item.id === 'string' ? item.id : 'browser',
      label: typeof item.label === 'string' ? item.label : 'Chromium',
      path: typeof item.path === 'string' ? item.path : '',
    }));

  const tabs = obj.tabs
    .map(normalizeTabSummary)
    .filter((tab): tab is BrowserTabSummary => tab !== null);

  const activeTabId = typeof obj.active_tab_id === 'string' ? obj.active_tab_id : null;

  let pendingDialog = normalizeBrowserDialog(obj.pending_dialog, activeTabId ?? '');
  if (!pendingDialog && activeTabId) {
    const rawActiveTab = obj.tabs.find(item => {
      if (!item || typeof item !== 'object') return false;
      const t = item as Record<string, unknown>;
      return t.id === activeTabId || t.tab_id === activeTabId;
    }) as Record<string, unknown> | undefined;
    if (rawActiveTab?.pending_dialog) {
      pendingDialog = normalizeBrowserDialog(rawActiveTab.pending_dialog, activeTabId);
    }
  }

  const lastAgentAction = normalizeAgentAction(obj.last_agent_action, activeTabId ?? '');

  return {
    available: typeof obj.available === 'boolean' ? obj.available : browsers.length > 0 || Boolean(obj.running),
    browsers,
    running: Boolean(obj.running),
    control_mode: obj.control_mode === 'human_takeover' ? 'human_takeover' : 'shared',
    active_tab_id: activeTabId,
    tabs,
    pending_dialog: pendingDialog,
    last_agent_action: lastAgentAction,
    allowed_origins: Array.isArray(obj.allowed_origins)
      ? obj.allowed_origins.filter((item): item is string => typeof item === 'string')
      : [],
  };
}

export function normalizeBrowserFrame(raw: unknown): BrowserFrame | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  const tabId = typeof obj.tab_id === 'string' ? obj.tab_id : null;
  const jpegBase64 =
    typeof obj.jpeg_base64 === 'string'
      ? obj.jpeg_base64
      : typeof obj.data_base64 === 'string'
        ? obj.data_base64
        : null;
  if (!tabId || !jpegBase64) return null;
  const width = typeof obj.width === 'number' ? obj.width : 0;
  const height = typeof obj.height === 'number' ? obj.height : 0;
  return {
    tab_id: tabId,
    seq: typeof obj.seq === 'number' ? obj.seq : 0,
    session_id:
      typeof obj.session_id === 'number' || typeof obj.session_id === 'string'
        ? obj.session_id
        : '',
    width,
    height,
    device_width: typeof obj.device_width === 'number' && obj.device_width > 0 ? obj.device_width : width,
    device_height: typeof obj.device_height === 'number' && obj.device_height > 0 ? obj.device_height : height,
    jpeg_base64: jpegBase64,
  };
}

export function normalizeBrowserRect(raw: unknown): BrowserRect | null {
  if (!raw || typeof raw !== 'object') return null;
  if (Array.isArray(raw)) {
    if (
      raw.length >= 4 &&
      typeof raw[0] === 'number' &&
      typeof raw[1] === 'number' &&
      typeof raw[2] === 'number' &&
      typeof raw[3] === 'number' &&
      Number.isFinite(raw[0]) &&
      Number.isFinite(raw[1]) &&
      Number.isFinite(raw[2]) &&
      Number.isFinite(raw[3])
    ) {
      return { x: raw[0], y: raw[1], width: raw[2], height: raw[3] };
    }
    return null;
  }
  const obj = raw as Record<string, unknown>;
  if (
    typeof obj.x === 'number' &&
    typeof obj.y === 'number' &&
    typeof obj.width === 'number' &&
    typeof obj.height === 'number' &&
    Number.isFinite(obj.x) &&
    Number.isFinite(obj.y) &&
    Number.isFinite(obj.width) &&
    Number.isFinite(obj.height)
  ) {
    return { x: obj.x, y: obj.y, width: obj.width, height: obj.height };
  }
  return null;
}

export function normalizeAgentAction(raw: unknown, fallbackTabId = ''): BrowserAgentAction | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  const tool = typeof obj.tool === 'string' ? obj.tool : null;
  const actorLabel =
    typeof obj.actor_label === 'string'
      ? obj.actor_label
      : typeof obj.actor === 'string'
        ? obj.actor
        : null;
  if (!tool && !actorLabel) return null;
  const rect = normalizeBrowserRect(obj.rect);
  const phase: BrowserAgentActionPhase =
    obj.phase === 'running'
      ? 'running'
      : obj.phase === 'error'
        ? 'error'
        : obj.phase === 'done'
          ? obj.ok === false
            ? 'error'
            : 'done'
          : obj.ok === false
            ? 'error'
            : 'done';
  const rawSummary = typeof obj.summary === 'string' ? obj.summary.trim() : '';
  const rawError = typeof obj.error === 'string' ? obj.error.trim() : '';
  return {
    tab_id: typeof obj.tab_id === 'string' ? obj.tab_id : fallbackTabId,
    actor_label: actorLabel ?? 'Agent',
    tool: tool ?? 'lab_browser',
    summary: rawSummary || rawError,
    rect,
    phase,
    timestamp_ms: typeof obj.timestamp_ms === 'number' ? obj.timestamp_ms : Date.now(),
  };
}

export function normalizeActionLedgerEntry(raw: unknown): BrowserActionLedgerEntry | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  const tool = typeof obj.tool === 'string' ? obj.tool : null;
  const actorLabel =
    typeof obj.actor_label === 'string' && obj.actor_label.trim()
      ? obj.actor_label.trim()
      : typeof obj.actor === 'string' && obj.actor.trim()
        ? obj.actor.trim()
        : null;
  if (!tool && !actorLabel) return null;
  const tabId = typeof obj.tab_id === 'string' ? obj.tab_id : '';
  const summary = typeof obj.summary === 'string' ? obj.summary.trim() : '';
  const resolvedTool = tool ?? 'lab_browser';
  const resolvedActor = actorLabel ?? 'Agent';
  const timestampMs = typeof obj.timestamp_ms === 'number' ? obj.timestamp_ms : Date.now();
  const updatedAtMs = typeof obj.updated_at_ms === 'number' ? obj.updated_at_ms : timestampMs;
  const phase: BrowserAgentActionPhase =
    obj.phase === 'running' ? 'running' : obj.phase === 'error' ? 'error' : 'done';
  const rect = normalizeBrowserRect(obj.rect);
  const id =
    typeof obj.id === 'string' && obj.id.length > 0
      ? obj.id
      : `${tabId}\u0000${timestampMs}\u0000${resolvedTool}\u0000${summary}`;
  return {
    id,
    tab_id: tabId,
    actor_label: resolvedActor,
    tool: resolvedTool,
    summary,
    phase,
    rect,
    timestamp_ms: timestampMs,
    updated_at_ms: updatedAtMs,
  };
}

function normalizePickResult(raw: unknown): BrowserPickResult {
  const obj = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  const rawRect = (obj.rect && typeof obj.rect === 'object' ? obj.rect : {}) as Record<string, unknown>;
  const computedStyles =
    obj.computed_styles && typeof obj.computed_styles === 'object' && !Array.isArray(obj.computed_styles)
      ? (obj.computed_styles as Record<string, string>)
      : null;
  return {
    selector: typeof obj.selector === 'string' ? obj.selector : '',
    tag: typeof obj.tag === 'string' ? obj.tag : 'div',
    text: typeof obj.text === 'string' ? obj.text : '',
    outer_html_excerpt:
      typeof obj.outer_html_excerpt === 'string'
        ? obj.outer_html_excerpt
        : typeof obj.outer_html === 'string'
          ? obj.outer_html
          : '',
    rect: {
      x: typeof rawRect.x === 'number' ? rawRect.x : 0,
      y: typeof rawRect.y === 'number' ? rawRect.y : 0,
      width: typeof rawRect.width === 'number' ? rawRect.width : 0,
      height: typeof rawRect.height === 'number' ? rawRect.height : 0,
    },
    computed_styles: computedStyles,
    screenshot_path:
      typeof obj.screenshot_path === 'string'
        ? obj.screenshot_path
        : typeof obj.saved_path === 'string'
          ? obj.saved_path
          : null,
    crop_base64: typeof obj.crop_base64 === 'string' && obj.crop_base64.length > 0 ? obj.crop_base64 : null,
  };
}

function normalizeScreenshotResult(raw: unknown): BrowserScreenshotResult {
  const obj = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  return {
    path:
      typeof obj.path === 'string'
        ? obj.path
        : typeof obj.saved_path === 'string'
          ? obj.saved_path
          : null,
    url: typeof obj.url === 'string' ? obj.url : '',
    title: typeof obj.title === 'string' ? obj.title : '',
    width: typeof obj.width === 'number' ? obj.width : 0,
    height: typeof obj.height === 'number' ? obj.height : 0,
    bytes: typeof obj.bytes === 'number' ? obj.bytes : 0,
  };
}

export function isBrowserStatusPayload(value: unknown): value is BrowserStatus {
  return normalizeBrowserStatus(value) !== null;
}

export function extractStatusFromMutation(payload: unknown): BrowserStatus | null {
  const direct = normalizeBrowserStatus(payload);
  if (direct) return direct;
  if (payload && typeof payload === 'object') {
    const wrapped = (payload as { status?: unknown }).status;
    return normalizeBrowserStatus(wrapped);
  }
  return null;
}

export function extractTabFromMutation(payload: unknown): BrowserTabSummary | null {
  if (!payload || typeof payload !== 'object') return null;
  const obj = payload as Record<string, unknown>;
  if (obj.tab) return normalizeTabSummary(obj.tab);
  return normalizeTabSummary(payload);
}

export class BrowserApi {
  readonly basePath: string;
  private readonly hasExplicitConversation: boolean;

  constructor(
    projectId: string,
    conversationId?: string | null,
    private readonly explicitToken?: string,
    private readonly transport: typeof fetch = (input, init) => globalThis.fetch(input, init),
    private readonly apiOrigin?: string,
  ) {
    this.hasExplicitConversation = Boolean(conversationId && conversationId.trim().length > 0);
    // Only fall back to project-root browser scope when conversationId is omitted/empty.
    this.basePath = browserBasePath(projectId, this.hasExplicitConversation ? conversationId : null);
  }

  private token(): string {
    return this.explicitToken !== undefined ? this.explicitToken : readToken();
  }

  private url(subpath: string): string {
    return resolveApiUrl(`${this.basePath}${subpath}`, this.apiOrigin);
  }

  private headers(withJsonBody: boolean, extra?: Record<string, string>): Record<string, string> {
    const token = this.token();
    return {
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
      ...(withJsonBody ? { 'Content-Type': 'application/json' } : {}),
      ...extra,
    };
  }

  private async request<T>(
    subpath: string,
    options: {
      method?: 'GET' | 'POST' | 'PUT' | 'DELETE';
      body?: unknown;
      signal?: AbortSignal;
      timeoutMs?: number;
    } = {},
  ): Promise<T> {
    const method = options.method ?? (options.body === undefined ? 'GET' : 'POST');
    const controller = new AbortController();
    const abort = () => controller.abort();
    const timeout = window.setTimeout(abort, options.timeoutMs ?? 15000);
    options.signal?.addEventListener('abort', abort, { once: true });
    if (options.signal?.aborted) controller.abort();
    const cleanup = () => {
      window.clearTimeout(timeout);
      options.signal?.removeEventListener('abort', abort);
    };

    let response: Response;
    try {
      response = await this.transport(this.url(subpath), {
        method,
        headers: this.headers(options.body !== undefined),
        cache: 'no-store',
        credentials: 'omit',
        signal: controller.signal,
        ...(options.body === undefined ? {} : { body: JSON.stringify(options.body) }),
      });
    } catch {
      cleanup();
      throw asApiError(null);
    }

    if (response.status === 204 || response.headers.get('content-length') === '0') {
      cleanup();
      if (!response.ok) {
        throw new ApiError('request_failed', '浏览器请求未成功，请稍后重试。', response.status);
      }
      return undefined as T;
    }

    let payload: unknown;
    try {
      const text = await response.text();
      payload = text ? JSON.parse(text) : undefined;
    } catch {
      cleanup();
      throw new ApiError(
        'invalid_response',
        '浏览器服务返回了无法读取的响应，请刷新状态后重试。',
        response.ok ? 0 : response.status,
      );
    } finally {
      cleanup();
    }

    if (!response.ok) {
      const error = (payload as { error?: { code?: string; message?: string } } | null)?.error;
      throw new ApiError(
        error?.code ?? 'browser_request_failed',
        error?.message ?? '浏览器操作未成功，请重试。',
        response.status,
      );
    }
    return payload as T;
  }

  async status(signal?: AbortSignal): Promise<BrowserStatus> {
    const raw = await this.request<unknown>('/status', { method: 'GET', signal });
    const normalized = normalizeBrowserStatus(raw);
    if (!normalized) {
      throw new ApiError('invalid_response', '浏览器状态响应格式不正确。', 0);
    }
    return normalized;
  }

  async stream(open: { signal: AbortSignal; lastEventId?: string | null }): Promise<ReadableStream<Uint8Array>> {
    const extra: Record<string, string> = { Accept: 'text/event-stream' };
    if (open.lastEventId) extra['Last-Event-ID'] = open.lastEventId;

    let response: Response;
    try {
      response = await this.transport(this.url('/stream'), {
        method: 'GET',
        headers: this.headers(false, extra),
        cache: 'no-store',
        credentials: 'omit',
        signal: open.signal,
      });
    } catch {
      throw asApiError(null);
    }

    if (!response.ok) {
      let payload: unknown = null;
      try {
        payload = await response.json();
      } catch {
        /* Keep HTTP status classification even if body is not JSON. */
      }
      const error = (payload as { error?: { code?: string; message?: string } } | null)?.error;
      throw new ApiError(
        error?.code ?? 'browser_stream_failed',
        error?.message ?? '浏览器实时画面连接未建立。',
        response.status,
      );
    }

    const contentType = response.headers.get('content-type') ?? '';
    if (!response.body || !contentType.toLowerCase().startsWith('text/event-stream')) {
      void response.body?.cancel().catch(() => undefined);
      throw new ApiError('invalid_response', '浏览器推送流响应格式不正确。', 0);
    }

    return response.body;
  }

  createTab(url?: string): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>('/tabs', {
      method: 'POST',
      body: url ? { url } : {},
      timeoutMs: 30000,
    });
  }

  selectTab(tabId: string): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>(`/tabs/${encodeURIComponent(tabId)}/select`, {
      method: 'POST',
      body: {},
    });
  }

  closeTab(tabId: string): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>(`/tabs/${encodeURIComponent(tabId)}`, {
      method: 'DELETE',
    });
  }

  navigate(tabId: string, url: string): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>('/navigate', {
      method: 'POST',
      body: { tab_id: tabId, url, new_tab: false },
      timeoutMs: 30000,
    });
  }

  history(tabId: string, action: BrowserHistoryAction): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>('/history', {
      method: 'POST',
      body: { tab_id: tabId, action },
      timeoutMs: 20000,
    });
  }

  setViewport(tabId: string, viewport: BrowserViewportConfig): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>('/viewport', {
      method: 'POST',
      body: {
        tab_id: tabId,
        preset: viewport.preset,
        width: viewport.width,
        height: viewport.height,
        dpr: viewport.device_scale_factor,
      },
    });
  }

  ackFrame(tabId: string, sessionId: number | string, signal?: AbortSignal): Promise<void> {
    return this.request<void>(`/tabs/${encodeURIComponent(tabId)}/frame-ack`, {
      method: 'POST',
      body: { session_id: sessionId },
      signal,
      timeoutMs: 6000,
    });
  }

  sendInput(tabId: string, input: BrowserInputPayload): Promise<void> {
    return this.request<void>('/input', {
      method: 'POST',
      body: { tab_id: tabId, ...input },
      timeoutMs: 8000,
    });
  }

  setControlMode(mode: BrowserControlMode): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>('/control', {
      method: 'POST',
      body: { control_mode: mode },
    });
  }

  respondDialog(tabId: string, body: { accept: boolean; prompt_text?: string }): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>('/dialog', {
      method: 'POST',
      body: { tab_id: tabId, ...body },
    });
  }

  async pickElement(
    tabId: string,
    x: number,
    y: number,
    options: { saveToAttachments?: boolean; label?: string } = {},
  ): Promise<BrowserPickResult> {
    const raw = await this.request<unknown>('/pick', {
      method: 'POST',
      body: {
        tab_id: tabId,
        x,
        y,
        save_to_attachments: options.saveToAttachments ?? true,
        ...(options.label ? { label: options.label } : {}),
      },
      timeoutMs: 15000,
    });
    return normalizePickResult(raw);
  }

  async screenshot(
    tabId: string,
    options: { full_page?: boolean; save_to_attachments?: boolean; label?: string } = {},
  ): Promise<BrowserScreenshotResult> {
    const raw = await this.request<unknown>('/screenshot', {
      method: 'POST',
      body: {
        tab_id: tabId,
        full_page: options.full_page ?? false,
        save_to_attachments: options.save_to_attachments ?? true,
        ...(options.label ? { label: options.label } : {}),
      },
      timeoutMs: 25000,
    });
    return normalizeScreenshotResult(raw);
  }

  diagnostics(
    tabId: string,
    options: { kind?: 'all' | 'console' | 'network'; clear?: boolean; limit?: number } = {},
    signal?: AbortSignal,
  ): Promise<BrowserDiagnosticsResponse> {
    const params = new URLSearchParams({ tab_id: tabId });
    if (options.kind) params.set('kind', options.kind);
    if (options.clear) params.set('clear', 'true');
    if (options.limit !== undefined) params.set('limit', String(options.limit));
    return this.request<BrowserDiagnosticsResponse>(`/diagnostics?${params.toString()}`, {
      method: 'GET',
      signal,
    });
  }

  async listActions(tabId?: string, signal?: AbortSignal): Promise<BrowserActionLedgerResponse> {
    const params = new URLSearchParams();
    if (tabId) params.set('tab_id', tabId);
    const suffix = params.size ? `?${params.toString()}` : '';
    const raw = await this.request<unknown>(`/actions${suffix}`, { method: 'GET', signal });
    const obj = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : null;
    const rawActions = Array.isArray(obj?.actions) ? obj.actions : [];
    const actions = rawActions
      .map(normalizeActionLedgerEntry)
      .filter((entry): entry is BrowserActionLedgerEntry => entry !== null);
    return { actions };
  }

  async clearActions(tabId?: string, signal?: AbortSignal): Promise<BrowserClearActionsResponse> {
    const params = new URLSearchParams();
    if (tabId) params.set('tab_id', tabId);
    const suffix = params.size ? `?${params.toString()}` : '';
    const raw = await this.request<unknown>(`/actions${suffix}`, { method: 'DELETE', signal });
    const obj = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : null;
    return { cleared: typeof obj?.cleared === 'number' ? obj.cleared : 0 };
  }

  listBrowserActions(tabId?: string, signal?: AbortSignal): Promise<BrowserActionLedgerResponse> {
    return this.listActions(tabId, signal);
  }

  clearBrowserActions(tabId?: string, signal?: AbortSignal): Promise<BrowserClearActionsResponse> {
    return this.clearActions(tabId, signal);
  }

  shutdown(): Promise<BrowserMutationResponse> {
    return this.request<BrowserMutationResponse>('/shutdown', {
      method: 'POST',
      body: {},
    });
  }
}
