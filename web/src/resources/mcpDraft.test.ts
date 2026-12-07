import { describe, expect, it } from 'vitest';
import { duplicateRows, mcpDraftJson, mcpDraftOf, mcpInput, mergeMcpDraft, parseMcpJson, projectMcpTransport, type McpDraft } from './mcpDraft';
import { RESOURCE_SECRET_MASK as MASK, type McpDefinition } from './types';

const saved: McpDefinition = { kind: 'mcp', name: 'papers', description: '论文检索', transport: 'stdio', command: 'node', url: null, args: [MASK, MASK], env: { API_KEY: MASK, REGION: MASK }, headers: {} };
const savedHttp: McpDefinition = { ...saved, transport: 'http', command: null, url: 'https://papers.example/mcp', args: [], env: {}, headers: { Authorization: MASK, 'X-Region': MASK } };
const stdio = (overrides: Partial<McpDraft> = {}): McpDraft => ({ ...mcpDraftOf(), name: 'papers', command: 'node', ...overrides });
const http = (overrides: Partial<McpDraft> = {}): McpDraft => ({ ...mcpDraftOf(), name: 'papers', transport: 'http', url: 'https://papers.example/mcp', ...overrides });
const serverJson = (config: unknown) => JSON.stringify({ mcpServers: { papers: config } });

