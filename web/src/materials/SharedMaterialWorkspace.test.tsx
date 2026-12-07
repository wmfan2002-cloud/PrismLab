import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { Blob as NodeBlob } from 'node:buffer';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { fileMaterial, material } from '../test/materialFixtures';
import SharedMaterialWorkspace from './SharedMaterialWorkspace';
import type { PublishedMaterial } from './types';

beforeEach(() => {
  vi.stubGlobal('Blob', NodeBlob);
  vi.stubGlobal('URL', class extends URL {
    static createObjectURL = vi.fn(() => 'blob:shared-material');
    static revokeObjectURL = vi.fn();
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

function publication(overrides: Partial<PublishedMaterial> = {}): PublishedMaterial {
  return { publication_id: 'publication/a?2', project_id: 'p', source_conversation_id: 'team-a', source_conversation_name: '证据整理', published_at_ms: '1793332800000', material: fileMaterial({ version: '2', latest_version: '9' }), ...overrides };
}
type ImportBody = { command_id: string; publication_id: string; material_id: string };
function backend(initial = [publication()], conversationId: string | null = 'team-b') {
  const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { 'Content-Type': 'application/json' } });
  const state = { items: initial, contents: new Map(initial.map(item => [item.publication_id, item.material.kind === 'markdown' ? '# 发布的计划\n\n先验证已有证据。' : 'method,score\nsource-a,0.4'])), unexpected: [] as string[] };
  const list = vi.fn<() => Promise<Response>>().mockImplementation(async () => json({ items: state.items }));
  const content = vi.fn<(id: string) => Promise<Response>>().mockImplementation(async id => new Response(state.contents.get(id), { headers: { 'Content-Type': state.items.find(item => item.publication_id === id)!.material.content.media_type } }));
  const importVersion = vi.fn<(body: ImportBody) => Promise<Response>>().mockImplementation(async body => {
    const source = state.items.find(item => item.publication_id === body.publication_id)!;
    return json({ ...source.material, material_id: body.material_id, version: '1', latest_version: '1', origin: null, inputs: [], shared_source: { publication_id: source.publication_id, project_id: source.project_id, conversation_id: source.source_conversation_id, conversation_name: source.source_conversation_name, material_id: source.material.material_id, version: source.material.version, origin: source.material.origin } });
  });
  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const path = String(input);
    if (conversationId && path === `/api/v1/projects/p/conversations/${conversationId}/conventions`) return json({ conversation_id: conversationId, items: [], adopted_count: 0, adopted_utf8_bytes: 0, max_conventions: 12, max_convention_utf8_bytes: 16384, max_adopted_utf8_bytes: 65536 });
    if (path === '/api/v1/projects/p/published-materials') return list();
    if (path.startsWith('/api/v1/projects/p/published-materials/') && path.endsWith('/content')) return content(decodeURIComponent(path.split('/').at(-2)!));
    if (path === `/api/v1/projects/p/conversations/${conversationId}/material-imports`) return importVersion(JSON.parse(String(init?.body)));
    state.unexpected.push(path); return json({ error: { code: 'not_found', message: '非预期的资料请求。' } }, 404);
  });
  const root = new ApiClient('test-token', transport); const api = conversationId ? root.forConversation('p', conversationId) : root;
  const close = vi.fn(); const failure = vi.fn(); const imported = vi.fn();
  return { api, transport, state, list, content, importVersion, json, close, failure, imported, props: { api, projectId: 'p', conversationName: '方法验证', connected: true, onClose: close, onFailure: failure, onImported: imported } };
}
async function openFirst() { fireEvent.click(await within(screen.getByRole('complementary', { name: '已发布资料列表' })).findByRole('button', { name: /对照实验结果.*来自「证据整理」/ })); }

