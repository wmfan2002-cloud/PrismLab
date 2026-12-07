import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { error, json, task } from '../test/fixtures';
import { useResourceBrowser } from './resourceBrowser';
import ResourceEditor from './ResourceEditor';
import ResourceLibrary from './ResourceLibrary';
import ResourcePicker from './ResourcePicker';
import { RESOURCE_SECRET_MASK as MASK, type ResourceReceipt, type ResourceSelection, type ResourceView, type ResourceWrite } from './types';

let gridStyle: HTMLStyleElement | null = null;
beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1000);
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(800);
  Object.defineProperty(HTMLElement.prototype, 'scrollTo', { configurable: true, writable: true, value: vi.fn() });
  Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, writable: true, value: vi.fn() });
  gridStyle = document.createElement('style');
  gridStyle.textContent = '.resource-grid-viewport { padding-top: 0px; padding-right: 0px; padding-bottom: 0px; padding-left: 0px; }';
  document.head.append(gridStyle);
});
afterEach(() => {
  gridStyle?.remove(); gridStyle = null;
  const { result, unmount } = renderHook(useResourceBrowser);
  act(() => { result.current.change({ kind: 'skill', source: 'builtin', query: '', localSource: '' }); });
  unmount();
  vi.unstubAllGlobals();
});

const prompt: ResourceView = { resource_id: 'prompt-one', version: '1', updated_at_ms: 1, definition: { kind: 'prompt', name: '证据核对', description: '整理方法与来源', body: '请逐项核对结论与证据。' } };
const mcp: ResourceView = { resource_id: 'mcp-one', version: '1', updated_at_ms: 2, definition: { kind: 'mcp', name: 'papers', description: '文献检索', transport: 'stdio', command: 'node', url: null, args: [MASK], env: { API_KEY: MASK }, headers: {} } };
const nativeTask = task({ runs: [{ id: 'run-native', instance_id: 'codex-one', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: null, review_closed: false, tool_evidence: { attempts: [{ attempt_id: 'attempt-native', session_id: 'session-native', runtime: 'codex', runtime_version: 'test-1', resumed: false, projection: null, mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [{ name: 'native-docs', status: 'ready', observed_at_ms: 20 }] }, skills: null, lab_bridge_first_call: null }] } }] });

function setup(initial: ResourceView[] = [prompt, mcp]) {
  const state = { items: structuredClone(initial), requests: [] as { method: string; path: string; body: unknown }[], failures: [] as Response[], listReplies: [] as (Response | Promise<Response>)[], receipts: new Map<string, ResourceReceipt>() };
  const transport = vi.fn<typeof fetch>(async (url, init) => {
    const path = String(url); const method = init?.method ?? 'GET'; const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    state.requests.push({ method, path, body });
    if (path.endsWith('/task-records?limit=50')) return json({ items: [nativeTask], next_after: null });
    if (path.endsWith('/task-records/task-one')) return json(nativeTask);
    if (path === '/api/v1/agent-config/resources') return state.listReplies.shift() ?? json({ items: state.items });
    if (path === '/api/v1/agent-config/resources/builtin') return json({ skills: [], mcp: [], routing: { mcp_allowed: [], skills_off: [], native_mcp_on_demand: true } });
    if (path === '/api/v1/agent-config/resources/routing') return json({ mcp_allowed: [], skills_off: [], native_mcp_on_demand: true });
    if (path === '/api/v1/agent-config/resources/local') return json({ items: [], notices: [], checked_sources: [] });
    if (path === '/api/v1/agent-config/resources/skills/review') return json({ findings: [], held_on_import: false });
    if (path.endsWith('/oauth')) return json({ resource_id: decodeURIComponent(path.split('/').at(-2) ?? ''), state: 'not_authorized', generation: null, command_id: null, issuer: null, scopes: [], scopes_reported: false, expires_at_ms: null, refresh_available: false, authorization_url: null, redirect_uri: null, reason: null });
    if (path.includes('/skill/file?')) {
      const parsed = new URL(path, 'http://localhost');
      const resourceId = decodeURIComponent(parsed.pathname.split('/').at(-3) ?? '');
      return json({ resource_id: resourceId, version: parsed.searchParams.get('version') ?? '1', file: parsed.searchParams.get('file') ?? 'SKILL.md', text: 'Skill text' });
    }
    if (path.includes('/operations/')) return state.receipts.has(path.split('/').at(-1)!) ? json(state.receipts.get(path.split('/').at(-1)!)) : error('not_found', 404);
    if (state.failures.length) return state.failures.shift()!;
    if (method === 'PUT') {
      const input = body as ResourceWrite; const id = path.split('/').at(-1)!;
      if (state.receipts.has(input.command_id)) return json(state.receipts.get(input.command_id));
      const definition: ResourceView['definition'] = input.definition.kind === 'prompt' ? input.definition : input.definition.kind === 'skill' ? { kind: 'skill', name: input.definition.name, description: input.definition.description, native_format_verified: false, files: input.definition.bundle.files.map(file => ({ path: file.path, byte_length: new TextEncoder().encode(file.text).length })) } : { ...input.definition, args: input.definition.args.op === 'set' ? input.definition.args.value.map(() => MASK) : [MASK], env: Object.fromEntries(Object.keys(input.definition.env).map(key => [key, MASK])), headers: Object.fromEntries(Object.keys(input.definition.headers).map(key => [key, MASK])) };
      const item: ResourceView = { resource_id: id, version: String(Number(input.expected_version) + 1), updated_at_ms: 10, definition };
      state.items = [...state.items.filter(value => value.resource_id !== id), item];
      const receipt: ResourceReceipt = { command_id: input.command_id, resource: { resource_id: id, version: item.version, name: definition.name, kind: definition.kind }, deleted_id: null }; state.receipts.set(input.command_id, receipt); return json(receipt);
    }
    if (method === 'POST' && path.endsWith('/delete')) {
      const id = path.split('/').at(-2)!; state.items = state.items.filter(value => value.resource_id !== id);
      const receipt = { command_id: body.command_id, resource: null, deleted_id: id }; state.receipts.set(body.command_id, receipt); return json(receipt);
    }
    throw new Error(`Unexpected resource request: ${method} ${path}`);
  });
  const api = new ApiClient('test-token', transport).forConversation('research', 'team-one');
  return { api, state, transport };
}
function writes(state: ReturnType<typeof setup>['state']) { return state.requests.filter(request => request.method !== 'GET' && !request.path.endsWith('/skills/review')); }
const fill = (name: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(name), { target: { value } });
function preview() { fireEvent.click(screen.getByRole('button', { name: '查看保存摘要' })); }
function save() { fireEvent.click(screen.getByRole('button', { name: '确认保存到资源库' })); }
function openPrompts() { fireEvent.click(screen.getByRole('button', { name: '提示词' })); }
function openSource(kind: 'MCP' | 'Skills', source: '内置' | '本机已有' | '已保存' | '运行记录') {
  fireEvent.click(screen.getByRole('button', { name: kind }));
  fireEvent.click(screen.getByRole('button', { name: new RegExp(`^${source}`) }));
}

