import { RESOURCE_SECRET_MASK as MASK, type McpDefinition, type ResourceInput, type SecretUpdate } from './types';

export type SecretRow = { name: string; value: string };
export type McpDraft = { name: string; description: string; transport: 'stdio' | 'http'; command: string; url: string; arguments: string; env: SecretRow[]; headers: SecretRow[]; allowPrivateNetwork: boolean };
export type McpIssue = { field: 'json' | 'name' | 'command' | 'url' | 'args' | 'env' | 'headers'; message: string };
const SERVER_KEYS = new Set(['type', 'transport', 'command', 'url', 'args', 'env', 'headers', 'description', 'allow_private_network']);
const byteLength = (value: string) => new TextEncoder().encode(value).length;
const hasControl = (value: string) => /[\u0000-\u001f\u007f-\u009f]/.test(value);

function isStrictDecimalByte(part: string): boolean {
  return /^(?:0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255;
}

function isStrictDecimalIpv4(value: string): boolean {
  const parts = value.split('.');
  return parts.length === 4 && parts.every(isStrictDecimalByte);
}

function isValidIpv6(host: string): boolean {
  if (!host || !host.includes(':') || !/^[0-9A-Fa-f:.]+$/.test(host)) return false;
  const doubleColonParts = host.split('::');
  if (doubleColonParts.length > 2) return false;
  const hasCompression = doubleColonParts.length === 2;
  const left = doubleColonParts[0] === '' ? [] : doubleColonParts[0].split(':');
  const right = hasCompression && doubleColonParts[1] !== '' ? doubleColonParts[1].split(':') : [];
  if (left.some(part => !part) || right.some(part => !part)) return false;
  const groups = hasCompression ? [...left, ...right] : left;
  let hextets = 0;
  for (let index = 0; index < groups.length; index += 1) {
    const group = groups[index];
    if (group.includes('.')) {
      if (index !== groups.length - 1 || !isStrictDecimalIpv4(group)) return false;
      hextets += 2;
    } else {
      if (!/^[0-9A-Fa-f]{1,4}$/.test(group)) return false;
      hextets += 1;
    }
  }
  return hasCompression ? hextets < 8 : hextets === 8;
}

function isStrictLoopbackHost(host: string, bracketed: boolean): boolean {
  if (bracketed) return host === '::1';
  if (host.toLowerCase() === 'localhost') return true;
  return isStrictDecimalIpv4(host) && host.startsWith('127.');
}

function hasValidPercentEscapes(raw: string): boolean {
  const bytes = new TextEncoder().encode(raw);
  for (let offset = 0; offset < bytes.length; offset += 1) {
    if (bytes[offset] !== 0x25) continue;
    if (offset + 2 >= bytes.length) return false;
    const hex = String.fromCharCode(bytes[offset + 1], bytes[offset + 2]);
    if (!/^[0-9A-Fa-f]{2}$/.test(hex)) return false;
    const decoded = Number.parseInt(hex, 16);
    if (decoded <= 0x1f || decoded === 0x7f || decoded === 0x40 || decoded === 0x3f || decoded === 0x23 || decoded === 0x5c) {
      return false;
    }
    offset += 2;
  }
  return true;
}

/** Mirrors backend `validation::endpoint_host(url, true)` before `new URL` normalizes hosts. */
function validateEndpointUrl(raw: string): string | null {
  if (!raw || raw.trim() !== raw || byteLength(raw) > 2048 || hasControl(raw)) {
    return '请填写完整的 MCP 服务地址。';
  }
  if (/[\s@?#\\]/.test(raw)) {
    return '请使用不含认证信息、查询或片段的 HTTPS 地址；HTTP 仅支持本机回环地址。';
  }
  let isHttp = false;
  let rest = '';
  if (raw.startsWith('https://')) {
    rest = raw.slice('https://'.length);
  } else if (raw.startsWith('http://')) {
    isHttp = true;
    rest = raw.slice('http://'.length);
  } else {
    return '请使用不含认证信息、查询或片段的 HTTPS 地址；HTTP 仅支持本机回环地址。';
  }
  const slashIndex = rest.indexOf('/');
  const authority = slashIndex === -1 ? rest : rest.slice(0, slashIndex);
  if (!authority) return '请填写完整的 MCP 服务地址。';

  let host = '';
  let port: string | null = null;
  let bracketed = false;
  if (authority.startsWith('[')) {
    bracketed = true;
    const closeIndex = authority.indexOf(']', 1);
    if (closeIndex === -1) return '请填写完整的 MCP 服务地址。';
    host = authority.slice(1, closeIndex);
    if (!isValidIpv6(host)) return '请填写完整的 MCP 服务地址。';
    const suffix = authority.slice(closeIndex + 1);
    if (suffix !== '') {
      if (!suffix.startsWith(':')) return '请填写完整的 MCP 服务地址。';
      port = suffix.slice(1);
    }
  } else {
    const colonIndex = authority.indexOf(':');
    if (colonIndex === -1) {
      host = authority;
    } else {
      host = authority.slice(0, colonIndex);
      port = authority.slice(colonIndex + 1);
    }
    if (
      !host
      || !/^[\x00-\x7f]+$/.test(host)
      || host.length > 253
      || host.split('.').some(label => !label || label.length > 63 || label.startsWith('-') || label.endsWith('-') || !/^[A-Za-z0-9-]+$/.test(label))
    ) {
      return '请填写完整的 MCP 服务地址。';
    }
  }
  if (port !== null) {
    if (!/^\d+$/.test(port)) return '请填写完整的 MCP 服务地址。';
    const portNum = Number(port);
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
      return '请填写完整的 MCP 服务地址。';
    }
  }
  if (isHttp && !isStrictLoopbackHost(host, bracketed)) {
    return '请使用不含认证信息、查询或片段的 HTTPS 地址；HTTP 仅支持本机回环地址。';
  }
  if (!hasValidPercentEscapes(raw)) {
    return '请使用不含认证信息、查询或片段的 HTTPS 地址；HTTP 仅支持本机回环地址。';
  }
  try {
    const parsed = new URL(raw);
    if (!parsed.hostname) return '请填写完整的 MCP 服务地址。';
  } catch {
    return '请填写完整的 MCP 服务地址。';
  }
  return null;
}

export function mcpDraftOf(value?: McpDefinition): McpDraft {
  return { name: value?.name ?? '', description: value?.description ?? '', transport: value?.transport ?? 'stdio', command: value?.command ?? '', url: value?.url ?? '', arguments: value?.args.join('\n') ?? '', env: Object.entries(value?.env ?? {}).map(([name, value]) => ({ name, value })), headers: Object.entries(value?.headers ?? {}).map(([name, value]) => ({ name, value })), allowPrivateNetwork: Boolean(value?.allow_private_network) };
}

function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === 'object' && !Array.isArray(value); }
function rowsOf(value: unknown): SecretRow[] | null {
  if (value === undefined) return [];
  if (!record(value) || Object.values(value).some(item => typeof item !== 'string')) return null;
  return Object.entries(value).map(([name, value]) => ({ name, value: value as string }));
}