describe('MCP JSON and form drafts', () => {
  it.each(['stdio', 'http'] as const)('projects only the selected %s fields without discarding the other draft', transport => {
    const original = stdio({ transport, arguments: 'local.js', env: [{ name: 'KEY', value: 'local-private' }], url: 'https://example.com/mcp', headers: [{ name: 'Authorization', value: 'remote-private' }], allowPrivateNetwork: true });
    const projected = projectMcpTransport(original);
    expect(projected).toMatchObject(transport === 'stdio' ? { url: '', headers: [], allowPrivateNetwork: false, command: 'node', arguments: 'local.js', env: original.env } : { command: '', arguments: '', env: [], url: original.url, headers: original.headers, allowPrivateNetwork: true });
    expect(mcpInput(projected).issue).toBeNull(); expect(original.env[0].value).toBe('local-private'); expect(original.headers[0].value).toBe('remote-private'); expect(original.allowPrivateNetwork).toBe(true);
  });

  it('merges JSON edits into one transport while preserving the other unsaved form', () => {
    const original = stdio({ arguments: 'local.js', env: [{ name: 'KEY', value: 'local-private' }] });
    const remote = mergeMcpDraft(original, http({ name: 'renamed', headers: [{ name: 'Authorization', value: 'remote-private' }], allowPrivateNetwork: true }));
    expect(remote).toMatchObject({ name: 'renamed', transport: 'http', command: 'node', arguments: 'local.js', env: original.env, headers: [{ name: 'Authorization', value: 'remote-private' }], allowPrivateNetwork: true });
    const local = mergeMcpDraft(remote, stdio({ description: '更新说明', command: 'python' }));
    expect(local).toMatchObject({ description: '更新说明', transport: 'stdio', command: 'python', arguments: '', env: [], url: remote.url, headers: remote.headers, allowPrivateNetwork: true });
  });
  it('starts with empty editable fields and converts saved masks without mutating the saved definition', () => {
    expect(mcpDraftOf()).toEqual({ name: '', description: '', transport: 'stdio', command: '', url: '', arguments: '', env: [], headers: [], allowPrivateNetwork: false });
    const draft = mcpDraftOf(saved);
    expect(draft).toMatchObject({ name: 'papers', command: 'node', arguments: `${MASK}\n${MASK}`, env: [{ name: 'API_KEY', value: MASK }, { name: 'REGION', value: MASK }], allowPrivateNetwork: false });
    expect(mcpDraftOf({ ...savedHttp, allow_private_network: true })).toMatchObject({ transport: 'http', allowPrivateNetwork: true });
    draft.env[0].value = 'replacement';
    expect(saved.env.API_KEY).toBe(MASK);
  });

  it.each([
    stdio({ description: '阅读文档\n保留引用', command: 'C:\\tools\\node.exe', arguments: '--name\n论文 with spaces\n"quoted"\n', env: [{ name: 'API_KEY', value: 'new-private-value' }, { name: 'EMPTY', value: '' }] }),
    http({ description: '远程文献库', headers: [{ name: 'Authorization', value: 'Bearer new-private-value' }, { name: 'X-Region', value: '中文' }] }),
    http({ description: '内网检索服务', url: 'https://mcp.internal.local/mcp', allowPrivateNetwork: true }),
    mcpDraftOf(saved), mcpDraftOf(savedHttp),
  ])('roundtrips a $transport draft through JSON without changing arguments or private values', draft => {
    const parsed = parseMcpJson(mcpDraftJson(draft));
    expect(parsed).toEqual({ draft, issue: null });
    expect(mcpInput(parsed.draft!, draft.transport === 'stdio' ? saved : savedHttp)).toEqual(mcpInput(draft, draft.transport === 'stdio' ? saved : savedHttp));
  });

  it('accepts a single bare server and infers transport from its endpoint', () => {
    expect(parseMcpJson('{"papers":{"command":"node","args":[]}}').draft).toEqual(stdio());
    expect(parseMcpJson(serverJson({ url: 'https://papers.example/mcp' })).draft).toEqual(http());
  });

  it.each(['http', 'sse', 'streamable-http'])('normalizes the supported HTTP transport alias %s', type => {
    expect(parseMcpJson(serverJson({ type, url: 'https://papers.example/mcp' }))).toEqual({ draft: http(), issue: null });
  });

  it.each([
    ['', '粘贴'], [' \n ', '粘贴'], ['{', 'JSON'], ['null', '对象'], ['[]', '对象'], ['3', '对象'],
    ['{}', '至少'], ['{"mcpServers":{}}', '至少'], ['{"mcpServers":[]}', '至少'],
    ['{"mcpServers":{"a":{},"b":{}}}', '每次保存一个'], ['{"papers":null}', '配置对象'],
    ['{"mcpServers":{"papers":{"command":"node"}},"other":true}', '根对象'],
  ])('rejects empty, malformed or ambiguous documents: %s', (source, message) => {
    expect(parseMcpJson(source)).toEqual({ draft: null, issue: { field: 'json', message: expect.stringContaining(message) } });
  });

  it.each([
    [{ command: 'node', cwd: '/research' }, '未支持'], [{ command: 1 }, '文字'], [{ url: false }, '文字'], [{ description: [] }, '文字'],
    [{ args: 'server.js' }, '字符串数组'], [{ args: [1] }, '字符串数组'], [{ env: [] }, '字符串值'], [{ env: { KEY: 3 } }, '字符串值'],
    [{ headers: null }, '字符串值'], [{ type: 'websocket' }, '传输方式'],
  ])('rejects unsupported configuration instead of silently dropping it: %j', (config, message) => {
    expect(parseMcpJson(serverJson(config))).toEqual({ draft: null, issue: { field: 'json', message: expect.stringContaining(message) } });
  });

  it('finds repeated server, configuration and decoded property names at the duplicate source line', () => {
    const sources = [
      '{\n"papers":{"command":"node"},\n"papers":{"command":"python"}\n}',
      '{"papers":{\n"command":"node",\n"command":"python"}}',
      '{"papers":{"command":"node","env":{\n"API_KEY":"first",\n"API\\u005fKEY":"second"}}}',
    ];
    for (const source of sources) expect(parseMcpJson(source)).toEqual({ draft: null, issue: { field: 'json', message: expect.stringContaining('第 3 行存在重复字段') } });
    expect(parseMcpJson(serverJson({ command: 'node', args: ['repeated', 'repeated'], env: { command: 'same name in a different object' } })).issue).toBeNull();
  });

  it.each([{ type: ['stdio'], command: 'node' }, { transport: ['http'], url: 'https://papers.example/mcp' }, { type: 'stdio', transport: 'http', command: 'node' }])('rejects non-string or conflicting transport declarations: %j', config => {
    expect(parseMcpJson(serverJson(config))).toMatchObject({ draft: null, issue: { field: 'json' } });
  });

  it.each([[''], ['first\nsecond']])('preserves JSON argument boundaries or rejects an unrepresentable argument list: %j', (...args) => {
    const parsed = parseMcpJson(serverJson({ command: 'node', args }));
    if (parsed.issue) { expect(parsed.draft).toBeNull(); return; }
    expect(JSON.parse(mcpDraftJson(parsed.draft!)).mcpServers.papers.args).toEqual(args);
  });
});

