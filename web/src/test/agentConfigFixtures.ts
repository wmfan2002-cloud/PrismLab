import { vi } from 'vitest';
import type {
  AgentEntry, AppliedView, Catalog, ChannelView, ChannelWrite, CheckRequest, CheckView, ConfigRuntime, Detections, DiscoveryItem, FieldDiff, NativeAction,
  NativePreview, Operation, Preset, RestartSummary, ScanView,
} from '../settings/types';
import { json } from './fixtures';

export const MASK = '••••••••';
export const SECRET = 'sk-synthetic-qa-0000';

const evidence = [{ kind: 'help', version: '1.0.0', date: '2026-10-21', ref: 'fixture' }];
const known = { status: 'supported' as const, verified: false, evidence };
const unknown = { status: 'unknown' as const, verified: false, evidence: [] };
const capabilities = (value: typeof known | typeof unknown) => Object.fromEntries(['coordinator', 'worker', 'exact_resume', 'structured_events', 'pre_execution_approval', 'disable_all_tools', 'model_override', 'lab_tool_injection'].map(name => [name, value]));

export function agent(overrides: Partial<AgentEntry> = {}): AgentEntry {
  return {
    id: 'claude', display_name: 'Claude Code', executable_names: ['claude'], config_writer: 'claude', integration_status: 'integrated', automatic_only: false,
    capabilities: capabilities(known), config_paths: [{ platform: 'any', alternatives: ['{env:CLAUDE_CONFIG_DIR}', '{home}/.claude'] }],
    install_guides: [
      { platform: 'windows', shell: 'powershell', method: '官方 PowerShell 安装器', command: 'irm https://claude.ai/install.ps1 | iex', prerequisites: ['Windows 10 1809+'], administrator: 'not_required', executes_remote_script: true, source_url: 'https://code.claude.com/docs/en/setup', checked_at: '2026-10-21', status: 'verified' },
      { platform: 'windows', shell: 'cmd', method: '官方 Windows CMD 安装器', command: 'curl -fsSL https://claude.ai/install.cmd -o install.cmd && install.cmd && del install.cmd', prerequisites: [], administrator: 'unknown', executes_remote_script: true, source_url: 'https://code.claude.com/docs/en/setup', checked_at: '2026-10-21', status: 'verified' },
      { platform: 'linux', shell: 'posix_sh', method: '官方脚本', command: 'curl -fsSL https://claude.ai/install.sh | bash', prerequisites: ['curl'], administrator: 'not_required', executes_remote_script: true, source_url: 'https://code.claude.com/docs/en/setup', checked_at: '2026-10-21', status: 'verified' },
      { platform: 'macos', shell: 'posix_sh', method: '尚未核实的方式', command: null, prerequisites: [], administrator: 'required', executes_remote_script: false, source_url: 'https://code.claude.com/docs/en/setup', checked_at: '2026-10-21', status: 'unverified' },
    ],
    ...overrides,
  };
}

export function catalog(): Catalog {
  return {
    schema_version: 1, diagnostics: [],
    agents: [
      agent(),
      agent({ id: 'codex', display_name: 'Codex CLI', executable_names: ['codex'], config_writer: 'codex', install_guides: [{ platform: 'windows', shell: 'powershell', method: 'npm', command: 'npm.cmd install -g @openai/codex', prerequisites: ['Node.js'], administrator: 'not_required', executes_remote_script: false, source_url: 'https://developers.openai.com/codex', checked_at: '2026-10-21', status: 'verified' }] }),
      agent({ id: 'gemini', display_name: 'Gemini CLI', executable_names: ['gemini'], config_writer: 'none', integration_status: 'driver_pending', automatic_only: true, install_guides: [], notices: [{ code: 'gemini_note', message: '迁移说明（合成）。' }] }),
      agent({ id: 'my-agent', display_name: '合成自定义 Agent', executable_names: ['synthetic-agent'], config_writer: 'none', integration_status: 'not_integrated', automatic_only: true, capabilities: capabilities(unknown), install_guides: [] }),
    ],
  };
}

export const presets: Preset[] = [
  { id: 'anthropic', name: 'Anthropic', protocol: 'anthropic-messages', base_url: 'https://api.anthropic.com', auth: 'x-api-key' },
  { id: 'openai-responses', name: 'OpenAI Responses', protocol: 'openai-responses', base_url: 'https://api.openai.com/v1', auth: 'bearer' },
];