/** JSON.parse would silently overwrite duplicate keys; keep the source and explain the line instead. */
function duplicatePropertyLine(json: string): number | null {
  const stack: { object: boolean; keys: Set<string>; wantsKey: boolean }[] = [];
  const tokens = json.matchAll(/"(?:\\.|[^"\\])*"|[{}\[\]:,]|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null/g);
  for (const token of tokens) {
    const value = token[0]; const current = stack.at(-1);
    if (value === '{' || value === '[') { stack.push({ object: value === '{', keys: new Set(), wantsKey: value === '{' }); continue; }
    if (value === '}' || value === ']') { stack.pop(); continue; }
    if (value === ',' && current?.object) { current.wantsKey = true; continue; }
    if (current?.object && current.wantsKey && value.startsWith('"')) {
      const key = JSON.parse(value) as string;
      if (current.keys.has(key)) return json.slice(0, token.index).split('\n').length;
      current.keys.add(key); current.wantsKey = false;
    }
  }
  return null;
}

export function parseMcpJson(json: string): { draft: McpDraft | null; issue: McpIssue | null } {
  const bad = (message: string) => ({ draft: null, issue: { field: 'json' as const, message } });
  if (!json.trim()) return bad('请粘贴一个 MCP 配置。');
  let document: unknown;
  try { document = JSON.parse(json); }
  catch (error) {
    const position = error instanceof Error ? /position (\d+)/.exec(error.message) : null;
    const line = position ? json.slice(0, Number(position[1])).split('\n').length : null;
    return bad(`JSON 格式不正确${line ? `，请检查第 ${line} 行附近` : ''}。`);
  }
  const duplicate = duplicatePropertyLine(json); if (duplicate) return bad(`第 ${duplicate} 行存在重复字段，请为每个资源或配置字段保留一个值。`);
  if (!record(document)) return bad('配置应是包含 mcpServers 的 JSON 对象。');
  const servers = 'mcpServers' in document ? document.mcpServers : document;
  if ('mcpServers' in document && Object.keys(document).some(key => key !== 'mcpServers')) return bad('根对象仅支持 mcpServers；其他字段仍保留在 JSON 中，请先确认后移除。');
  if (!record(servers) || !Object.keys(servers).length) return bad('没有找到 MCP server，请至少填写一个有名称的配置。');
  if (Object.keys(servers).length !== 1) return bad('每次保存一个 MCP server。请保留本次要添加的一项。');
  const [name, config] = Object.entries(servers)[0];
  if (!record(config)) return bad('MCP server 的值应是配置对象。');
  if (Object.keys(config).some(key => !SERVER_KEYS.has(key))) return bad('配置含当前表单未支持的字段；已保留原 JSON，请核对后再保存。');
  if (config.command !== undefined && typeof config.command !== 'string' || config.url !== undefined && typeof config.url !== 'string' || config.description !== undefined && typeof config.description !== 'string') return bad('command、url 和 description 应为文字。');
  if (config.allow_private_network !== undefined && typeof config.allow_private_network !== 'boolean') return bad('allow_private_network 应为布尔值（true 或 false）。');
  if (config.args !== undefined && (!Array.isArray(config.args) || config.args.some(value => typeof value !== 'string'))) return bad('args 应为字符串数组。');
  if (Array.isArray(config.args) && config.args.some(value => hasControl(value))) return bad('每项参数不可包含换行或控制字符；原 JSON 已保留。');
  if (Array.isArray(config.args) && config.args.length === 1 && config.args[0] === '') return bad('单个空参数无法用每行一项的表单表达；原 JSON 已保留，请核对后调整。');
  const env = rowsOf(config.env); const headers = rowsOf(config.headers);
  if (!env || !headers) return bad('env 和 headers 应为名称与字符串值组成的对象。');
  const declared = config.transport ?? config.type;
  if (config.transport !== undefined && typeof config.transport !== 'string' || config.type !== undefined && typeof config.type !== 'string') return bad('transport 和 type 应为字符串。');
  if (config.transport !== undefined && config.type !== undefined && config.transport !== config.type) return bad('transport 与 type 不一致，请保留同一种传输方式。');
  if (declared !== undefined && !['stdio', 'http', 'sse', 'streamable-http'].includes(String(declared))) return bad('传输方式仅支持 stdio 或 HTTP。');
  const transport = declared === 'stdio' ? 'stdio' : declared || config.url ? 'http' : 'stdio';
  if (transport === 'stdio' && config.allow_private_network === true) return bad('本地程序（stdio）不支持开启 allow_private_network；请先改为 false 或移除该字段。');
  if (transport === 'stdio' && (config.url || headers.length) || transport === 'http' && (config.command || (Array.isArray(config.args) && config.args.length) || env.length)) return bad('stdio 与 HTTP 字段不能混用；原 JSON 已保留，请先核对。');
  return { draft: { name, description: String(config.description ?? ''), transport, command: String(config.command ?? ''), url: String(config.url ?? ''), arguments: ((config.args ?? []) as string[]).join('\n'), env, headers, allowPrivateNetwork: transport === 'http' && config.allow_private_network === true }, issue: null };
}

