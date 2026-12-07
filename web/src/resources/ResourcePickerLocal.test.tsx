import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { error, json } from '../test/fixtures';
import ResourcePicker from './ResourcePicker';
import type { LocalResource, ResourceReceipt, ResourceSelectionResult, ResourceView } from './types';

const codex: LocalResource = { local_id: 'local-codex-docs', kind: 'mcp', name: '文档检索', description: '核对接口说明', sources: [{ agent_id: 'codex', label: 'Codex CLI', path: 'C:/Users/research/.codex/config.toml' }], state: 'configured', transport: 'stdio', importable: true, import_note: null };
const claude: LocalResource = { ...codex, local_id: 'local-claude-docs', sources: [{ agent_id: 'claude', label: 'Claude Code', path: 'C:/Users/research/.claude.json' }] };
const native: LocalResource = { ...codex, local_id: 'local-native-skill', kind: 'skill', name: '统计脚本', description: '完整实验分析', importable: false, import_note: 'native_skill_required' };
const definition: ResourceView['definition'] = { kind: 'mcp', name: codex.name, description: codex.description, transport: 'stdio', command: 'node', url: null, args: ['••••••••'], env: {}, headers: {} };

function setup() {
  const state = { items: [] as ResourceView[], local: [claude, codex, native], previews: [] as any[], imports: [] as any[], receipts: new Map<string, ResourceReceipt>(), loseReply: false, stale: false, wrongVersion: false, readback: null as Promise<Response> | null, requests: [] as { path: string; method: string }[] };
  const fetcher = vi.fn<typeof fetch>(async (input, init) => {
    const path = String(input); const method = init?.method ?? 'GET'; const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    state.requests.push({ path, method });
    if (path === '/api/v1/agent-config/resources') {
      if (state.items.length && state.readback) return state.readback.then(response => response.clone());
      return json({ items: state.items.map(item => state.wrongVersion ? { ...item, version: '8' } : item) });
    }
    if (path.endsWith('/resources/local')) return json({ items: state.local, notices: [], checked_sources: [] });
    if (path.endsWith('/resources/local/preview')) {
      state.previews.push(body); const resource = state.local.find(item => item.local_id === body.local_id)!;
      return json({ preview_id: `preview-${state.previews.length}`, local_id: body.local_id, resource_id: body.resource_id, definition: { ...definition, name: body.name }, sources: resource.sources });
    }
    if (path.endsWith('/resources/local/import')) {
      state.imports.push(body);
      if (state.stale) { state.stale = false; return error('preview_stale', 409); }
      let receipt = state.receipts.get(body.command_id);
      if (!receipt) {
        const preview = state.previews.at(-1);
        const item: ResourceView = { resource_id: body.resource_id, version: '7', updated_at_ms: 1, definition: { ...definition, name: preview.name } };
        state.items.push(item); receipt = { command_id: body.command_id, resource: { resource_id: item.resource_id, version: '7', name: item.definition.name, kind: 'mcp' }, deleted_id: null }; state.receipts.set(body.command_id, receipt);
      }
      if (state.loseReply) { state.loseReply = false; throw new TypeError('reply lost'); }
      return json(receipt);
    }
    if (path.includes('/resources/operations/')) return json(state.receipts.get(path.split('/').at(-1)!));
    if (path.endsWith('/task-records?limit=50')) return json({ items: [], next_after: null });
    throw new Error(`Unexpected ${method} ${path}`);
  });
  return { state, api: new ApiClient('token', fetcher).forConversation('research', 'one') };
}

async function selectLocal() {
  const search = screen.getByRole('combobox', { name: '搜索可用资源' });
  fireEvent.change(search, { target: { value: '文档 Codex' } });
  fireEvent.click(await screen.findByRole('option', { name: /文档检索.*Codex CLI/ }));
  expect(screen.getByRole('dialog', { name: '导入 MCP「文档检索」' })).toBeVisible();
}
async function confirm() {
  fireEvent.click(await screen.findByRole('button', { name: '确认导入并加入草稿' }));
}