describe('resource library use and management', () => {
  it('reveals a renamed resource outside the old search and focuses the saved version', async () => {
    const { api, state } = setup([prompt]); const select = vi.fn();
    render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={select}/>);
    openPrompts();
    const openDetail = await screen.findByRole('button', { name: '查看 证据核对 详情' }); fill('搜索资源', '证据核对');
    fireEvent.click(openDetail); fireEvent.click(screen.getByRole('button', { name: '编辑' }));
    fill('提示词名称', '方法对照'); fill('提示词正文', '保留新正文。\n'); preview(); save();
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    const feedback = (await screen.findByText(/已保存「方法对照」/)).closest('[role="status"]') as HTMLElement;
    const use = await within(feedback).findByRole('button', { name: '填入草稿' });
    await waitFor(() => expect(screen.getByRole('button', { name: '查看 方法对照 详情' })).toHaveFocus());
    const updated = screen.getByRole('button', { name: '查看 方法对照 详情' }); expect(screen.getByRole('textbox', { name: '搜索资源' })).toHaveValue('');
    expect(updated.closest('li')).toHaveTextContent('v2');
    fireEvent.click(use);
    expect(select).toHaveBeenCalledWith(expect.objectContaining({ text: '保留新正文。\n' })); expect(writes(state)).toHaveLength(1);
  });

  it('keeps the query on cancel and focuses the saved resource after editing', async () => {
    const { api, state } = setup([prompt]); render(<ResourceLibrary api={api} connected/>);
    openPrompts();
    await screen.findByRole('button', { name: '查看 证据核对 详情' }); fill('搜索资源', '证据');
    const edit = screen.getByRole('button', { name: '编辑' }); edit.focus(); fireEvent.click(edit);
    fill('提示词名称', '未保存的名称'); fireEvent.click(screen.getByRole('button', { name: '取消' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '查看 证据核对 详情' })).toHaveFocus());
    expect(screen.getByRole('textbox', { name: '搜索资源' })).toHaveValue('证据'); expect(writes(state)).toHaveLength(0);
    fireEvent.click(screen.getByRole('button', { name: '编辑' })); fill('用途说明', '更新用途'); preview(); save();
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    await waitFor(() => expect(screen.getByRole('button', { name: '查看 证据核对 详情' })).toHaveFocus());
    expect(screen.getByRole('button', { name: '查看 证据核对 详情' }).closest('li')).toHaveTextContent('v2');
    expect(screen.getByRole('textbox', { name: '搜索资源' })).toHaveValue('');
  });

  it('shows the committed version after a failed refresh without offering stale content', async () => {
    const { api, state } = setup([prompt]); const select = vi.fn(); render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={select}/>);
    openPrompts();
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' })); fireEvent.click(screen.getByRole('button', { name: '编辑' }));
    fill('提示词正文', '这才是新版本正文。'); preview(); state.listReplies.push(error('storage_unavailable', 503)); save();
    await screen.findByText('内容尚未刷新。');
    const saved = within(screen.getByRole('region', { name: 'PrismLab 资源库' }));
    const row = saved.getByText('证据核对').closest('li')!;
    expect(row).toHaveTextContent('v2 · 已保存'); expect(within(row).queryByRole('button', { name: '编辑' })).not.toBeInTheDocument();
    expect(screen.queryByText('请逐项核对结论与证据。')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '填入草稿' })).not.toBeInTheDocument();
    fireEvent.click(within(row).getByRole('button', { name: '刷新' }));
    fireEvent.click(await saved.findByRole('button', { name: '填入草稿' }));
    expect(select).toHaveBeenCalledWith(expect.objectContaining({ text: '这才是新版本正文。' })); expect(writes(state)).toHaveLength(1);
  });

  it('rejects an older reread after saving and respects a new query while awaiting content', async () => {
    const { api, state } = setup([prompt]); render(<ResourceLibrary api={api} connected/>);
    openPrompts();
    await screen.findByRole('button', { name: '查看 证据核对 详情' }); fireEvent.click(screen.getByRole('button', { name: '编辑' }));
    fill('提示词名称', '新名称'); preview(); state.listReplies.push(json({ items: [prompt] })); save();
    await screen.findByText('内容尚未刷新。'); expect(screen.queryByRole('button', { name: '查看 证据核对 详情' })).not.toBeInTheDocument();
    fill('搜索资源', '别的资源'); fireEvent.click(screen.getByRole('button', { name: '刷新资源' }));
    await screen.findByText('没有匹配的资源'); expect(screen.getByRole('textbox', { name: '搜索资源' })).toHaveValue('别的资源');
    fireEvent.click(screen.getByRole('button', { name: '清空筛选' }));
    expect(screen.getByRole('textbox', { name: '搜索资源' })).toHaveFocus(); expect(screen.getByRole('button', { name: '查看 新名称 详情' })).toBeVisible();
  });

  it('removes a confirmed resource immediately even if refreshing fails, then focuses its neighbor', async () => {
    const second: ResourceView = { ...prompt, resource_id: 'second', definition: { ...prompt.definition, name: '下一项' } };
    const { api, state } = setup([prompt, second]); render(<ResourceLibrary api={api} connected/>);
    openPrompts();
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' }));
    fireEvent.click(screen.getByRole('button', { name: '移除' }));
    state.listReplies.push(error('storage_unavailable', 503)); fireEvent.click(screen.getByRole('button', { name: '移除资源' }));
    await screen.findByText('服务错误：storage_unavailable'); expect(screen.queryByRole('button', { name: '查看 证据核对 详情' })).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('button', { name: '查看 下一项 详情' })).toHaveFocus());
    state.listReplies.push(json({ items: [prompt, second] })); fireEvent.click(screen.getByRole('button', { name: '重新读取' }));
    await waitFor(() => expect(screen.queryByText('服务错误：storage_unavailable')).not.toBeInTheDocument());
    expect(screen.queryByRole('button', { name: '查看 证据核对 详情' })).not.toBeInTheDocument(); expect(writes(state)).toHaveLength(1);
  });

  it('shows the empty library state after removing the last resource', async () => {
    const { api } = setup([prompt]); render(<ResourceLibrary api={api} connected/>);
    openPrompts();
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' }));
    fireEvent.click(screen.getByRole('button', { name: '移除' })); fireEvent.click(screen.getByRole('button', { name: '移除资源' }));
    await screen.findByText('还没有保存的提示词'); expect(screen.getByText('已移除「证据核对」。')).toBeVisible();
  });

  it('uses the refreshed MCP version directly after saving without exposing private fields', async () => {
    const { api, state } = setup([mcp]); const select = vi.fn(); render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={select}/>);
    openSource('MCP', '已保存');
    fireEvent.click(await screen.findByRole('button', { name: '查看 papers 详情' })); fireEvent.click(screen.getByRole('button', { name: '编辑' }));
    fill('MCP 名称', 'papers-v2'); preview(); save();
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    const saved = within(screen.getByRole('region', { name: 'PrismLab 资源库' }));
    fireEvent.click(await saved.findByRole('button', { name: '请求使用' }));
    expect(select).toHaveBeenCalledWith(expect.objectContaining({ reference: expect.objectContaining({ resource_id: 'mcp-one', version: '2' }) }));
    expect(select.mock.calls[0][0]).not.toHaveProperty('text'); expect(JSON.stringify(select.mock.calls[0][0])).not.toContain('API_KEY'); expect(JSON.stringify(select.mock.calls[0][0])).not.toContain(MASK); expect(writes(state)).toHaveLength(1);
    expect(screen.getByText('已添加「papers-v2」的使用提议。')).toBeVisible();
  });

  it('locates an imported Skill and keeps exact version references for use', async () => {
    const { api, state } = setup([]); const select = vi.fn(); render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={select}/>);
    fireEvent.click(screen.getByRole('button', { name: 'Skills' }));
    fill('搜索资源', '旧搜索'); fireEvent.click(screen.getByRole('button', { name: '导入 Skill' })); fill('技能名称', '新证据核对');
    const bytes = new TextEncoder().encode('---\nname: review\n---\n核对来源。'); const file = new File([bytes], 'SKILL.md', { type: 'text/plain' });
    Object.defineProperty(file, 'arrayBuffer', { value: async () => bytes.buffer });
    fireEvent.change(screen.getByLabelText('或选择根目录文本文件'), { target: { files: [file] } });
    await screen.findByRole('region', { name: '技能完整内容与静态证据' });
    await waitFor(() => expect(screen.getByRole('button', { name: '保存 Skill 包' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '保存 Skill 包' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    const saved = within(screen.getByRole('region', { name: 'PrismLab 资源库' }));
    const use = await saved.findByRole('button', { name: '请求使用' });
    await waitFor(() => expect(screen.getByRole('button', { name: '查看 新证据核对 详情' })).toHaveFocus());
    expect(screen.getByRole('textbox', { name: '搜索资源' })).toHaveValue('');
    fireEvent.click(use);
    expect(select).toHaveBeenCalledWith(expect.objectContaining({ reference: expect.objectContaining({ resource_id: state.items[0].resource_id, version: '1', kind: 'skill' }) }));
    expect(writes(state)).toHaveLength(1);
  });

  it('does not offer a later external version as the just-saved resource, and accepts a later removal', async () => {
    const { api, state } = setup([prompt]); render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={vi.fn()}/>);
    openPrompts();
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' })); fireEvent.click(screen.getByRole('button', { name: '编辑' }));
    fill('提示词正文', '本次 v2'); preview();
    const newer = { ...prompt, version: '3', definition: { ...prompt.definition, body: '外部已更新 v3' } };
    state.listReplies.push(json({ items: [newer] })); save();
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    await screen.findByText('v3');
    const feedback = screen.getByText(/已保存「证据核对」· v2/).closest('[role="status"]') as HTMLElement;
    expect(within(feedback).queryByRole('button', { name: '填入草稿' })).not.toBeInTheDocument();
    expect(screen.queryByText('内容尚未刷新。')).not.toBeInTheDocument();
    state.items = []; fireEvent.click(screen.getByRole('button', { name: '刷新资源' }));
    await screen.findByText('还没有保存的提示词'); expect(screen.queryByRole('button', { name: '查看 证据核对 详情' })).not.toBeInTheDocument();
    expect(screen.queryByText('内容尚未刷新。')).not.toBeInTheDocument();
  });

  it('distinguishes a successful historical receipt from a resource missing in the latest list', async () => {
    const { api, state } = setup([prompt]); render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={vi.fn()}/>);
    openPrompts();
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' })); fireEvent.click(screen.getByRole('button', { name: '编辑' }));
    fill('提示词正文', '本次保存'); preview(); state.listReplies.push(json({ items: [] })); save();
    await screen.findByText('列表中未找到，可能已被移除。');
    expect(screen.getByText('v2 · 保存回执')).toBeVisible();
    expect(screen.queryByRole('button', { name: '填入草稿' })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '编辑' })).not.toBeInTheDocument();
    expect(writes(state)).toHaveLength(1);
  });

  it('creates a prompt through a safe summary, then fills a draft without sending a message', async () => {
    const { api, state } = setup([]); const onSelectResource = vi.fn<(selection: ResourceSelection) => void>();
    render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={onSelectResource}/>);
    openPrompts(); fireEvent.click(screen.getByRole('button', { name: '新建提示词' }));
    fill('提示词名称', '文献核对'); fill('用途说明', '检查来源'); fill('提示词正文', '  保留正文的缩进。\n'); preview();
    expect(screen.getByRole('region', { name: '保存摘要' })).toHaveTextContent('本机 PrismLab 私有资源库'); expect(writes(state)).toHaveLength(0);
    save(); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    const saved = within(screen.getByRole('region', { name: 'PrismLab 资源库' }));
    fireEvent.click(await saved.findByRole('button', { name: '填入草稿' }));
    expect(onSelectResource).toHaveBeenCalledWith(expect.objectContaining({ kind: 'prompt', text: '  保留正文的缩进。\n' }));
    expect(writes(state)).toHaveLength(1); expect(writes(state)[0].method).toBe('PUT'); expect(localStorage.getItem('prismlab.resources')).toBeNull();
  });

  it('manages private resources without a project and skips native observations', async () => {
    const { api, state } = setup(); render(<ResourceLibrary api={api} connected/>);
    openPrompts();
    expect(await screen.findByRole('button', { name: '编辑' })).toBeEnabled();
    expect(screen.queryByRole('button', { name: '填入草稿' })).not.toBeInTheDocument();
    openSource('MCP', '运行记录');
    expect(screen.getByText('打开项目后查看运行记录')).toBeVisible(); expect(state.requests.every(request => !request.path.includes('/projects/'))).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: /^已保存/ }));
    await screen.findByRole('button', { name: '查看 papers 详情' });
    fireEvent.click(screen.getByRole('button', { name: '编辑' }));
    expect(screen.getByRole('dialog')).toHaveTextContent('编辑 MCP');
  });

  it('keeps native records read-only, links their attempt, and only creates an explicit use request', async () => {
    const { api, state } = setup(); const select = vi.fn(); const open = vi.fn();
    render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={select} onOpenTask={open}/>);
    openSource('MCP', '运行记录');
    const cardBtn = await screen.findByRole('button', { name: '查看 native-docs 详情' }); const row = cardBtn.closest('li')!;
    expect(row).toHaveTextContent('曾报告就绪');
    fireEvent.click(cardBtn);
    const dialog = screen.getByRole('dialog', { name: 'native-docs' });
    expect(dialog).toHaveTextContent('attempt-native');
    expect(within(dialog).queryByRole('button', { name: '编辑' })).not.toBeInTheDocument();
    expect(within(dialog).queryByRole('button', { name: '移除' })).not.toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole('button', { name: '打开原任务' })); expect(open).toHaveBeenCalledWith('task-one', 'run-native');
    fireEvent.click(within(dialog).getByRole('button', { name: '请求使用' })); expect(select).toHaveBeenCalledWith(expect.objectContaining({ kind: 'mcp', reference: expect.objectContaining({ project_id: 'research', conversation_id: 'team-one', task_id: 'task-one', run_id: 'run-native', attempt_id: 'attempt-native' }) }));
    expect(select.mock.calls[0][0]).not.toHaveProperty('text'); expect(screen.getByText('已添加「native-docs」的使用提议。')).toBeVisible(); expect(writes(state)).toHaveLength(0);
  });

  it('removes only the confirmed current resource and reports a stale removal without hiding it', async () => {
    const { api, state } = setup([prompt]); state.failures.push(error('version_conflict', 409)); render(<ResourceLibrary api={api} projectId="research" connected/>);
    openPrompts();
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' })); fireEvent.click(screen.getByRole('button', { name: '移除' }));
    expect(writes(state)).toHaveLength(0); fireEvent.click(screen.getByRole('button', { name: '移除资源' })); await screen.findByText(/这项资源已在别处修改/);
    expect(screen.getByRole('button', { name: '移除资源' })).toBeDisabled(); expect(state.items).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' }));
    fireEvent.click(screen.getByRole('button', { name: '移除' })); fireEvent.click(screen.getByRole('button', { name: '移除资源' }));
    await waitFor(() => expect(state.items).toHaveLength(0)); expect(writes(state)[1].body).toMatchObject({ expected_version: '1' });
  });

  it('searches full prompt bodies on both entries even when a description or shortened excerpt is displayed', async () => {
    const body = `${'背景资料。'.repeat(60)}\n保留原始引文。`;
    const resources: ResourceView[] = [
      { ...prompt, definition: { kind: 'prompt', name: '阅读记录', description: '文献用途', body } },
      { ...prompt, resource_id: 'prompt-two', definition: { kind: 'prompt', name: '记录备份', description: '', body } },
    ];
    const { api } = setup(resources); const rendered = render(<ResourceLibrary api={api} projectId="research" connected/>);
    openPrompts();
    await screen.findByRole('button', { name: '查看 阅读记录 详情' }); fill('搜索资源', '记录 原始引文');
    expect(screen.getByRole('button', { name: '查看 阅读记录 详情' })).toBeVisible(); expect(screen.getByRole('button', { name: '查看 记录备份 详情' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看 阅读记录 详情' }));
    const dialog = screen.getByRole('dialog', { name: '阅读记录' });
    expect(dialog.querySelector('pre')!.textContent).toBe(body); rendered.unmount();
    const select = vi.fn(); render(<ResourcePicker api={api} projectId="research" connected open onClose={vi.fn()} onSelectResource={select}/>);
    const listbox = screen.getByRole('listbox', { name: '资源搜索结果' });
    await within(listbox).findByRole('option', { name: /阅读记录/ }); fill('搜索可用资源', '记录 原始引文');
    expect(within(listbox).getAllByRole('option')).toHaveLength(2); fireEvent.click(within(listbox).getByRole('option', { name: /阅读记录/ }));
    expect(select).toHaveBeenCalledWith(expect.objectContaining({ text: body }));
  });

  it('keeps an unread private library distinct from an empty one', async () => {
    const transport = vi.fn<typeof fetch>().mockResolvedValue(error('agent_config_unavailable', 503));
    const api = new ApiClient('token', transport); render(<ResourceLibrary api={api} connected/>);
    openPrompts();
    await screen.findByText('资源库尚未读全'); expect(screen.queryByText('还没有保存的提示词')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '重新读取' })).toBeVisible();
  });
  it('previews saved prompt, MCP and Skill details without writes or draft insertion', async () => {
    const skill: ResourceView = { resource_id: 'skill-one', version: '3', updated_at_ms: 3, definition: { kind: 'skill', name: '证据复核', description: '先核对材料', native_format_verified: false, files: [{ path: 'SKILL.md', byte_length: 120 }, { path: 'references/criteria.md', byte_length: 240 }] } };
    const { api, state } = setup([prompt, mcp, skill]); const select = vi.fn(); render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={select}/>);
    openPrompts();
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据核对 详情' }));
    const promptDialog = screen.getByRole('dialog', { name: '证据核对' });
    expect(within(promptDialog).getByText('请逐项核对结论与证据。')).toBeVisible();
    fireEvent.click(within(promptDialog).getByRole('button', { name: '关闭' }));
    openSource('MCP', '已保存');
    fireEvent.click(await screen.findByRole('button', { name: '查看 papers 详情' }));
    const mcpDialog = screen.getByRole('dialog', { name: 'papers' });
    expect(within(mcpDialog).getByText('node')).toBeVisible(); expect(mcpDialog).toHaveTextContent('1 项参数 · 1 个环境变量 · 0 个请求头');
    expect(mcpDialog).not.toHaveTextContent(MASK);
    fireEvent.click(within(mcpDialog).getByRole('button', { name: '关闭' }));
    openSource('Skills', '已保存');
    fireEvent.click(await screen.findByRole('button', { name: '查看 证据复核 详情' }));
    const skillDialog = screen.getByRole('dialog', { name: '证据复核' });
    expect(within(skillDialog).getByRole('button', { name: 'references/criteria.md' })).toBeVisible();
    expect(within(skillDialog).getByText('240 字节')).toBeVisible();
    expect(within(skillDialog).getByRole('button', { name: '编辑' })).toBeVisible();
    expect(writes(state)).toHaveLength(0); expect(select).not.toHaveBeenCalled();
  });
  it('preserves loaded-empty, filtered-empty and disconnected meanings for observed records', async () => {
    const { api } = setup(); const view = render(<ResourceLibrary api={api} projectId="research" connected/>);
    openSource('Skills', '运行记录');
    expect(await screen.findByText('还没有运行记录')).toBeVisible();
    openSource('MCP', '运行记录');
    await screen.findByRole('button', { name: '查看 native-docs 详情' }); fill('搜索资源', 'not-found');
    expect(screen.getByText('没有匹配的运行记录')).toBeVisible(); expect(screen.queryByText('还没有运行记录')).not.toBeInTheDocument();
    view.rerender(<ResourceLibrary api={api} projectId="research" connected={false}/>);
    expect(screen.getByText('运行记录尚未读全')).toBeVisible(); expect(screen.queryByText('没有匹配的运行记录')).not.toBeInTheDocument();
  });

  it('shows partial native failures and a retry in the library without presenting an empty inventory', async () => {
    let available = false;
    const transport = vi.fn<typeof fetch>(async url => String(url).endsWith('/resources/builtin') ? json({ skills: [], mcp: [], routing: { mcp_allowed: [], skills_off: [], native_mcp_on_demand: true } }) : String(url).endsWith('/resources/routing') ? json({ mcp_allowed: [], skills_off: [], native_mcp_on_demand: true }) : String(url).endsWith('/resources/local') ? json({ items: [], notices: [], checked_sources: [] }) : String(url).endsWith('/resources') ? json({ items: [] }) : String(url).endsWith('?limit=50') ? json({ items: [nativeTask], next_after: null }) : available ? json(nativeTask) : error('storage_unavailable', 503));
    const api = new ApiClient('token', transport); render(<ResourceLibrary api={api} projectId="research" connected/>);
    openSource('MCP', '运行记录');
    await screen.findByText(/1 项任务的工具记录未能读取/);
    expect(screen.getByText('运行记录尚未读全')).toBeVisible(); expect(screen.queryByText('还没有运行记录')).not.toBeInTheDocument();
    available = true; fireEvent.click(within(screen.getByRole('region', { name: '原生资源观察' })).getByRole('button', { name: '重新读取' }));
    await screen.findByRole('button', { name: '查看 native-docs 详情' }); expect(screen.queryByText(/1 项任务的工具记录未能读取/)).not.toBeInTheDocument();
  });
  it('keeps use and detail management equally available, preserving the selected kind and query', async () => {
    const { api, state } = setup(); render(<ResourceLibrary api={api} projectId="research" connected onSelectResource={vi.fn()}/>);
    openSource('MCP', '已保存');
    await screen.findByRole('button', { name: '查看 papers 详情' }); fill('搜索资源', 'papers');
    expect(screen.getByRole('button', { name: '请求使用' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看 papers 详情' }));
    const dialog = screen.getByRole('dialog', { name: 'papers' });
    expect(within(dialog).getByRole('button', { name: '编辑' })).toBeVisible();
    expect(within(dialog).getByRole('button', { name: '移除' })).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '关闭' }));
    expect(screen.getByRole('button', { name: 'MCP' })).toHaveAttribute('aria-pressed', 'true'); expect(screen.getByLabelText('搜索资源')).toHaveValue('papers'); expect(screen.getByRole('button', { name: '请求使用' })).toBeVisible(); expect(writes(state)).toHaveLength(0);
  });
  it('provides a creation entry for an empty library and opens the matching creation form', async () => {
    const { api } = setup([]); render(<ResourceLibrary api={api} connected/>);
    openPrompts();
    await screen.findByText('还没有保存的提示词');
    fireEvent.click(screen.getByRole('button', { name: '新建提示词' }));
    expect(screen.getByRole('dialog', { name: '新建提示词' })).toBeVisible();
  });
  it('shows exact saved versions and each native observation’s own status', async () => {
    const current = structuredClone(nativeTask); const attempt = current.runs[0].tool_evidence!.attempts[0];
    attempt.mcp!.servers.push({ name: 'failed-docs', status: 'failed', observed_at_ms: 21 });
    const transport = vi.fn<typeof fetch>(async url => String(url).endsWith('/resources/builtin') ? json({ skills: [], mcp: [], routing: { mcp_allowed: [], skills_off: [], native_mcp_on_demand: true } }) : String(url).endsWith('/resources/routing') ? json({ mcp_allowed: [], skills_off: [], native_mcp_on_demand: true }) : String(url).endsWith('/resources/local') ? json({ items: [], notices: [], checked_sources: [] }) : String(url).endsWith('/resources') ? json({ items: [mcp, { ...mcp, resource_id: 'mcp-two', version: '8', definition: { ...mcp.definition, name: 'papers-two' } }] }) : String(url).endsWith('?limit=50') ? json({ items: [current], next_after: null }) : json(current));
    const select = vi.fn(); render(<ResourceLibrary api={new ApiClient('token', transport)} projectId="research" connected onSelectResource={select}/>);
    openSource('MCP', '已保存');
    const cardBtn = await screen.findByRole('button', { name: '查看 papers-two 详情' });
    expect(cardBtn.closest('li')).toHaveTextContent('v8'); fireEvent.click(within(cardBtn.closest('li')!).getByRole('button', { name: '请求使用' }));
    expect(select).toHaveBeenCalledWith(expect.objectContaining({ reference: expect.objectContaining({ resource_id: 'mcp-two', version: '8' }) }));
    fireEvent.click(screen.getByRole('button', { name: /^运行记录/ }));
    const native = screen.getByRole('region', { name: '原生资源观察' }); await within(native).findByText('启动失败记录');
    expect(within(native).getByText('曾报告就绪')).toBeVisible();
    expect(within(native).queryByRole('button', { name: '编辑' })).not.toBeInTheDocument();
  });
});