export function duplicateRows(rows: SecretRow[]) { return rows.some((row, index) => rows.slice(0, index).some(previous => previous.name === row.name)); }

/** Inactive transport fields remain an editor draft, never part of the saved definition. */
export function projectMcpTransport(draft: McpDraft): McpDraft {
  return draft.transport === 'stdio' ? { ...draft, url: '', headers: [], allowPrivateNetwork: false } : { ...draft, command: '', arguments: '', env: [] };
}

/** A JSON edit replaces only its active transport, retaining the other form's unsaved values. */
export function mergeMcpDraft(previous: McpDraft, incoming: McpDraft): McpDraft {
  const shared = { name: incoming.name, description: incoming.description, transport: incoming.transport };
  return incoming.transport === 'stdio'
    ? { ...previous, ...shared, command: incoming.command, arguments: incoming.arguments, env: incoming.env }
    : { ...previous, ...shared, url: incoming.url, headers: incoming.headers, allowPrivateNetwork: incoming.allowPrivateNetwork };
}

export function mcpDraftJson(draft: McpDraft): string {
  const config = draft.transport === 'stdio'
    ? { command: draft.command, args: draft.arguments === '' ? [] : draft.arguments.split('\n'), env: Object.fromEntries(draft.env.map(row => [row.name, row.value])) }
    : { url: draft.url, headers: Object.fromEntries(draft.headers.map(row => [row.name, row.value])), ...(draft.allowPrivateNetwork ? { allow_private_network: true } : {}) };
  return JSON.stringify({ mcpServers: { [draft.name]: { ...(draft.description ? { description: draft.description } : {}), ...config } } }, null, 2);
}