export function channel(overrides: Partial<ChannelView> = {}): ChannelView {
  return {
    id: 'channel-a', version: '1', name: '合成 Anthropic', preset_id: null, provider_label: '合成提供方', protocol: 'anthropic-messages', base_url: 'https://synthetic.example/anthropic',
    auth: 'x-api-key', key_mask: MASK, models: [{ id: 'synthetic-model', label: null, origin: 'manual', observed_at: null }], default_model: 'synthetic-model', ...overrides,
  };
}

export function applied(runtime: ConfigRuntime, overrides: Partial<AppliedView> = {}): AppliedView {
  return { runtime, version: '0', target_path: runtime === 'claude' ? 'C:\\qa\\home\\.claude\\settings.json' : 'C:\\qa\\home\\.codex\\config.toml', status: 'unmanaged', channel_id: null, channel_version: null, pending_write: false, released_channel_id: null, ...overrides };
}

/** The non-sensitive per-instance effect a confirmed write reports (WEB_CONTRACTS, agent-config apply/restore). */
export function restartSummary(overrides: Partial<RestartSummary> = {}): RestartSummary {
  const project = { project_id: 'project-1', project_name: '研究项目' };
  return {
    affected: [{ ...project, instance_id: 'coordinator', instance_label: 'Claude 主控', effect: 'restart_required' }, { ...project, instance_id: 'idle', instance_label: 'Claude 备用', effect: 'next_start' }],
    unaffected: [{ ...project, instance_id: 'isolated', instance_label: 'Claude 私有登录' }], unavailable_projects: [],
    terminal_hint: '本机配置也影响普通终端；请自行结束并重新打开相应 Agent。已运行进程是否重读配置尚待验证。', ...overrides,
  };
}

export function discovery(overrides: Partial<DiscoveryItem> = {}): DiscoveryItem {
  return { agent_id: 'claude', status: 'executable_found', executables: [{ discovered_path: 'C:\\qa\\bin\\claude.exe', executable: 'C:\\qa\\bin\\claude.exe', node_executable: null, package_name: '@anthropic-ai/claude-code', package_version: '2.1.296' }], traces: [], diagnostics: [], versions: [], ...overrides };
}

/** A one-shot answer. A function may first let the real route commit (`forward()`) and then lose the response. */
type Override = Response | 'network' | ((body: any, forward: () => Response) => Response | 'network');
export type Request = { path: string; method: string; body: unknown };
export function errorResponse(code: string, status: number, reason?: string) { return json({ error: { code, message: `服务错误：${code}`, ...(reason ? { reason } : {}) } }, status); }

/**
 * Stateful synthetic /api/v1/agent-config: channel CAS and key masking, native preview/apply/restore/release with a
 * drift switch, scans and checks that stay `sending` until read, and per-route one-shot failures.
 */
