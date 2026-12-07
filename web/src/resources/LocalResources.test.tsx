import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { error, json } from '../test/fixtures';
import { useResourceBrowser } from './resourceBrowser';
import ResourceLibrary from './ResourceLibrary';
import LocalResources from './LocalResources';
import type { LocalResource, LocalResourceInventory, ResourceReceipt } from './types';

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

const source = { agent_id: 'codex', label: 'Codex', path: 'C:\\Users\\reader\\.codex\\config.toml' };
const local: LocalResource = { local_id: 'mcp-3-646f6373', kind: 'mcp', name: '本机文档', description: '', sources: [source], state: 'configured', transport: 'stdio', importable: true, import_note: null };
const inventory: LocalResourceInventory = { items: [local], notices: [], checked_sources: [source] };

function openLocalMcp() {
  fireEvent.click(screen.getByRole('button', { name: 'MCP' }));
  fireEvent.click(screen.getByRole('button', { name: /^本机已有/ }));
}

function setup(options: { stale?: boolean; lost?: boolean } = {}) {
  let saved = false; let previewCount = 0; let lost = options.lost; const requests: { path: string; body: any }[] = [];
  let receipt: ResourceReceipt | null = null;
  const definition = { kind: 'mcp' as const, name: local.name, description: '', transport: 'stdio' as const, command: 'node', url: null, args: ['••••••••'], env: { KEY: '••••••••' }, headers: {} };
  const fetcher = vi.fn<typeof fetch>(async (input, init) => {
    const path = String(input); const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    requests.push({ path, body });
    if (path === '/api/v1/agent-config/resources') return json({ items: saved ? [{ resource_id: receipt!.resource!.resource_id, version: '1', updated_at_ms: 1, definition }] : [] });
    if (path.endsWith('/resources/builtin')) return json({ skills: [], mcp: [], routing: { mcp_allowed: [], skills_off: [], native_mcp_on_demand: true } });
    if (path.endsWith('/resources/routing')) return json({ mcp_allowed: [], skills_off: [], native_mcp_on_demand: true });
    if (path.endsWith('/resources/local')) return json(inventory);
    if (path.endsWith('/resources/local/preview')) { previewCount += 1; return json({ preview_id: `preview-${previewCount}`, local_id: local.local_id, resource_id: body.resource_id, definition, sources: [source] }); }
    if (path.endsWith('/resources/local/import')) {
      if (options.stale && previewCount === 1) return error('preview_stale', 409);
      saved = true; receipt = { command_id: body.command_id, resource: { resource_id: body.resource_id, name: definition.name, kind: 'mcp', version: '1' }, deleted_id: null };
      if (lost) { lost = false; throw new TypeError('connection lost'); }
      return json(receipt);
    }
    if (path.includes('/resources/operations/')) return receipt ? json(receipt) : error('not_found', 404);
    if (path.endsWith('/task-records?limit=50')) return json({ items: [], next_after: null });
    throw new Error(`unexpected ${path}`);
  });
  return { api: new ApiClient('test', fetcher), requests };
}

