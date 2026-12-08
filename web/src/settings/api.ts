import { ApiError, asApiError } from '../api';
import { resolveApiUrl } from '../runtimeConnection';
import type {
  AgentModelsView, AgentUpdateRunResult, AgentUpdatesView, AntigravityAuthMode, AntigravityOAuthView, AppliedView, Catalog, ChannelView, ChannelWrite, ChannelWriteReceipt, CheckPreview, CheckRequest, CheckView, CheckWrite, ConfigRuntime,
  ConfirmWrite, DeleteChannelReceipt, Detections, ExecutablePickerResult, NativeAction, NativePreview, NativeWriteReceipt, Operation, Preset, ReleaseWrite, RuntimeAuthReceipt, RuntimeAuthView, ScanView, TeamPreferences,
} from './types';

export type BrowserEnvironmentView = {
  detected: boolean;
  executable_name: string | null;
  executable_path: string | null;
  custom_path_override: boolean;
  allowed_origins_configured: boolean;
  tool_count: number;
};

/** An agent-config error. `reason` is the fixed, non-sensitive cause of `agent_config_unavailable`. */
export class AgentConfigError extends ApiError {
  constructor(code: string, message: string, status = 0, public readonly reason?: string) { super(code, message, status); this.name = 'AgentConfigError'; }
}

/** Every error a caller sees is either a server envelope (fixed text) or a fixed local message; request bodies — which
 * may hold a key being set — are never echoed into an error, log or URL. */
export function asConfigError(error: unknown): AgentConfigError {
  if (error instanceof AgentConfigError) return error;
  const base = asApiError(error); return new AgentConfigError(base.code, base.message, base.status);
}

/** True when the service reports that native executable picking is unavailable on this platform or build. */
export function isExecutablePickerUnsupportedError(error: AgentConfigError): boolean {
  if (error.code === 'executable_picker_busy' || error.code === 'service_stopping') return false;
  return (
    error.status === 404
    || error.status === 409
    || error.status === 501
    || error.code === 'executable_picker_unsupported'
    || error.code === 'unsupported'
    || error.code === 'not_supported'
  );
}

const READ_TIMEOUT = 12_000;
// A native write may wait for the ACL helper (up to 30 s on the server) before answering.
const WRITE_TIMEOUT = 45_000;
// In-app CLI package updates (npm/bun/uv/etc.) may take longer than a standard write.
const UPDATE_RUN_TIMEOUT = 180_000;
// The service guards its private files with a non-blocking lock and answers 503 `busy` on contention. A read is safe to
// repeat, so it is retried briefly; a write is never repeated here.
const BUSY_RETRIES = [150, 400, 800];

export class AgentConfigApi {
  // One request at a time per page: concurrent requests from the same page would only contend for that lock.
  private queue: Promise<unknown> = Promise.resolve();
  constructor(
    private readonly token: string,
    private readonly transport: typeof fetch = (input, init) => globalThis.fetch(input, init),
    private readonly apiOrigin?: string,
  ) {}

  private request<T>(path: string, body?: unknown, method = 'POST', timeout = READ_TIMEOUT): Promise<T> {
    const run = async () => {
      for (let attempt = 0; ; attempt += 1) {
        try { return await this.send<T>(path, body, method, timeout); }
        catch (error) {
          if (body !== undefined || attempt >= BUSY_RETRIES.length || !(error instanceof AgentConfigError) || error.code !== 'busy') throw error;
          await new Promise(resolve => window.setTimeout(resolve, BUSY_RETRIES[attempt]));
        }
      }
    };
    const result = this.queue.then(run, run); this.queue = result.catch(() => undefined); return result;
  }