describe('shared project material workspace', () => {
  it('browses across conversations, previews and downloads the exact publication without reading private material or task APIs', async () => {
    const b = backend(); const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    render(<SharedMaterialWorkspace {...b.props}/>); await openFirst();
    expect(await screen.findByRole('cell', { name: '0.4' })).toBeVisible(); expect(screen.getByText('已发布 v2')).toBeVisible(); expect(screen.queryByText('v9')).not.toBeInTheDocument();
    expect(screen.getByText('原始来源：任务成果 · 要求 r1 · 已关联来源运行')).toBeVisible();
    expect(b.transport.mock.calls.some(([path]) => path === '/api/v1/projects/p/published-materials')).toBe(true);
    const contentRequest = b.transport.mock.calls.find(([path]) => String(path).endsWith('/content'))!;
    expect(contentRequest[0]).toBe('/api/v1/projects/p/published-materials/publication%2Fa%3F2/content'); expect(contentRequest[1]).toMatchObject({ headers: { Authorization: 'Bearer test-token' }, credentials: 'omit', signal: expect.any(AbortSignal) });
    const blob = vi.mocked(URL.createObjectURL).mock.calls[0][0] as Blob; expect(await blob.text()).toBe('method,score\nsource-a,0.4');
    fireEvent.click(screen.getByRole('button', { name: '下载此版本' })); await waitFor(() => expect(click).toHaveBeenCalledOnce()); expect(b.content).toHaveBeenCalledOnce();
    expect(b.importVersion).not.toHaveBeenCalled(); expect(b.state.unexpected).toEqual([]);
  });

  it('imports only the confirmed publication as a unique local material and hands off its exact returned version on request', async () => {
    const b = backend(); render(<SharedMaterialWorkspace {...b.props}/>); await openFirst();
    fireEvent.click(screen.getByRole('button', { name: '导入到本对话' })); expect(b.importVersion).not.toHaveBeenCalled();
    const confirm = screen.getByRole('dialog', { name: '导入 v2 到本对话？' }); expect(confirm).toHaveTextContent('将「证据整理」发布的 v2 保存到「方法验证」，作为独立资料 v1。'); expect(confirm).toHaveTextContent('不会自动修改任务输入或启动工作。');
    fireEvent.click(within(confirm).getByRole('button', { name: '确认导入 v2' })); expect(await screen.findByText('已导入到「方法验证」· 本对话 v1')).toBeVisible();
    const body = b.importVersion.mock.calls[0][0]; expect(body).toEqual({ command_id: expect.stringMatching(/^material-import-/), publication_id: 'publication/a?2', material_id: expect.stringMatching(/^material-/) }); expect(body.material_id).not.toBe('material-results');
    const mutations = b.transport.mock.calls.filter(([, init]) => init?.method === 'POST'); expect(mutations).toHaveLength(1); expect(mutations[0][0]).toBe('/api/v1/projects/p/conversations/team-b/material-imports');
    expect(b.imported).not.toHaveBeenCalled(); expect(b.close).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '查看本对话资料' })); expect(b.close).toHaveBeenCalledOnce(); expect(b.imported).toHaveBeenCalledWith(expect.objectContaining({ material_id: body.material_id, version: '1', origin: null, inputs: [], shared_source: expect.objectContaining({ conversation_id: 'team-a', version: '2', publication_id: 'publication/a?2' }) }));
    expect(b.state.unexpected).toEqual([]);
  });

  it('keeps the import payload through lost replies and authentication errors, and blocks navigation until confirmed', async () => {
    const b = backend([publication(), publication({ publication_id: 'another', source_conversation_id: 'team-c', source_conversation_name: '复现实验' })]);
    b.importVersion.mockRejectedValueOnce(new Error('reply lost')).mockResolvedValueOnce(b.json({ error: { code: 'authentication_required', message: '请重新连接。' } }, 401));
    const view = render(<SharedMaterialWorkspace {...b.props}/>); await openFirst(); fireEvent.click(screen.getByRole('button', { name: '导入到本对话' })); fireEvent.click(screen.getByRole('button', { name: '确认导入 v2' }));
    await screen.findByRole('alert'); const original = b.importVersion.mock.calls[0][0];
    for (const button of screen.getAllByRole('button', { name: '关闭对话框' })) expect(button).toBeDisabled(); expect(screen.getByRole('button', { name: '返回共享列表' })).toBeDisabled();
    expect(screen.getByRole('button', { name: /对照实验结果.*来自「复现实验」/ })).toBeDisabled(); fireEvent.keyDown(document, { key: 'Escape' }); expect(b.close).not.toHaveBeenCalled();
    view.rerender(<SharedMaterialWorkspace {...b.props} connected={false}/>); expect(screen.getByRole('button', { name: '重试原请求' })).toBeDisabled();
    view.rerender(<SharedMaterialWorkspace {...b.props}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); expect(await screen.findByText('请重新连接。')).toBeVisible(); expect(screen.getByRole('button', { name: '暂不导入' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); expect(await screen.findByText('已导入到「方法验证」· 本对话 v1')).toBeVisible();
    expect(b.importVersion.mock.calls.map(([body]) => body)).toEqual([original, original, original]); expect(screen.getByRole('button', { name: '关闭对话框' })).toBeEnabled(); expect(b.state.unexpected).toEqual([]);
  });

  it('does not replace colliding local materials after a definite conflict and generates a new ID only for a new explicit attempt', async () => {
    const b = backend(); b.importVersion.mockResolvedValueOnce(b.json({ error: { code: 'version_conflict', message: '目标资料已存在，不会覆盖。' } }, 409));
    render(<SharedMaterialWorkspace {...b.props}/>); await openFirst(); fireEvent.click(screen.getByRole('button', { name: '导入到本对话' })); fireEvent.click(screen.getByRole('button', { name: '确认导入 v2' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('目标资料已存在，不会覆盖。'); expect(screen.queryByText(/已导入到/)).not.toBeInTheDocument(); expect(b.importVersion).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '暂不导入' })); fireEvent.click(screen.getByRole('button', { name: '导入到本对话' })); fireEvent.click(screen.getByRole('button', { name: '确认导入 v2' }));
    await screen.findByText('已导入到「方法验证」· 本对话 v1'); const [first, second] = b.importVersion.mock.calls.map(([body]) => body); expect(second.material_id).not.toBe(first.material_id); expect(second.command_id).not.toBe(first.command_id); expect(second.publication_id).toBe(first.publication_id); expect(b.state.unexpected).toEqual([]);
  });

  it('keeps same-named source materials from different conversations distinct in content, selection and imported IDs', async () => {
    const second = publication({ publication_id: 'from-c', source_conversation_id: 'team-c', source_conversation_name: '复现实验' }); const b = backend([publication(), second]); b.state.contents.set('from-c', 'method,score\nsource-c,0.9');
    render(<SharedMaterialWorkspace {...b.props}/>); await openFirst(); expect(await screen.findByRole('cell', { name: 'source-a' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '导入到本对话' })); fireEvent.click(screen.getByRole('button', { name: '确认导入 v2' })); await screen.findByText('已导入到「方法验证」· 本对话 v1');
    fireEvent.click(screen.getByRole('button', { name: /对照实验结果.*来自「复现实验」/ })); expect(await screen.findByRole('cell', { name: 'source-c' })).toBeVisible(); expect(screen.queryByRole('cell', { name: 'source-a' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '导入到本对话' })); fireEvent.click(screen.getByRole('button', { name: '确认导入 v2' })); await screen.findByText('已导入到「方法验证」· 本对话 v1');
    const bodies = b.importVersion.mock.calls.map(([body]) => body); expect(bodies.map(body => body.publication_id)).toEqual(['publication/a?2', 'from-c']); expect(new Set(bodies.map(body => body.material_id)).size).toBe(2);
    expect(b.content.mock.calls.map(([id]) => id)).toEqual(['publication/a?2', 'from-c']); expect(b.state.unexpected).toEqual([]);
  });

  it('filters publication titles and source conversations, and keeps an empty search distinct from an empty project', async () => {
    const second = publication({ publication_id: 'other', source_conversation_id: 'team-c', source_conversation_name: '复现实验', material: material({ title: '另一组的验证计划' }) }); const b = backend([publication(), second]);
    render(<SharedMaterialWorkspace {...b.props}/>); await screen.findByRole('button', { name: /另一组的验证计划/ });
    fireEvent.change(screen.getByLabelText('来源对话'), { target: { value: 'team-a' } }); expect(screen.queryByRole('button', { name: /另一组的验证计划/ })).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('搜索共享资料'), { target: { value: '不存在' } }); expect(screen.getByText('没有匹配的共享资料')).toBeVisible(); expect(screen.queryByText('还没有已发布的资料')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '清除筛选' })); expect(screen.getByRole('button', { name: /另一组的验证计划/ })).toBeVisible();
  });

  it('shows catalog read errors without claiming no publications and retries without any import', async () => {
    const b = backend(); b.list.mockResolvedValueOnce(b.json({ error: { code: 'storage', message: '共享目录暂不可读。' } }, 503));
    render(<SharedMaterialWorkspace {...b.props}/>); expect(await screen.findByRole('alert')).toHaveTextContent('共享目录暂不可读。'); expect(screen.queryByText('还没有已发布的资料')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重新读取共享资料' })); await screen.findByRole('button', { name: /对照实验结果/ }); expect(b.importVersion).not.toHaveBeenCalled(); expect(b.failure).toHaveBeenCalled();
  });

  it('allows read-only project browsing without a selected conversation, and never fetches external links', async () => {
    const external = publication({ material: material({ title: '原始论文', kind: 'external_link', content: { ...material().content, preview: 'link', external_url: 'https://example.com/paper', text: null } }) }); const b = backend([external], null);
    render(<SharedMaterialWorkspace {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: /原始论文/ }));
    expect(screen.getByRole('link', { name: '打开来源' })).toHaveAttribute('href', 'https://example.com/paper'); expect(screen.queryByRole('button', { name: '导入到本对话' })).not.toBeInTheDocument(); expect(b.content).not.toHaveBeenCalled(); expect(b.importVersion).not.toHaveBeenCalled();
  });

  it('explains how to publish into an empty shared library without starting work', async () => {
    const b = backend([]); render(<SharedMaterialWorkspace {...b.props}/>);
    expect(await screen.findByText('还没有已发布的资料')).toBeVisible(); expect(screen.getByText('在本对话资料中打开一个保存版本，再选择“发布此版本”。')).toBeVisible();
    expect(screen.getByText('0 个版本')).toBeVisible(); expect(b.importVersion).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '关闭对话框' })); expect(b.close).toHaveBeenCalledOnce();
  });

  it('preserves an earlier material handoff when an imported version is published again', async () => {
    const shared_source = { publication_id: 'earlier-publication', project_id: 'p', conversation_id: 'earlier-team', conversation_name: '初始观察', material_id: 'original-source', version: '4', origin: { task_id: 'earlier-task', run_id: null, revision: 2 } };
    const source = publication({ material: fileMaterial({ origin: null, inputs: [], shared_source }) }); const b = backend([source]);
    render(<SharedMaterialWorkspace {...b.props}/>); await openFirst();
    expect(screen.getByRole('heading', { name: '此前的资料交接' })).toBeVisible(); expect(screen.getByText('来自「初始观察」')).toBeVisible(); expect(screen.getByText('源版本 v4')).toBeVisible(); expect(screen.getByText('原始来源：任务成果 · 要求 r2')).toBeVisible();
    expect(b.state.unexpected).toEqual([]); expect(b.importVersion).not.toHaveBeenCalled();
  });
});
