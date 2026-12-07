import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { instances, worker } from '../test/chatFixtures';
import { material } from '../test/materialFixtures';
import MaterialWorkspace from './MaterialWorkspace';
import type { MaterialView, PublishedMaterial } from './types';

function backend(values = [material()], conversationId: string | null = 'team-b') {
  const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { 'Content-Type': 'application/json' } });
  const scopeRoot = `/api/v1/projects/p${conversationId ? `/conversations/${conversationId}` : ''}`;
  const prefix = `${scopeRoot}/materials`;
  const publish = vi.fn<(body: { command_id: string; version: string }) => Promise<Response>>().mockImplementation(async body => json({ publication_id: 'publication-one', project_id: 'p', source_conversation_id: conversationId ?? 'default', source_conversation_name: '方法验证', published_at_ms: '1793332800000', material: values.find(value => value.version === body.version)! } satisfies PublishedMaterial));
  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const url = new URL(String(input), 'http://localhost'); const path = url.pathname;
    if (path === `${scopeRoot}/conventions`) return json({ conversation_id: conversationId ?? 'default', items: [], adopted_count: 0, adopted_utf8_bytes: 0, max_conventions: 12, max_convention_utf8_bytes: 16384, max_adopted_utf8_bytes: 65536 });
    if (path === `${scopeRoot}/material-comments`) return json({ material: { material_id: url.searchParams.get('material_id') ?? values[0].material_id, version: url.searchParams.get('version') ?? values[0].version }, latest_material_version: values.at(-1)!.latest_version, items: [], total: 0, open: 0, next_after: null, max_text_bytes: 16000 });
    if (path === prefix) return json({ items: values.slice(-1), total: 1, next_after: null });
    if (path === `${prefix}/${values[0].material_id}/versions`) return json({ items: values, total: values.length, next_after: null });
    if (path === `${prefix}/${values[0].material_id}/publish`) return publish(JSON.parse(String(init?.body)));
    if (path === `${prefix}/${values[0].material_id}`) return json(values.find(value => value.version === url.searchParams.get('version')) ?? values.at(-1));
    throw new Error(`Unexpected request: ${path}`);
  });
  const root = new ApiClient('key', transport); const api = conversationId ? root.forConversation('p', conversationId) : root;
  const close = vi.fn(); const failure = vi.fn();
  return { api, transport, publish, json, close, failure, props: { api, projectId: 'p', conversationName: conversationId ? '方法验证' : undefined, connected: true, onClose: close, onFailure: failure, initial: { material_id: values[0].material_id, version: values[0].version } } };
}