describe('resource editor preserves one draft', () => {
  it('roundtrips MCP form and JSON, masks the save summary, and saves real fields only to the private API', async () => {
    const { api, state } = setup([]); const onSaved = vi.fn();
    render(<ResourceEditor api={api} connected kind="mcp" others={[]} onClose={vi.fn()} onSaved={onSaved}/>);
    fill('MCP 名称', 'papers'); fill('可执行程序', 'node'); fill(/^命令参数/, 'server.js'); fireEvent.click(screen.getByRole('button', { name: '添加环境变量' })); fill('环境变量 1 名称', 'API_KEY'); fill('环境变量 1 值', 'synthetic-private-key');
    fireEvent.click(screen.getByRole('tab', { name: 'JSON' })); expect((screen.getByLabelText('MCP JSON 配置') as HTMLTextAreaElement).value).toContain('synthetic-private-key');
    fireEvent.click(screen.getByRole('tab', { name: '表单' })); expect(screen.getByLabelText('环境变量 1 值')).toHaveValue('synthetic-private-key'); preview();
    expect(document.body.textContent).not.toContain('synthetic-private-key'); expect(screen.getByRole('region', { name: '保存摘要' })).toHaveTextContent('1 个环境变量'); save();
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce()); expect(writes(state)[0].body).toMatchObject({ expected_version: '0', definition: { kind: 'mcp', args: { op: 'set', value: ['server.js'] }, env: { API_KEY: { op: 'set', value: 'synthetic-private-key' } } } });
    expect(JSON.stringify(localStorage)).not.toContain('synthetic-private-key'); expect(state.items[0].definition).toMatchObject({ env: { API_KEY: MASK } });
  });

  it('retains invalid JSON and duplicate names without switching formats or submitting', () => {
    const { api, state } = setup(); render(<ResourceEditor api={api} connected kind="mcp" others={[mcp]} onClose={vi.fn()} onSaved={vi.fn()}/>);
    fireEvent.click(screen.getByRole('tab', { name: 'JSON' })); fill('MCP JSON 配置', '{"mcpServers":{"papers":{"command":"node","command":"python"}}}');
    fireEvent.click(screen.getByRole('tab', { name: '表单' })); expect(screen.getByRole('tab', { name: 'JSON' })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByRole('alert')).toHaveTextContent('重复字段');
    fill('MCP JSON 配置', '{"mcpServers":{"papers":{"command":"node"}}}'); preview(); expect(screen.getByRole('alert')).toHaveTextContent('同类型同名资源'); expect(writes(state)).toHaveLength(0);
  });

  it('preserves edited content through CAS conflict, requires review, and saves against the chosen latest version', async () => {
    const { api, state } = setup([prompt]); state.failures.push(error('version_conflict', 409)); const done = vi.fn();
    render(<ResourceEditor api={api} connected kind="prompt" initial={prompt} others={[prompt]} onClose={vi.fn()} onSaved={done}/>);
    fill('提示词正文', '我的未保存正文'); preview(); save(); await screen.findByText('资源已在别处修改');
    fireEvent.click(screen.getByRole('button', { name: '返回编辑' })); expect(screen.getByLabelText('提示词正文')).toHaveValue('我的未保存正文'); expect(screen.getByRole('button', { name: '查看保存摘要' })).toBeDisabled();
    state.items = [{ ...prompt, version: '2', definition: { ...prompt.definition, kind: 'prompt', body: '另一个窗口的正文' } }];
    fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); await screen.findByText('另一个窗口的正文');
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByLabelText('提示词正文')).toHaveValue('我的未保存正文'); preview(); save();
    await waitFor(() => expect(done).toHaveBeenCalledOnce()); expect(writes(state)[1].body).toMatchObject({ expected_version: '2', definition: { body: '我的未保存正文' } });
  });

  it('keeps saved masks as keep operations and can reopen a cancelled editor without an old unsaved draft', async () => {
    const { api, state } = setup(); const onSaved = vi.fn(); const close = vi.fn();
    const rendered = render(<ResourceEditor api={api} connected kind="mcp" initial={mcp} others={[mcp]} onClose={close} onSaved={onSaved}/>);
    fill('MCP 名称', 'temporary'); fireEvent.click(screen.getByRole('button', { name: '取消' })); expect(close).toHaveBeenCalledOnce(); rendered.unmount();
    render(<ResourceEditor api={api} connected kind="mcp" initial={mcp} others={[mcp]} onClose={close} onSaved={onSaved}/>); expect(screen.getByLabelText('MCP 名称')).toHaveValue('papers'); preview(); save();
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce()); expect((writes(state)[0].body as ResourceWrite).definition).toMatchObject({ args: { op: 'keep' }, env: { API_KEY: { op: 'keep' } } });
  });

  it.each(['stdio', 'http'] as const)('preserves both transport drafts through form and JSON edits, saving only %s', async transport => {
    const { api, state } = setup([]); const done = vi.fn();
    render(<ResourceEditor api={api} connected kind="mcp" others={[]} onClose={vi.fn()} onSaved={done}/>);
    fill('MCP 名称', 'dual-draft'); fill('可执行程序', 'node'); fill(/^命令参数/, 'server.js\n--quiet');
    fireEvent.click(screen.getByRole('button', { name: '添加环境变量' })); fill('环境变量 1 名称', 'API_KEY'); fill('环境变量 1 值', 'local-secret');
    fill('传输方式', 'http'); fill('服务地址', 'https://docs.example/mcp'); fireEvent.click(screen.getByRole('button', { name: '添加请求头' })); fill('请求头 1 名称', 'Authorization'); fill('请求头 1 值', 'http-secret');
    fireEvent.click(screen.getByRole('tab', { name: 'JSON' }));
    const source = JSON.parse((screen.getByLabelText('MCP JSON 配置') as HTMLTextAreaElement).value); source.mcpServers['dual-draft'].headers.Authorization = 'json-http-secret';
    fill('MCP JSON 配置', JSON.stringify(source)); fireEvent.click(screen.getByRole('tab', { name: '表单' }));
    fill('传输方式', 'stdio'); expect(screen.getByLabelText('可执行程序')).toHaveValue('node'); expect(screen.getByLabelText(/^命令参数/)).toHaveValue('server.js\n--quiet'); expect(screen.getByLabelText('环境变量 1 值')).toHaveValue('local-secret');
    fireEvent.click(screen.getByRole('tab', { name: 'JSON' })); expect((screen.getByLabelText('MCP JSON 配置') as HTMLTextAreaElement).value).not.toContain('json-http-secret'); fireEvent.click(screen.getByRole('tab', { name: '表单' }));
    fill('传输方式', 'http'); expect(screen.getByLabelText('请求头 1 值')).toHaveValue('json-http-secret'); expect(screen.getByLabelText('服务地址')).toHaveValue('https://docs.example/mcp');
    fill('传输方式', transport); preview(); expect(document.body.textContent).not.toContain('local-secret'); expect(document.body.textContent).not.toContain('json-http-secret'); save();
    await waitFor(() => expect(done).toHaveBeenCalledOnce());
    const saved = (writes(state)[0].body as ResourceWrite).definition;
    expect(saved).toMatchObject(transport === 'stdio'
      ? { transport, command: 'node', url: null, args: { op: 'set', value: ['server.js', '--quiet'] }, env: { API_KEY: { op: 'set', value: 'local-secret' } }, headers: {} }
      : { transport, command: null, url: 'https://docs.example/mcp', args: { op: 'set', value: [] }, env: {}, headers: { Authorization: { op: 'set', value: 'json-http-secret' } } });
  });

  it('retains saved masks after a transport roundtrip and focuses the invalid active field', async () => {
    const { api, state } = setup(); const done = vi.fn(); render(<ResourceEditor api={api} connected kind="mcp" initial={mcp} others={[mcp]} onClose={vi.fn()} onSaved={done}/>);
    fill('传输方式', 'http'); fill('服务地址', 'invalid-address'); preview(); expect(screen.getByLabelText('服务地址')).toHaveFocus(); expect(screen.getByLabelText('服务地址')).toHaveAttribute('aria-invalid', 'true');
    fill('传输方式', 'stdio'); expect(screen.getByLabelText('环境变量 1 值')).toHaveValue(MASK); expect(screen.getByLabelText(/^命令参数/)).toHaveValue(MASK); preview(); save();
    await waitFor(() => expect(done).toHaveBeenCalledOnce()); expect((writes(state)[0].body as ResourceWrite).definition).toMatchObject({ args: { op: 'keep' }, env: { API_KEY: { op: 'keep' } }, headers: {}, allow_private_network: false });
  });

  it('defaults allow_private_network to false on HTTP MCP, warns on opt-in before saving, and resets on stdio', async () => {
    const { api, state } = setup([]); const done = vi.fn();
    render(<ResourceEditor api={api} connected kind="mcp" others={[]} onClose={vi.fn()} onSaved={done}/>);
    fill('MCP 名称', 'lan-mcp'); fill('可执行程序', 'node');
    expect(screen.queryByRole('checkbox', { name: /允许访问内网/ })).not.toBeInTheDocument();
    fill('传输方式', 'http'); fill('服务地址', 'https://mcp.internal.local/mcp');
    const optIn = screen.getByRole('checkbox', { name: /允许访问内网\/私网地址/ });
    expect(optIn).not.toBeChecked();
    expect(screen.queryByText(/198\.18\.0\.0\/15/)).not.toBeInTheDocument();
    fireEvent.click(optIn);
    expect(optIn).toBeChecked();
    expect(screen.getByText(/代理 Fake-IP.*198\.18\.0\.0\/15/)).toBeVisible();
    // Switching to stdio hides the switch and submits allow_private_network: false.
    fill('传输方式', 'stdio');
    expect(screen.queryByRole('checkbox', { name: /允许访问内网/ })).not.toBeInTheDocument();
    // Switching back to HTTP preserves the opt-in draft, shows summary badge/warning, and submits true.
    fill('传输方式', 'http');
    expect(screen.getByRole('checkbox', { name: /允许访问内网\/私网地址/ })).toBeChecked();
    preview();
    const summary = screen.getByRole('region', { name: '保存摘要' });
    expect(summary).toHaveTextContent('允许内网/私网访问');
    expect(within(summary).getByText(/198\.18\.0\.0\/15/)).toBeVisible();
    save();
    await waitFor(() => expect(done).toHaveBeenCalledOnce());
    expect((writes(state)[0].body as ResourceWrite).definition).toMatchObject({
      kind: 'mcp', transport: 'http', url: 'https://mcp.internal.local/mcp', allow_private_network: true,
    });
  });

  it('hydrates allow_private_network on saved HTTP MCP detail view and editor', async () => {
    const privateHttp: ResourceView = {
      resource_id: 'mcp-private', version: '2', updated_at_ms: 4,
      definition: { kind: 'mcp', name: 'lan-docs', description: '内网文档服务', transport: 'http', command: null, url: 'https://docs.internal.local/mcp', args: [], env: {}, headers: {}, allow_private_network: true },
    };
    const publicHttp: ResourceView = {
      resource_id: 'mcp-public', version: '1', updated_at_ms: 3,
      definition: { kind: 'mcp', name: 'public-docs', description: '公网文档服务', transport: 'http', command: null, url: 'https://docs.example/mcp', args: [], env: {}, headers: {}, allow_private_network: false },
    };
    const { api } = setup([privateHttp, publicHttp]);
    render(<ResourceLibrary api={api} connected/>);
    openSource('MCP', '已保存');
    fireEvent.click(await screen.findByRole('button', { name: '查看 public-docs 详情' }));
    const publicDialog = screen.getByRole('dialog', { name: 'public-docs' });
    expect(within(publicDialog).queryByText('允许内网/私网访问')).not.toBeInTheDocument();
    await waitFor(() => expect(within(publicDialog).getByRole('button', { name: '关闭' })).toBeEnabled());
    fireEvent.click(within(publicDialog).getByRole('button', { name: '关闭' }));
    fireEvent.click(screen.getByRole('button', { name: '查看 lan-docs 详情' }));
    const privateDialog = screen.getByRole('dialog', { name: 'lan-docs' });
    expect(within(privateDialog).getByText('允许内网/私网访问')).toBeVisible();
    await waitFor(() => expect(within(privateDialog).getByRole('button', { name: '编辑' })).toBeEnabled());
    fireEvent.click(within(privateDialog).getByRole('button', { name: '编辑' }));
    const editor = screen.getByRole('dialog', { name: '编辑 MCP · lan-docs' });
    expect(within(editor).getByRole('checkbox', { name: /允许访问内网\/私网地址/ })).toBeChecked();
    expect(within(editor).getByText(/198\.18\.0\.0\/15/)).toBeVisible();
    // JSON tab round-trips allow_private_network: true and rejects setting true on stdio.
    fireEvent.click(within(editor).getByRole('tab', { name: 'JSON' }));
    const textarea = within(editor).getByLabelText('MCP JSON 配置') as HTMLTextAreaElement;
    expect(JSON.parse(textarea.value).mcpServers['lan-docs']).toMatchObject({ allow_private_network: true });
    fill('MCP JSON 配置', JSON.stringify({ mcpServers: { 'lan-docs': { command: 'node', allow_private_network: true } } }));
    fireEvent.click(within(editor).getByRole('tab', { name: '表单' }));
    expect(within(editor).getByRole('tab', { name: 'JSON' })).toHaveAttribute('aria-selected', 'true');
    expect(within(editor).getByRole('alert')).toHaveTextContent('stdio');
  });
});