export function mcpInput(draft: McpDraft, previous?: McpDefinition, names: string[] = []): { input: Extract<ResourceInput, { kind: 'mcp' }> | null; issue: McpIssue | null } {
  const bad = (field: McpIssue['field'], message: string) => ({ input: null, issue: { field, message } });
  if (!draft.name.trim() || draft.name !== draft.name.trim() || byteLength(draft.name) > 240 || hasControl(draft.name)) return bad('name', '请填写资源名称，不要包含首尾空白或控制字符。');
  if (names.some(name => name.toLocaleLowerCase() === draft.name.toLocaleLowerCase())) return bad('name', '资源库已有同类型同名资源，请换一个名称。');
  if (byteLength(draft.description) > 2048 || hasControl(draft.description.replace(/[\n\r\t]/g, ''))) return bad('name', '用途说明过长或包含控制字符，请精简后保存。');
  if (draft.transport === 'stdio' && (!draft.command.trim() || draft.command.trim() !== draft.command || hasControl(draft.command) || byteLength(draft.command) > 1024)) return bad('command', '请填写可执行程序或其路径，不要包含首尾空白或控制字符；最多 1024 字节。');
  if (draft.transport === 'stdio' && draft.url || draft.transport === 'http' && (draft.command || draft.arguments || draft.env.length)) return bad('json', 'stdio 与 HTTP 字段不能混用，请保留所选传输方式的配置。');
  if (draft.transport === 'http') {
    const urlIssue = validateEndpointUrl(draft.url);
    if (urlIssue) return bad('url', urlIssue);
  }
  const args = draft.arguments === '' ? [] : draft.arguments.split('\n');
  const keepArgs = args.length > 0 && args.length === previous?.args.length && args.every(value => value === MASK);
  if (args.length > 64 || args.some(value => value !== MASK && (hasControl(value) || byteLength(value) > 8192))) return bad('args', '参数最多 64 项，每行一项，每项最多 8192 字节，不可包含控制字符。');
  if (!keepArgs && args.some(value => value === MASK)) return bad('args', '要修改已保存的参数，请填写完整参数，或清空全部参数；不能把掩码当作参数保存。');
  const maps: { env: Record<string, SecretUpdate>; headers: Record<string, SecretUpdate> } = { env: Object.create(null) as Record<string, SecretUpdate>, headers: Object.create(null) as Record<string, SecretUpdate> };
  for (const field of ['env', 'headers'] as const) {
    const rows = draft[field];
    if (rows.length > 64 || duplicateRows(rows)) return bad(field, '字段名称重复或数量超过 64 项，请逐项核对。');
    if (draft.transport === 'stdio' && field === 'headers' && rows.length) return bad('headers', 'stdio 配置不使用 HTTP 请求头。');
    for (const row of rows) {
      if (!/^[A-Za-z0-9_-]{1,128}$/.test(row.name)) return bad(field, '字段名称仅支持字母、数字、下划线和连字符。');
      if (hasControl(row.value) || byteLength(row.value) > 8192) return bad(field, '字段值不能包含换行或控制字符，且不能超过 8192 字节。');
      if (row.value === MASK) {
        if (!Object.hasOwn(previous?.[field] ?? {}, row.name)) return bad(field, '新字段不能使用已保存值的掩码，请填写实际值。');
        maps[field][row.name] = { op: 'keep' };
      } else maps[field][row.name] = { op: 'set', value: row.value };
    }
  }
  return { input: { kind: 'mcp', name: draft.name, description: draft.description, transport: draft.transport,
    command: draft.transport === 'stdio' ? draft.command : null, url: draft.transport === 'http' ? draft.url : null,
    args: keepArgs ? { op: 'keep' } : { op: 'set', value: args }, ...maps,
    allow_private_network: draft.transport === 'http' ? draft.allowPrivateNetwork : false }, issue: null };
}