describe('MCP input validation and write-only updates', () => {
  it('keeps saved argument and environment values only through explicit masks', () => {
    expect(mcpInput(mcpDraftOf(saved))).toMatchObject({ input: null, issue: { field: 'args' } });
    expect(mcpInput(mcpDraftOf(saved), saved)).toEqual({ input: { kind: 'mcp', name: saved.name, description: saved.description, transport: 'stdio', command: 'node', url: null, args: { op: 'keep' }, env: { API_KEY: { op: 'keep' }, REGION: { op: 'keep' } }, headers: {}, allow_private_network: false }, issue: null });
    expect(mcpInput(mcpDraftOf(savedHttp), savedHttp)).toMatchObject({ input: { args: { op: 'set', value: [] }, env: {}, headers: { Authorization: { op: 'keep' }, 'X-Region': { op: 'keep' } }, allow_private_network: false }, issue: null });
  });

  it('replaces the complete argument list, preserves selected keys and removes omitted private fields', () => {
    const replaced = mcpInput({ ...mcpDraftOf(saved), arguments: 'new-server.js\n--quiet', env: [{ name: 'API_KEY', value: MASK }, { name: 'NEW_KEY', value: 'replacement' }] }, saved);
    expect(replaced).toMatchObject({ input: { args: { op: 'set', value: ['new-server.js', '--quiet'] }, env: { API_KEY: { op: 'keep' }, NEW_KEY: { op: 'set', value: 'replacement' } } }, issue: null });
    expect(replaced.input && 'env' in replaced.input && replaced.input.env).not.toHaveProperty('REGION');
    expect(mcpInput({ ...mcpDraftOf(saved), arguments: '', env: [] }, saved)).toMatchObject({ input: { args: { op: 'set', value: [] }, env: {} }, issue: null });
    expect(mcpInput({ ...mcpDraftOf(savedHttp), headers: [{ name: 'Authorization', value: 'Bearer replacement' }] }, savedHttp)).toMatchObject({ input: { headers: { Authorization: { op: 'set', value: 'Bearer replacement' } } }, issue: null });
    expect(mcpInput({ ...mcpDraftOf(savedHttp), headers: [] }, savedHttp)).toMatchObject({ input: { headers: {} }, issue: null });
  });

  it.each([MASK, `${MASK}\nnew-value`, `${MASK}\n${MASK}\n${MASK}`])('rejects partial masks or a changed masked argument count: %s', arguments_ => {
    expect(mcpInput({ ...mcpDraftOf(saved), arguments: arguments_ }, saved)).toMatchObject({ input: null, issue: { field: 'args' } });
  });

  it.each(['env', 'headers'] as const)('requires real values for new or renamed %s fields and retains deliberate empty values', field => {
    const base = field === 'env' ? saved : savedHttp;
    expect(mcpInput({ ...mcpDraftOf(base), [field]: [{ name: 'RENAMED', value: MASK }] }, base)).toMatchObject({ input: null, issue: { field } });
    expect(mcpInput({ ...mcpDraftOf(base), [field]: [{ name: 'EMPTY', value: '' }] }, base)).toMatchObject({ input: { [field]: { EMPTY: { op: 'set', value: '' } } }, issue: null });
  });

  it.each(['', '  ', ' papers', 'papers ', 'a\u0000b', 'a\u007fb', '字'.repeat(81)])('rejects an empty, noncanonical or oversized name: %j', name => {
    expect(mcpInput(stdio({ name }))).toMatchObject({ input: null, issue: { field: 'name' } });
  });

  it('checks names case-insensitively without changing a valid stored name', () => {
    expect(mcpInput(stdio({ name: 'Papers' }), undefined, ['papers'])).toMatchObject({ input: null, issue: { field: 'name' } });
    expect(mcpInput(stdio({ name: '论文资源' }), undefined, ['文档'])).toMatchObject({ input: { name: '论文资源' }, issue: null });
    expect(mcpInput(stdio({ name: '字'.repeat(80) })).issue).toBeNull();
  });

  it('detects exact duplicate form keys before serializing a map', () => {
    expect(duplicateRows([])).toBe(false);
    expect(duplicateRows([{ name: 'KEY', value: 'a' }, { name: 'KEY', value: 'b' }])).toBe(true);
    expect(duplicateRows([{ name: 'KEY', value: 'a' }, { name: 'OTHER', value: 'a' }])).toBe(false);
    for (const field of ['env', 'headers'] as const) {
      const draft = field === 'env' ? stdio() : http();
      expect(mcpInput({ ...draft, [field]: [{ name: 'KEY', value: 'a' }, { name: 'KEY', value: 'b' }] })).toMatchObject({ input: null, issue: { field } });
    }
  });

  it.each(['env', 'headers'] as const)('validates %s names, counts and values without removing invalid rows', field => {
    const draft = field === 'env' ? stdio() : http();
    for (const row of [{ name: '', value: 'x' }, { name: 'WITH SPACE', value: 'x' }, { name: '名', value: 'x' }, { name: 'K'.repeat(129), value: 'x' }, { name: 'KEY', value: 'one\ntwo' }, { name: 'KEY', value: 'x'.repeat(8193) }]) {
      expect(mcpInput({ ...draft, [field]: [row] })).toMatchObject({ input: null, issue: { field } });
    }
    expect(mcpInput({ ...draft, [field]: Array.from({ length: 65 }, (_, index) => ({ name: `KEY_${index}`, value: '' })) })).toMatchObject({ input: null, issue: { field } });
    expect(mcpInput({ ...draft, [field]: [{ name: 'X-Key_1', value: 'x'.repeat(8192) }] }).issue).toBeNull();
  });

  it('rejects missing commands, excess argument counts, and argument control characters', () => {
    expect(mcpInput(stdio({ command: '  ' }))).toMatchObject({ input: null, issue: { field: 'command' } });
    expect(mcpInput(stdio({ arguments: Array(65).fill('arg').join('\n') }))).toMatchObject({ input: null, issue: { field: 'args' } });
    expect(mcpInput(stdio({ arguments: 'one\targ' }))).toMatchObject({ input: null, issue: { field: 'args' } });
    expect(mcpInput(stdio({ arguments: Array(64).fill('arg').join('\n') })).issue).toBeNull();
  });

  it.each([' node', 'node ', 'no\tde'])('rejects commands that the save contract cannot accept: %j', command => {
    expect(mcpInput(stdio({ command }))).toMatchObject({ input: null, issue: { field: 'command' } });
  });

  it.each([
    { field: 'command', draft: stdio({ command: 'x'.repeat(1025) }) },
    { field: 'command', draft: stdio({ command: '字'.repeat(342) }) },
    { field: 'args', draft: stdio({ arguments: 'x'.repeat(8193) }) },
    { field: 'args', draft: stdio({ arguments: '字'.repeat(2731) }) },
    { field: 'env', draft: stdio({ env: [{ name: 'KEY', value: '字'.repeat(2731) }] }) },
    { field: 'headers', draft: http({ headers: [{ name: 'Authorization', value: '字'.repeat(2731) }] }) },
  ])('applies the server UTF-8 byte limit to $field before showing a save preview', ({ field, draft }) => {
    const result = mcpInput(draft);
    expect(result.issue?.field).toBe(field); expect(result.input).toBeNull();
  });

  it('accepts exact byte limits and rejects oversized descriptions and C1 control characters', () => {
    expect(mcpInput(stdio({ command: '字'.repeat(341) + 'x', description: '字'.repeat(682) + 'xx', arguments: '字'.repeat(2730) + 'xx' })).issue).toBeNull();
    for (const draft of [stdio({ description: 'x'.repeat(2049) }), stdio({ name: 'papers\u0085' }), stdio({ command: 'node\u0085' }), stdio({ arguments: 'arg\u0085' }), http({ headers: [{ name: 'KEY', value: 'value\u0085' }] })]) {
      const result = mcpInput(draft);
      expect(result.issue).not.toBeNull(); expect(result.input).toBeNull();
    }
  });

  it.each(['env', 'headers'] as const)('preserves valid prototype-shaped %s keys as own fields', field => {
    const draft = field === 'env' ? stdio() : http();
    const result = mcpInput({ ...draft, [field]: [{ name: '__proto__', value: 'private-value' }] });
    expect(result.issue).toBeNull();
    expect(result.input?.kind).toBe('mcp');
    if (result.input?.kind !== 'mcp') return;
    expect(Object.keys(result.input[field])).toEqual(['__proto__']);
    expect(JSON.parse(JSON.stringify(result.input[field]))).toEqual(JSON.parse('{"__proto__":{"op":"set","value":"private-value"}}'));
    const previous = { ...(field === 'env' ? saved : savedHttp), [field]: Object.fromEntries([['__proto__', MASK]]) };
    const kept = mcpInput(mcpDraftOf(previous), previous);
    expect(kept.issue).toBeNull(); expect(kept.input?.kind).toBe('mcp');
    if (kept.input?.kind === 'mcp') expect(JSON.parse(JSON.stringify(kept.input[field]))).toEqual(JSON.parse('{"__proto__":{"op":"keep"}}'));
  });

  it.each(['env', 'headers'] as const)('does not allow inherited object properties to authorize a keep operation in %s', field => {
    const previous = field === 'env' ? saved : savedHttp;
    for (const name of ['__proto__', 'constructor', 'toString']) {
      expect(mcpInput({ ...mcpDraftOf(previous), [field]: [{ name, value: MASK }] }, previous)).toMatchObject({ input: null, issue: { field } });
    }
  });

  it.each(['https://papers.example/mcp', 'http://localhost:3000/mcp', 'http://localhost:8080/mcp', 'http://LOCALHOST:8080/mcp', 'http://127.0.0.1/mcp', 'http://127.0.0.1:8080/mcp', 'http://[::1]:3000/mcp', 'http://[::1]:8080/mcp', 'https://[2001:db8::1]:8443/mcp'])('accepts HTTPS or a loopback HTTP endpoint: %s', url => {
    expect(mcpInput(http({ url }))).toMatchObject({ input: { transport: 'http', command: null, url, args: { op: 'set', value: [] }, env: {} }, issue: null });
  });

  it.each([
    '',
    'not a URL',
    'http://papers.example/mcp',
    'file:///mcp',
    'ftp://papers.example/mcp',
    'https://user@papers.example/mcp',
    'https://papers.example/mcp?key=value',
    'https://papers.example/mcp#section',
    'https://papers.example/a b',
    'https://papers.example\\mcp',
    'http://0177.0.0.1:8080/mcp',
    'http://127.0.0.01:8080/mcp',
    'http://0x7f.0.0.1:8080/mcp',
    'http://2130706433/mcp',
    'https://bücher.example/mcp',
    'https://my_host.example/mcp',
    'https://-bad.example/mcp',
    'https://bad-.example/mcp',
    'https://papers.example:0/mcp',
    'https://papers.example:65536/mcp',
    'https://papers.example/a%23b',
    'https://papers.example/a%00b',
    'https://papers.example/a%7Fb',
    'https://papers.example/a%40b',
    'https://papers.example/a%3Fb',
    'https://papers.example/a%5Cb',
    'https://papers.example/a%ZZb',
    'https://papers.example/a%2',
    'https://papers.example/' + 'a'.repeat(2040),
  ])('rejects unsafe, non-canonical or oversized endpoints: %s', url => {
    expect(mcpInput(http({ url }))).toMatchObject({ input: null, issue: { field: 'url' } });
  });

  it.each([
    [stdio({ url: 'https://papers.example/mcp' }), 'json'], [stdio({ headers: [{ name: 'KEY', value: 'value' }] }), 'headers'],
    [http({ command: 'node' }), 'json'], [http({ arguments: 'server.js' }), 'json'], [http({ env: [{ name: 'KEY', value: 'value' }] }), 'json'],
  ])('rejects mixed transport fields instead of dropping them', (draft, field) => {
    expect(mcpInput(draft as McpDraft)).toMatchObject({ input: null, issue: { field } });
  });

  it('handles allow_private_network across JSON parsing, serialization, and ResourceInput generation', () => {
    // Omitted by default in JSON output when false (keeps default snapshots clean)
    expect(JSON.parse(mcpDraftJson(http())).mcpServers.papers).not.toHaveProperty('allow_private_network');
    expect(JSON.parse(mcpDraftJson(stdio({ allowPrivateNetwork: true }))).mcpServers.papers).not.toHaveProperty('allow_private_network');
    expect(JSON.parse(mcpDraftJson(http({ allowPrivateNetwork: true }))).mcpServers.papers).toMatchObject({ allow_private_network: true });

    // JSON parse accepts boolean on HTTP and false on stdio
    expect(parseMcpJson(serverJson({ url: 'https://mcp.internal.local/mcp', allow_private_network: true }))).toEqual({
      draft: http({ url: 'https://mcp.internal.local/mcp', allowPrivateNetwork: true }), issue: null,
    });
    expect(parseMcpJson(serverJson({ url: 'https://papers.example/mcp', allow_private_network: false }))).toEqual({
      draft: http({ allowPrivateNetwork: false }), issue: null,
    });
    expect(parseMcpJson(serverJson({ command: 'node', allow_private_network: false }))).toEqual({
      draft: stdio({ allowPrivateNetwork: false }), issue: null,
    });

    // Rejects non-boolean allow_private_network and rejects true on stdio
    for (const badValue of ['true', 1, null, []]) {
      expect(parseMcpJson(serverJson({ url: 'https://papers.example/mcp', allow_private_network: badValue }))).toEqual({
        draft: null, issue: { field: 'json', message: expect.stringContaining('布尔值') },
      });
    }
    expect(parseMcpJson(serverJson({ command: 'node', allow_private_network: true }))).toEqual({
      draft: null, issue: { field: 'json', message: expect.stringContaining('stdio') },
    });
    expect(parseMcpJson(serverJson({ type: 'stdio', command: 'node', allow_private_network: true }))).toEqual({
      draft: null, issue: { field: 'json', message: expect.stringContaining('stdio') },
    });

    // ResourceInput emits allow_private_network accurately and always false on stdio
    expect(mcpInput(http())).toMatchObject({ input: { transport: 'http', allow_private_network: false }, issue: null });
    expect(mcpInput(http({ url: 'https://192.168.1.10:8443/mcp', allowPrivateNetwork: true }))).toMatchObject({
      input: { transport: 'http', url: 'https://192.168.1.10:8443/mcp', allow_private_network: true }, issue: null,
    });
    expect(mcpInput(stdio({ allowPrivateNetwork: true }))).toMatchObject({
      input: { transport: 'stdio', allow_private_network: false }, issue: null,
    });
    // Non-loopback plaintext HTTP stays rejected to match backend validation::endpoint_host
    expect(mcpInput(http({ url: 'http://192.168.1.10/mcp', allowPrivateNetwork: true }))).toMatchObject({
      input: null, issue: { field: 'url' },
    });
  });
});