  private async send<T>(path: string, body: unknown, method: string, timeout: number): Promise<T> {
    const controller = new AbortController(); const timer = window.setTimeout(() => controller.abort(), timeout);
    let response: Response;
    const fullPath = path.startsWith('/api/') ? path : `/api/v1/agent-config${path}`;
    try {
      response = await this.transport(resolveApiUrl(fullPath, this.apiOrigin), {
        method: body === undefined ? 'GET' : method,
        headers: { Authorization: `Bearer ${this.token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
        cache: 'no-store', credentials: 'omit', signal: controller.signal,
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
    } catch { window.clearTimeout(timer); throw asConfigError(null); }
    if (response.status === 413) {
      window.clearTimeout(timer);
      throw new AgentConfigError('payload_too_large', '请求内容过大，请精简模型数量或配置项后重试。', 413);
    }
    let payload: unknown;
    try { payload = await response.json(); }
    catch { throw new AgentConfigError('invalid_response', '本地服务返回了无法读取的响应，请刷新后核对。', response.ok ? 0 : response.status); }
    finally { window.clearTimeout(timer); }
    if (!response.ok) {
      const error = (payload as { error?: { code?: unknown; message?: unknown; reason?: unknown } } | null)?.error;
      throw new AgentConfigError(text(error?.code) ?? 'request_failed', text(error?.message) ?? '请求未成功，请刷新状态后重试。', response.status, text(error?.reason));
    }
    return payload as T;
  }

  catalog() { return this.request<Catalog>('/catalog'); }
  presets() { return this.request<{ items: Preset[] }>('/presets'); }
  channels() { return this.request<{ items: ChannelView[] }>('/channels'); }
  putChannel(id: string, body: ChannelWrite) { return this.request<ChannelWriteReceipt>(`/channels/${segment(id)}`, body, 'PUT'); }
  deleteChannel(id: string, body: { command_id: string; expected_version: string }) { return this.request<DeleteChannelReceipt>(`/channels/${segment(id)}/delete`, body); }
  applied(runtime: ConfigRuntime) { return this.request<AppliedView>(`/agents/${segment(runtime)}/applied`); }
  agentModels(runtime: string) { return this.request<AgentModelsView>(`/agents/${segment(runtime)}/models`); }
  agentAuth(runtime: string) { return this.request<RuntimeAuthView>(`/agents/${segment(runtime)}/auth`); }
  putAgentAuth(runtime: string, body: { command_id: string; expected_version: string; mode: AntigravityAuthMode }) {
    return this.request<RuntimeAuthReceipt>(`/agents/${segment(runtime)}/auth`, body, 'PUT');
  }
  agentUpdates() { return this.request<AgentUpdatesView>('/updates'); }
  checkAgentUpdates(force = false) { return this.request<AgentUpdatesView>('/updates/check', { force }, 'POST', WRITE_TIMEOUT); }
  runAgentUpdate(agentId: string) { return this.request<AgentUpdateRunResult>('/updates/run', { agent_id: agentId }, 'POST', UPDATE_RUN_TIMEOUT); }
  executablePickerSupport() { return this.request<{ supported: boolean }>('/executable-picker'); }
  startExecutablePicker(body: { request_id: string }) { return this.request<ExecutablePickerResult>('/executable-picker', body, 'POST', READ_TIMEOUT); }
  executablePicker(requestId: string) { return this.request<ExecutablePickerResult>(`/executable-picker/${segment(requestId)}`); }
  antigravityOAuth() { return this.request<AntigravityOAuthView>('/agents/antigravity/oauth'); }
  startAntigravityOAuth() { return this.request<AntigravityOAuthView>('/agents/antigravity/oauth/start', {}, 'POST', WRITE_TIMEOUT); }
  submitAntigravityOAuthCode(flow_id: string, code: string) {
    return this.request<AntigravityOAuthView>('/agents/antigravity/oauth/code', { flow_id, code }, 'POST', WRITE_TIMEOUT);
  }
  cancelAntigravityOAuth(flow_id?: string) {
    return this.request<AntigravityOAuthView>('/agents/antigravity/oauth/cancel', flow_id ? { flow_id } : {});
  }
  openAntigravityOAuthBrowser(flow_id: string) {
    return this.request<{ opened: true }>('/agents/antigravity/oauth/open-browser', { flow_id });
  }
  nativeChannelDrafts(runtime: string) { return this.request<import('./types').NativeChannelDrafts>(`/agents/${segment(runtime)}/channel-drafts`); }
  preview(runtime: ConfigRuntime, body: NativeAction & { expected_version: string }) { return this.request<NativePreview>(`/agents/${segment(runtime)}/preview`, body); }
  apply(runtime: ConfigRuntime, body: ConfirmWrite) { return this.request<NativeWriteReceipt>(`/agents/${segment(runtime)}/apply`, body, 'POST', WRITE_TIMEOUT); }
  restore(runtime: ConfigRuntime, body: ConfirmWrite) { return this.request<NativeWriteReceipt>(`/agents/${segment(runtime)}/restore`, body, 'POST', WRITE_TIMEOUT); }
  rollback(runtime: ConfigRuntime, body: ConfirmWrite) { return this.request<NativeWriteReceipt>(`/agents/${segment(runtime)}/rollback`, body, 'POST', WRITE_TIMEOUT); }
  release(runtime: ConfigRuntime, body: ReleaseWrite) { return this.request<NativeWriteReceipt>(`/agents/${segment(runtime)}/release`, body); }
  detections() { return this.request<Detections>('/detections'); }
  scan(body: { command_id: string; probe_versions: boolean }) { return this.request<ScanView>('/detections/scan', body); }
  checkPreview(body: CheckRequest) { return this.request<CheckPreview>('/checks/preview', body); }
  runCheck(body: CheckWrite) { return this.request<CheckView>('/checks', body); }
  check(id: string) { return this.request<CheckView>(`/checks/${segment(id)}`); }
  operation(commandId: string) { return this.request<Operation>(`/operations/${segment(commandId)}`); }
  getTeamPreferences() { return this.request<TeamPreferences>('/team-preferences'); }
  saveTeamPreferences(body: TeamPreferences) { return this.request<TeamPreferences>('/team-preferences', body, 'PUT'); }
  browserEnvironment() { return this.request<BrowserEnvironmentView>('/api/v1/browser/environment'); }
}

function segment(value: string) { return encodeURIComponent(value); }
function text(value: unknown) { return typeof value === 'string' && value ? value : undefined; }