export function agentConfigBackend() {
  const state = {
    readiness: 'ready' as 'ready' | 'starting' | 'unavailable' | 'not_configured', reason: 'acl_unavailable', startingReads: 0,
    catalog: catalog(), presets, channels: [channel()] as ChannelView[], keys: { 'channel-a': SECRET } as Record<string, string>,
    applied: { claude: applied('claude'), codex: applied('codex') } as Record<ConfigRuntime, AppliedView>,
    detections: { state: 'not_scanned', items: [] } as Detections, drift: { claude: false, codex: false } as Record<ConfigRuntime, boolean>,
    previews: new Map<string, NativePreview>(), checkPreviews: new Map<string, CheckRequest>(), operations: new Map<string, Operation>(),
    checks: new Map<string, CheckView>(), checkOutcome: (view: CheckView): CheckView => ({ ...view, state: 'succeeded', elapsed_ms: 12 }),
    scanResult: [discovery(), discovery({ agent_id: 'codex', status: 'not_found', executables: [] }), discovery({ agent_id: 'gemini', status: 'traces_only', executables: [], traces: ['C:\\qa\\home\\.gemini'] })] as DiscoveryItem[],
    overrides: new Map<string, Override[]>(), requests: [] as Request[], counter: 0,
    /** Returned with an apply/restore response that changed fields; `/operations` keeps the host receipt without it. */
    restart: restartSummary() as RestartSummary | null,
    executablePickerSupported: true,
  };
  const id = (prefix: string) => `${prefix}-${++state.counter}`;
  function fail(route: string, ...responses: Override[]) { state.overrides.set(route, [...(state.overrides.get(route) ?? []), ...responses]); }
  function diff(runtime: ConfigRuntime, action: NativeAction): FieldDiff[] {
    if (action.action !== 'apply') return [{ path: runtime === 'claude' ? 'env.ANTHROPIC_BASE_URL' : 'model_providers.prismlab.base_url', change: 'remove', before: { kind: 'value', value: 'https://synthetic.example/anthropic' }, after: { kind: 'absent' } }];
    const target = state.channels.find(item => item.id === action.channel_id)!;
    return runtime === 'claude' ? [
      { path: 'env.ANTHROPIC_BASE_URL', change: 'add', before: { kind: 'absent' }, after: { kind: 'value', value: target.base_url } },
      { path: 'env.ANTHROPIC_API_KEY', change: 'add', before: { kind: 'absent' }, after: { kind: 'masked' } },
      { path: 'model', change: 'change', before: { kind: 'value', value: 'old-model' }, after: { kind: 'value', value: target.default_model } },
      { path: 'env.CLAUDE_CODE_USE_BEDROCK', change: 'remove', before: { kind: 'value', value: true }, after: { kind: 'absent' } },
    ] : [{ path: 'model_provider', change: 'add', before: { kind: 'absent' }, after: { kind: 'value', value: 'prismlab' } }];
  }
  function route(path: string, method: string, body: any): Response {
    if (path === '/catalog') return json(state.catalog);
    if (path === '/presets') return json({ items: state.presets });
    if (path === '/channels') return json({ items: state.channels });
    let match = path.match(/^\/channels\/([^/]+)$/);
    if (match && method === 'PUT') {
      const write = body as ChannelWrite; const channelId = decodeURIComponent(match[1]); const existing = state.channels.find(item => item.id === channelId);
      const replay = state.operations.get(write.command_id); if (replay) return json(replay.receipt);
      if ((existing?.version ?? '0') !== write.expected_version) return errorResponse('version_conflict', 409);
      if (write.key.op === 'set') state.keys[channelId] = write.key.value; else if (write.key.op === 'clear') delete state.keys[channelId];
      const view: ChannelView = { id: channelId, version: String(Number(write.expected_version) + 1), name: write.name, preset_id: write.preset_id, provider_label: write.provider_label, protocol: write.protocol, base_url: write.base_url, auth: write.auth, key_mask: state.keys[channelId] ? MASK : null, models: write.models, default_model: write.default_model };
      state.channels = existing ? state.channels.map(item => item.id === channelId ? view : item) : [...state.channels, view];
      const receipt = { command_id: write.command_id, channel: view }; state.operations.set(write.command_id, { kind: 'channel_write', receipt }); return json(receipt);
    }
    match = path.match(/^\/channels\/([^/]+)\/delete$/);
    if (match) {
      const channelId = decodeURIComponent(match[1]); const existing = state.channels.find(item => item.id === channelId);
      if (!existing) return errorResponse('not_found', 404);
      if (Object.values(state.applied).some(item => item.status === 'managed' && item.channel_id === channelId)) return errorResponse('active_channel', 409);
      state.channels = state.channels.filter(item => item.id !== channelId);
      const receipt = { command_id: body.command_id, channel_id: channelId, deleted_version: existing.version }; state.operations.set(body.command_id, { kind: 'channel_delete', receipt }); return json(receipt);
    }
    match = path.match(/^\/agents\/(claude|codex|opencode|pi|kimi|qwen)\/(applied|preview|apply|restore|release)$/);
    if (match) {
      const runtime = match[1] as ConfigRuntime; const record = state.applied[runtime];
      if (match[2] === 'applied') return json(record);
      if (match[2] === 'preview') {
        if (body.expected_version !== record.version) return errorResponse('version_conflict', 409);
        if (state.drift[runtime]) return errorResponse('config_drift', 409);
        if (body.action === 'restore' && record.status !== 'managed') return errorResponse('not_found', 404);
        const preview: NativePreview = { preview_id: id('preview'), runtime, target_path: record.target_path, expected_version: record.version, action: body.action === 'apply' ? { action: 'apply', channel_id: body.channel_id, channel_version: body.channel_version } : { action: 'restore' }, changes: diff(runtime, body), warnings: ['普通终端也使用此配置；已运行会话不会自动重启。'], valid_for_seconds: 120 };
        state.previews.set(preview.preview_id, preview); return json(preview);
      }
      if (match[2] === 'release') {
        if (!body.confirm_release) return errorResponse('confirmation_required', 403);
        state.applied[runtime] = { ...record, version: String(Number(record.version) + 1), status: 'released', channel_id: null, channel_version: null, released_channel_id: record.channel_id };
        const receipt = { command_id: body.command_id, runtime, applied_version: state.applied[runtime].version, status: 'released' as const, backup_id: null, change: null };
        state.operations.set(body.command_id, { kind: 'native_write', receipt }); return json(receipt);
      }
      const replay = state.operations.get(body.command_id); if (replay) return json({ ...replay.receipt, restart: state.restart });
      const preview = state.previews.get(body.preview_id); if (!preview) return errorResponse('preview_expired', 409);
      if (!body.confirm_native_write) return errorResponse('confirmation_required', 403);
      state.previews.delete(body.preview_id);
      const apply = preview.action.action === 'apply';
      state.applied[runtime] = { ...record, version: String(Number(record.version) + 1), status: apply ? 'managed' : 'restored', channel_id: apply ? (preview.action as { channel_id: string }).channel_id : null, channel_version: apply ? (preview.action as { channel_version: string }).channel_version : null, released_channel_id: null };
      const receipt = { command_id: body.command_id, runtime, applied_version: state.applied[runtime].version, status: state.applied[runtime].status, backup_id: 'backup-1', change: { runtime, target_path: record.target_path, applied_version: state.applied[runtime].version, changed_fields: preview.changes.map(item => item.path), target: { provider: null, model: null, base_host: 'synthetic.example', requires_native_resolution: false } } };
      state.operations.set(body.command_id, { kind: 'native_write', receipt }); return json({ ...receipt, restart: state.restart });
    }
    if (path === '/detections') return json(state.detections);
    if (path === '/executable-picker' && method === 'GET') return json({ supported: state.executablePickerSupported });
    if (path === '/detections/scan') {
      const view: ScanView = { operation_id: id('scan-op'), command_id: body.command_id, probe_versions: body.probe_versions, state: 'sending', result: null };
      state.operations.set(body.command_id, { kind: 'scan', receipt: { ...view, state: 'succeeded', result: { items: state.scanResult } } }); return json(view, 202);
    }
    if (path === '/checks/preview') {
      const request = { ...body, model: body.model ?? (body.kind === 'local_conditions' ? null : 'synthetic-model') } as CheckRequest; const previewId = id('check-preview'); state.checkPreviews.set(previewId, request);
      return json({ preview_id: previewId, request, protocol: 'anthropic-messages', base_host: 'synthetic.example', target_origin: 'https://synthetic.example', target_path: body.kind === 'models' ? '/anthropic/v1/models' : '/anthropic/v1/messages', requires_network: true, possible_charge: body.kind === 'minimal_request', valid_for_seconds: 120 });
    }
    if (path === '/checks') {
      if (body.request.kind !== 'local_conditions' && (!state.checkPreviews.has(body.preview_id) || !body.confirm_network)) return errorResponse('confirmation_required', 403);
      if (body.request.kind === 'minimal_request' && !body.confirm_possible_charge) return errorResponse('confirmation_required', 403);
      const view: CheckView = { check_id: id('check'), command_id: body.command_id, request: body.request, protocol: 'anthropic-messages', base_host: 'synthetic.example', model: body.request.model, state: 'sending', code: null, elapsed_ms: 0, models: [], local_conditions: [] };
      state.checks.set(view.check_id, view); state.operations.set(body.command_id, { kind: 'check', receipt: view }); return json(view, 202);
    }
    match = path.match(/^\/checks\/([^/]+)$/);
    if (match) {
      const view = state.checks.get(decodeURIComponent(match[1])); if (!view) return errorResponse('not_found', 404);
      const next = view.state === 'sending' ? state.checkOutcome(view) : view; state.checks.set(view.check_id, next); return json(next);
    }
    match = path.match(/^\/operations\/([^/]+)$/);
    if (match) { const operation = state.operations.get(decodeURIComponent(match[1])); return operation ? json(operation) : errorResponse('not_found', 404); }
    return errorResponse('not_found', 404);
  }
  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const full = String(input); const path = full.replace('/api/v1/agent-config', ''); const method = init?.method ?? 'GET';
    const body = init?.body ? JSON.parse(String(init.body)) : undefined; state.requests.push({ path, method, body });
    if (state.readiness === 'starting') { state.startingReads += 1; return errorResponse('agent_config_starting', 503); }
    if (state.readiness === 'unavailable') return errorResponse('agent_config_unavailable', 503, state.reason);
    if (state.readiness === 'not_configured') return errorResponse('agent_config_not_configured', 503);
    // An override key is "METHOD path", or "METHOD prefix/" for any path below it; each queued response answers once.
    const target = `${method} ${path}`;
    const queue = [...state.overrides.entries()].find(([key, items]) => items.length > 0 && (target === key || (key.endsWith('/') && target.startsWith(key))))?.[1];
    if (queue?.length) {
      const next = queue.shift()!; const response = typeof next === 'function' ? next(body, () => route(path, method, body)) : next;
      if (response === 'network') throw new TypeError('offline');
      return response;
    }
    return route(path, method, body);
  });
  return { state, transport, fail };
}