describe('resource picker', () => {
  it('keeps focused results, arrow navigation and selection aligned', async () => {
    const user = userEvent.setup(); const { api, state } = setup(); const select = vi.fn(); const close = vi.fn();
    render(<ResourcePicker api={api} projectId="research" connected open onClose={close} onSelectResource={select}/>);
    const listbox = screen.getByRole('listbox', { name: '资源搜索结果' });
    const native = await within(listbox).findByRole('option', { name: /native-docs/ }); const promptOption = within(listbox).getByRole('option', { name: /证据核对/ }); const mcpOption = within(listbox).getByRole('option', { name: /papers/ });
    const search = screen.getByRole('combobox', { name: '搜索可用资源' }); expect(search).toHaveFocus();
    act(() => { mcpOption.focus(); });
    expect(mcpOption).toHaveFocus(); expect(mcpOption).toHaveAttribute('aria-selected', 'true'); expect(promptOption).toHaveAttribute('aria-selected', 'false');
    fireEvent.mouseMove(promptOption); expect(mcpOption).toHaveAttribute('aria-selected', 'true');
    await user.keyboard('{ArrowDown}'); expect(native).toHaveFocus(); expect(native).toHaveAttribute('aria-selected', 'true');
    await user.keyboard('{Home}{ArrowUp}'); expect(search).toHaveFocus();
    await user.keyboard('{ArrowDown}{Enter}'); expect(select).toHaveBeenCalledWith(expect.objectContaining({ kind: 'mcp', reference: expect.objectContaining({ resource_id: 'mcp-one' }) }));
    expect(close).toHaveBeenCalledOnce(); expect(writes(state)).toHaveLength(0);
  });
  it('searches, supports keyboard and IME, and emits a draft selection without a write', async () => {
    const { api, state } = setup(); const select = vi.fn(); const close = vi.fn(); render(<ResourcePicker api={api} projectId="research" connected open onClose={close} onSelectResource={select}/>);
    const listbox = screen.getByRole('listbox', { name: '资源搜索结果' });
    await within(listbox).findByRole('option', { name: /证据核对/ }); const search = screen.getByRole('combobox', { name: '搜索可用资源' }); expect(search).toHaveFocus();
    fireEvent.change(search, { target: { value: 'papers' } }); expect(within(listbox).getAllByRole('option')).toHaveLength(1);
    expect(within(listbox).getByRole('group', { name: /^已保存/ })).toBeVisible();
    expect(within(listbox).getByRole('option')).toHaveTextContent('v1 · MCP');
    fireEvent.keyDown(search, { key: 'Enter', isComposing: true, keyCode: 229 }); expect(select).not.toHaveBeenCalled();
    fireEvent.keyDown(search, { key: 'Enter' }); expect(select).toHaveBeenCalledWith(expect.objectContaining({ kind: 'mcp', reference: { source: 'library', kind: 'mcp', name: 'papers', resource_id: 'mcp-one', version: '1' } })); expect(close).toHaveBeenCalledOnce(); expect(writes(state)).toHaveLength(0);
  });

  it('clears old conversation observations immediately while the new conversation is loading', async () => {
    const { api } = setup([]); const rendered = render(<ResourcePicker api={api} projectId="research" connected open onClose={vi.fn()} onSelectResource={vi.fn()}/>);
    await screen.findByRole('option', { name: /native-docs/ }); const transport = vi.fn<typeof fetch>().mockImplementation(() => new Promise<Response>(() => {}));
    const next = new ApiClient('token', transport).forConversation('research', 'team-two'); rendered.rerender(<ResourcePicker api={next} projectId="research" connected open onClose={vi.fn()} onSelectResource={vi.fn()}/>);
    expect(screen.queryByRole('option', { name: /native-docs/ })).not.toBeInTheDocument();
  });

  it('distinguishes an unavailable catalog from an empty search and supports explicit refresh', async () => {
    const transport = vi.fn<typeof fetch>().mockResolvedValueOnce(error('agent_config_unavailable', 503)).mockImplementation(async () => json({ items: [], next_after: null }));
    const api = new ApiClient('token', transport); render(<ResourcePicker api={api} projectId="research" connected open onClose={vi.fn()} onSelectResource={vi.fn()}/>);
    await screen.findByText(/服务错误：agent_config_unavailable/); expect(await screen.findByText('资源尚未完整读取')).toBeVisible(); expect(screen.queryByText('还没有可选择的资源')).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button', { name: '重新读取' }));
    await waitFor(() => expect(screen.queryByText(/服务错误：agent_config_unavailable/)).not.toBeInTheDocument());
    fireEvent.change(screen.getByRole('combobox', { name: '搜索可用资源' }), { target: { value: 'missing' } }); expect(screen.getByText('没有匹配的资源')).toBeVisible();
  });

  it('contains IME candidate keys until composition ends, including Escape without native composing flags', async () => {
    const { api } = setup(); const close = vi.fn(); const select = vi.fn(); const ancestorKey = vi.fn();
    render(<div onKeyDown={ancestorKey}><ResourcePicker api={api} projectId="research" connected open onClose={close} onSelectResource={select}/></div>);
    await screen.findByRole('option', { name: /证据核对/ }); const input = screen.getByRole('combobox', { name: '搜索可用资源' }); const originalActive = input.getAttribute('aria-activedescendant');
    fireEvent.compositionStart(input);
    for (const key of ['Escape', 'Enter', 'ArrowDown', 'ArrowUp']) fireEvent.keyDown(input, { key });
    expect(close).not.toHaveBeenCalled(); expect(select).not.toHaveBeenCalled(); expect(ancestorKey).not.toHaveBeenCalled(); expect(input).toHaveAttribute('aria-activedescendant', originalActive);
    fireEvent.compositionEnd(input); fireEvent.keyDown(input, { key: 'ArrowDown' }); expect(input.getAttribute('aria-activedescendant')).not.toBe(originalActive);
    fireEvent.keyDown(input, { key: 'Escape' }); expect(close).toHaveBeenCalledOnce();
  });

  it('shows partial native reads in the picker and replaces only the failed subset on retry', async () => {
    let available = false;
    const transport = vi.fn<typeof fetch>(async url => String(url).endsWith('/resources/local') ? json({ items: [], notices: [], checked_sources: [] }) : String(url).endsWith('/resources') ? json({ items: [prompt] }) : String(url).endsWith('?limit=50') ? json({ items: [nativeTask], next_after: null }) : available ? json(nativeTask) : error('storage_unavailable', 503));
    const api = new ApiClient('token', transport); render(<ResourcePicker api={api} projectId="research" connected open onClose={vi.fn()} onSelectResource={vi.fn()}/>);
    await screen.findByText(/1 项任务的工具记录未能读取/); expect(screen.getByRole('option', { name: /证据核对/ })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'MCP' })); expect(screen.getByText('部分来源尚未完整读取。')).toBeVisible(); expect(screen.getByText('已读取内容中没有匹配项')).toBeVisible();
    fill('搜索可用资源', 'native-docs'); expect(screen.getByText('已读取内容中没有匹配项')).toBeVisible(); expect(screen.queryByText('没有匹配的资源')).not.toBeInTheDocument();
    available = true; fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await screen.findByRole('option', { name: /native-docs/ }); expect(screen.queryByText(/1 项任务的工具记录未能读取/)).not.toBeInTheDocument();
  });

  it('keeps a failed or truncated Skill report visible with its source', async () => {
    const current = structuredClone(nativeTask); const attempt = current.runs[0].tool_evidence!.attempts[0]; attempt.runtime = 'pi'; attempt.mcp = null;
    attempt.skills = { source: 'pi_get_commands', coverage: 'command_catalog', observed_at_ms: 2, status: 'reported', entries: [{ name: 'evidence-review', scope: 'project', origin: 'top-level' }], truncated: true };
    const transport = vi.fn<typeof fetch>(async url => String(url).endsWith('/resources/local') ? json({ items: [], notices: [], checked_sources: [] }) : String(url).endsWith('/resources') ? json({ items: [] }) : String(url).endsWith('?limit=50') ? json({ items: [current], next_after: null }) : json(current));
    const api = new ApiClient('token', transport); render(<ResourcePicker api={api} projectId="research" connected open onClose={vi.fn()} onSelectResource={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: 'Skills' })); await screen.findByText(/pi：Skills 目录报告已截断/); expect(screen.getByRole('option', { name: /evidence-review/ })).toBeVisible();
    attempt.skills = { source: 'pi_get_commands', coverage: 'command_catalog', observed_at_ms: 3, status: 'failed', reason: 'timeout' };
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await screen.findByText(/pi：Skills 查询超时/); expect(screen.getByText('部分来源尚未完整读取。')).toBeVisible(); expect(screen.getByText('已读取内容中没有匹配项')).toBeVisible(); expect(screen.queryByText('还没有可选择的资源')).not.toBeInTheDocument();
  });
});