describe('explicit material publication and imported provenance', () => {
  it('publishes only after confirmation and freezes the displayed saved version, not the newest version', async () => {
    const old = material({ version: '9007199254740993', latest_version: '9007199254740994' });
    const newest = material({ version: '9007199254740994', latest_version: '9007199254740994' }); const b = backend([old, newest]);
    render(<MaterialWorkspace {...b.props}/>);
    const workspace = await screen.findByRole('dialog', { name: '本对话资料' }); expect(within(workspace).getByText('方法验证')).toBeVisible();
    fireEvent.click(await screen.findByRole('button', { name: '发布此版本' })); expect(b.publish).not.toHaveBeenCalled();
    const confirmation = screen.getByRole('dialog', { name: '发布 v9007199254740993 到项目？' }); expect(confirmation).toHaveTextContent('之后编辑本对话资料，不会更新这次发布。');
    fireEvent.click(within(confirmation).getByRole('button', { name: '暂不发布' })); expect(b.publish).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '发布此版本' })); fireEvent.click(screen.getByRole('button', { name: '确认发布 v9007199254740993' }));
    expect(await screen.findByText('v9007199254740993 已发布到项目共享资料。')).toHaveAttribute('role', 'status');
    expect(b.publish).toHaveBeenCalledWith({ command_id: expect.stringMatching(/^material-publish-/), version: '9007199254740993' });
    const mutations = b.transport.mock.calls.filter(([, init]) => init?.method === 'POST'); expect(mutations).toHaveLength(1);
    expect(mutations[0][0]).toBe('/api/v1/projects/p/conversations/team-b/materials/material-plan/publish');
    expect(screen.getByRole('button', { name: '此版本已发布' })).toBeDisabled();
  });

  it('retries an uncertain publication with the same command and blocks parent close, editing and navigation', async () => {
    const b = backend(); const pin = vi.fn(); b.publish.mockRejectedValueOnce(new Error('reply lost'));
    render(<MaterialWorkspace {...b.props} onPin={pin}/>); fireEvent.click(await screen.findByRole('button', { name: '发布此版本' }));
    expect(screen.getByRole('button', { name: '固定在聊天旁' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '确认发布 v1' }));
    await screen.findByRole('alert'); const first = b.publish.mock.calls[0][0];
    for (const close of screen.getAllByRole('button', { name: '关闭对话框' })) expect(close).toBeDisabled();
    expect(screen.getByRole('button', { name: '编辑资料' })).toBeDisabled(); expect(screen.getByRole('button', { name: '返回资料列表' })).toBeDisabled(); expect(screen.getByRole('button', { name: '新建记录' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '固定在聊天旁' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '固定在聊天旁' })); expect(pin).not.toHaveBeenCalled();
    const library = screen.getByRole('complementary', { name: '本对话资料列表' }); expect(within(library).getByRole('button', { name: /研究问题与验证计划/ })).toBeDisabled();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(b.close).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); expect(await screen.findByText('v1 已发布到项目共享资料。')).toHaveAttribute('role', 'status');
    expect(b.publish.mock.calls[1][0]).toEqual(first); expect(b.publish).toHaveBeenCalledTimes(2); await waitFor(() => expect(screen.getByRole('button', { name: '关闭对话框' })).toBeEnabled());
    expect(screen.getByRole('button', { name: '固定在聊天旁' })).toBeEnabled();
  });

  it('shows a definite refusal without a success state and lets the user leave', async () => {
    const b = backend(); b.publish.mockResolvedValueOnce(b.json({ error: { code: 'not_found', message: '这个保存版本不存在。' } }, 404));
    render(<MaterialWorkspace {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '发布此版本' })); fireEvent.click(screen.getByRole('button', { name: '确认发布 v1' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('这个保存版本不存在。'); expect(screen.queryByText(/已发布到项目共享资料/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '重试原请求' })).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button', { name: '暂不发布' }));
    expect(screen.queryByRole('dialog', { name: '发布 v1 到项目？' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '关闭对话框' })).toBeEnabled();
  });

  it('does not add publication to legacy contexts and disables it when disconnected', async () => {
    const legacy = backend([material()], null); const view = render(<MaterialWorkspace {...legacy.props}/>);
    await screen.findByRole('button', { name: '编辑资料' }); expect(screen.getByRole('dialog', { name: '资料与成果' })).toBeVisible(); expect(screen.queryByRole('button', { name: '发布此版本' })).not.toBeInTheDocument(); view.unmount();
    const b = backend(); const scoped = render(<MaterialWorkspace {...b.props}/>); await screen.findByRole('button', { name: '发布此版本' }); scoped.rerender(<MaterialWorkspace {...b.props} connected={false}/>);
    expect(screen.getByRole('button', { name: '发布此版本' })).toBeDisabled(); expect(b.publish).not.toHaveBeenCalled();
  });

  it('shows imported source conversation, version and original origin without resolving foreign task IDs locally', async () => {
    const value: MaterialView = material({ material_id: 'imported-plan', origin: null, inputs: [], shared_source: { publication_id: 'publication-source', project_id: 'p', conversation_id: 'team-a', conversation_name: '证据整理', material_id: 'material-plan', version: '6', origin: { task_id: worker.task_id, run_id: worker.run_id, revision: 3 } } });
    const b = backend([value]); render(<MaterialWorkspace {...b.props} instances={instances} workers={[{ ...worker, goal: '同 ID 的本对话任务', current_goal: '同 ID 的本对话任务' }]}/>);
    fireEvent.click(await screen.findByRole('tab', { name: '版本与来源' }));
    expect(await screen.findByText('来自「证据整理」')).toBeVisible(); expect(screen.getByText('源版本 v6')).toBeVisible(); expect(screen.getByText('原始来源：任务成果 · 要求 r3 · 已关联来源运行')).toBeVisible();
    expect(screen.getByText('本对话副本，尚未关联本对话任务。')).toBeVisible(); expect(screen.queryByText('同 ID 的本对话任务')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '查看来源运行' })).not.toBeInTheDocument();
    const provenance = screen.getByText('来自「证据整理」').closest('.material-shared-source')!; fireEvent.click(within(provenance as HTMLElement).getByText('技术详情'));
    expect(within(provenance as HTMLElement).getByText(worker.task_id)).toBeVisible(); expect(within(provenance as HTMLElement).getByText(worker.run_id!)).toBeVisible();
    await waitFor(() => expect(b.transport.mock.calls.filter(([path]) => String(path).includes('/materials'))).toHaveLength(3));
    expect(b.transport.mock.calls.some(([path]) => /\/tasks\/|\/task-records\//.test(String(path)))).toBe(false);
  });
});