describe('resource picker local import continuation', () => {
  it('finds local resources with an empty private library and imports the explicitly selected source', async () => {
    const { api, state } = setup(); const select = vi.fn(); const close = vi.fn();
    render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={select} onClose={close}/>);
    await screen.findByRole('option', { name: /文档检索.*Claude Code/ });
    expect(screen.queryByText('还没有可选择的资源')).not.toBeInTheDocument(); await selectLocal();
    expect(state.imports).toHaveLength(0); expect(select).not.toHaveBeenCalled(); await confirm();
    await waitFor(() => expect(select).toHaveBeenCalledOnce());
    expect(state.previews[0].local_id).toBe(codex.local_id); expect(state.imports).toHaveLength(1);
    expect(select).toHaveBeenCalledWith(expect.objectContaining({ reference: { source: 'library', kind: 'mcp', name: codex.name, resource_id: state.items[0].resource_id, version: '7' } }));
    expect(close).toHaveBeenCalledOnce(); expect(state.requests.filter(item => !['GET', 'HEAD'].includes(item.method)).map(item => item.path)).toEqual(['/api/v1/agent-config/resources/local/preview', '/api/v1/agent-config/resources/local/import']);
  });

  it('returns from cancelled import to the exact query, kind and source without writing', async () => {
    const { api, state } = setup(); const select = vi.fn(); render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={select} onClose={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: 'MCP' })); await selectLocal();
    fireEvent.click(screen.getByRole('button', { name: '返回' }));
    expect(screen.getByRole('combobox', { name: '搜索可用资源' })).toHaveValue('文档 Codex');
    expect(screen.getByRole('button', { name: 'MCP' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('option', { name: /文档检索.*Codex CLI/ })).toHaveFocus();
    expect(state.imports).toHaveLength(0); expect(select).not.toHaveBeenCalled();
  });

  it('keeps unsupported native resources visible with their actual reason and no import action', async () => {
    const { api, state } = setup(); render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={vi.fn()} onClose={vi.fn()}/>);
    fireEvent.click(await screen.findByRole('option', { name: /统计脚本/ }));
    const details = screen.getByRole('dialog', { name: '「统计脚本」的原生来源' });
    expect(within(details).getByText(/包含脚本或其他附件/)).toBeVisible();
    expect(within(details).queryByRole('button', { name: /导入/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '返回搜索' })); expect(screen.getByRole('option', { name: /统计脚本/ })).toHaveFocus();
    expect(state.requests.every(request => request.method === 'GET')).toBe(true);
  });

  it('keeps an existing resource rejection in the picker instead of closing it', async () => {
    const { api, state } = setup(); state.items = [{ resource_id: 'saved-docs', version: '7', updated_at_ms: 1, definition }];
    const close = vi.fn(); render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={() => ({ error: '草稿已有 16 个资源提议' })} onClose={close}/>);
    const savedGroup = await screen.findByRole('group', { name: /^已保存/ });
    fireEvent.click(within(savedGroup).getByRole('option', { name: /文档检索.*v7 · MCP/ }));
    expect(screen.getByRole('alert')).toHaveTextContent('草稿已有 16 个资源提议'); expect(close).not.toHaveBeenCalled();
  });

  it('retries adding a successfully imported version without importing another copy', async () => {
    const { api, state } = setup(); let blocked = true; const select = vi.fn((): ResourceSelectionResult => blocked ? { error: '草稿已有 16 个资源提议' } : undefined); const close = vi.fn();
    render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={select} onClose={close}/>);
    await selectLocal(); await confirm(); await screen.findByText('草稿已有 16 个资源提议');
    expect(screen.getByRole('status')).toHaveTextContent('已导入「文档检索」· v7'); expect(close).not.toHaveBeenCalled();
    blocked = false; fireEvent.click(screen.getByRole('button', { name: '重新核对并加入草稿' }));
    await waitFor(() => expect(close).toHaveBeenCalledOnce()); expect(state.imports).toHaveLength(1); expect(state.items).toHaveLength(1);
  });

  it('will not replace the imported version with a newer reread', async () => {
    const { api, state } = setup(); state.wrongVersion = true; const select = vi.fn();
    render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={select} onClose={vi.fn()}/>);
    await selectLocal(); await confirm(); await screen.findByText(/保存的版本暂不可读取/); expect(select).not.toHaveBeenCalled();
    state.wrongVersion = false; fireEvent.click(screen.getByRole('button', { name: '重新核对并加入草稿' }));
    await waitFor(() => expect(select).toHaveBeenCalledOnce()); expect(select.mock.calls[0][0].reference.version).toBe('7'); expect(state.imports).toHaveLength(1);
  });

  it('reconciles a lost import reply before adding the exact version', async () => {
    const { api, state } = setup(); state.loseReply = true; const select = vi.fn();
    render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={select} onClose={vi.fn()}/>);
    await selectLocal(); await confirm(); await screen.findByRole('button', { name: '核对原请求' }); expect(select).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '核对原请求' })); await waitFor(() => expect(select).toHaveBeenCalledOnce());
    expect(state.imports).toHaveLength(1);
  });

  it('rereads a changed source without accepting the stale preview', async () => {
    const { api, state } = setup(); state.stale = true; const select = vi.fn();
    render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={select} onClose={vi.fn()}/>);
    await selectLocal(); await confirm(); expect(select).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: '重新读取摘要' }));
    fireEvent.click(await screen.findByRole('button', { name: '确认导入并加入草稿' }));
    await waitFor(() => expect(select).toHaveBeenCalledOnce()); expect(state.previews).toHaveLength(2); expect(state.items).toHaveLength(1);
  });

  it('leaves the saved resource in the library when the conversation changes during readback', async () => {
    const { api, state } = setup(); let resolve!: (value: Response) => void; state.readback = new Promise(accept => { resolve = accept; });
    const oldSelect = vi.fn(); const nextSelect = vi.fn(); const close = vi.fn();
    const view = render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={oldSelect} onClose={close}/>);
    await selectLocal(); await confirm(); await waitFor(() => expect(state.items).toHaveLength(1));
    view.rerender(<ResourcePicker api={api.forConversation('research', 'two')} projectId="research" connected open onSelectResource={nextSelect} onClose={close}/>);
    resolve(json({ items: state.items }));
    const savedGroup = await screen.findByRole('group', { name: /^已保存/ });
    expect(within(savedGroup).getByRole('option', { name: /文档检索.*v7 · MCP/ })).toBeVisible();
    expect(oldSelect).not.toHaveBeenCalled(); expect(nextSelect).not.toHaveBeenCalled(); expect(close).not.toHaveBeenCalled(); expect(state.imports).toHaveLength(1);
  });

  it('reads back a committed version before refreshing the picker instead of competing for the library lock', async () => {
    const { api, state } = setup(); let resolve!: (value: Response) => void; state.readback = new Promise(accept => { resolve = accept; });
    const select = vi.fn(); render(<ResourcePicker api={api} projectId="research" connected open onSelectResource={select} onClose={vi.fn()}/>);
    await selectLocal(); await confirm(); await waitFor(() => expect(state.items).toHaveLength(1));
    await waitFor(() => expect(state.requests.filter(request => request.path === '/api/v1/agent-config/resources')).toHaveLength(2));
    expect(select).not.toHaveBeenCalled();
    resolve(json({ items: state.items })); await waitFor(() => expect(select).toHaveBeenCalledOnce());
    await waitFor(() => expect(state.requests.filter(request => request.path === '/api/v1/agent-config/resources')).toHaveLength(3));
  });
});