describe('local resource discovery and import', () => {
  it('reads the machine inventory without opening a project and keeps original locations visible', async () => {
    const { api, requests } = setup(); render(<ResourceLibrary api={api} connected/>);
    openLocalMcp();
    const openDetail = await screen.findByRole('button', { name: `查看 ${local.name} 详情` });
    const row = openDetail.closest('li')!;
    expect(row).toHaveTextContent('Codex'); expect(row).toHaveTextContent('已配置');
    expect(within(row).getByRole('button', { name: '导入' })).toBeEnabled();
    fireEvent.click(openDetail);
    const dialog = screen.getByRole('dialog', { name: local.name });
    expect(dialog).toHaveTextContent(source.path);
    expect(within(dialog).getByRole('button', { name: '导入资源库' })).toBeEnabled();
    expect(requests.filter(request => request.body)).toEqual([]);
  });

  it('imports only after the summary and keeps secrets out of request bodies and page', async () => {
    const { api, requests } = setup(); render(<ResourceLibrary api={api} connected/>);
    openLocalMcp();
    fireEvent.click(await screen.findByRole('button', { name: '导入' }));
    await screen.findByRole('region', { name: '本机资源导入摘要' });
    expect(requests.filter(request => request.path.endsWith('/local/import'))).toHaveLength(0);
    fireEvent.click(await screen.findByRole('button', { name: '确认导入资源库' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    const saved = within(screen.getByRole('region', { name: 'PrismLab 资源库' }));
    await saved.findByRole('button', { name: `查看 ${local.name} 详情` });
    await waitFor(() => expect(saved.queryByText('正在读取…')).not.toBeInTheDocument());
    const write = requests.find(request => request.path.endsWith('/local/import'))!;
    expect(write.body.confirmed).toBe(true); expect(Object.keys(write.body).sort()).toEqual(['command_id', 'confirmed', 'preview_id', 'resource_id']);
  });

  it('requires a fresh preview when the native source changed', async () => {
    const { api, requests } = setup({ stale: true }); render(<ResourceLibrary api={api} connected/>);
    openLocalMcp(); fireEvent.click(await screen.findByRole('button', { name: '导入' }));
    fireEvent.click(await screen.findByRole('button', { name: '确认导入资源库' }));
    fireEvent.click(await screen.findByRole('button', { name: '重新读取摘要' }));
    fireEvent.click(await screen.findByRole('button', { name: '确认导入资源库' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(requests.filter(request => request.path.endsWith('/local/preview'))).toHaveLength(2);
  });

  it('reconciles a lost import reply without submitting a second copy', async () => {
    const { api, requests } = setup({ lost: true }); render(<ResourceLibrary api={api} connected/>);
    openLocalMcp(); fireEvent.click(await screen.findByRole('button', { name: '导入' }));
    fireEvent.click(await screen.findByRole('button', { name: '确认导入资源库' }));
    fireEvent.click(await screen.findByRole('button', { name: '核对原请求' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(requests.filter(request => request.path.endsWith('/local/import'))).toHaveLength(1);
  });

  it('searches full inventories before limiting rows and explains native-only packages', () => {
    const items: LocalResource[] = Array.from({ length: 45 }, (_, index) => ({ ...local, kind: 'skill', name: `Skill ${index}`, local_id: `skill-${index}` }));
    items[44] = { ...items[44], name: '脚本工具', importable: false, import_note: 'native_skill_required' };
    const props = { kind: 'skill' as const, inventory: { ...inventory, items }, loading: false, connected: true, onReload: vi.fn(), onImport: vi.fn() };
    const view = render(<LocalResources {...props} query=""/>);
    expect(screen.getAllByRole('listitem')).toHaveLength(16);
    expect(screen.getByText('1–16 / 45')).toBeVisible();
    view.rerender(<LocalResources {...props} query="脚本"/>);
    const openDetail = screen.getByRole('button', { name: '查看 脚本工具 详情' });
    expect(openDetail).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '导入' })).not.toBeInTheDocument();
    fireEvent.click(openDetail);
    expect(screen.getByText(/包含脚本或其他附件/)).toBeVisible();
    expect(screen.queryByRole('button', { name: '导入资源库' })).not.toBeInTheDocument();
  });

  it('keeps long instruction files visible and explains the import limit at the item', () => {
    const item: LocalResource = { ...local, kind: 'skill', name: 'Long reference', importable: false, import_note: 'skill_entry_too_large' };
    render(<LocalResources kind="skill" query="" inventory={{ ...inventory, items: [item] }} loading={false} connected onReload={vi.fn()} onImport={vi.fn()}/>);
    const openDetail = screen.getByRole('button', { name: '查看 Long reference 详情' });
    expect(openDetail).toBeVisible();
    expect(screen.queryByText(/尚未.*发现/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '导入' })).not.toBeInTheDocument();
    fireEvent.click(openDetail);
    expect(screen.getByText(/SKILL.md 超过当前文本包的 64 KiB 导入上限/)).toBeVisible();
    expect(screen.queryByRole('button', { name: '导入资源库' })).not.toBeInTheDocument();
  });
});
