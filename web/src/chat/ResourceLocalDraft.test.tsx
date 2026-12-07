import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import type { ResourceReceipt, ResourceView } from '../resources/types';
import { chatBackend, project } from '../test/chatFixtures';
import { json } from '../test/fixtures';

afterEach(() => vi.unstubAllGlobals());

async function enter(id: string, initial: ResourceView[] = []) {
  const b = chatBackend(project({ project_id: id, coordinator: { instance_id: 'claude-one', session_id: null } }));
  const original = b.transport.getMockImplementation()!; let items = initial; const imports: unknown[] = [];
  const local = { local_id: 'local-docs', kind: 'mcp', name: '本机文献', description: '参考资料核对', sources: [{ agent_id: 'codex', label: 'Codex CLI', path: 'C:/fixture/.codex/config.toml' }], state: 'configured', transport: 'stdio', importable: true, import_note: null };
  const definition = { kind: 'mcp' as const, name: local.name, description: local.description, transport: 'stdio' as const, command: 'node', url: null, args: [], env: {}, headers: {} };
  b.transport.mockImplementation(async (input, init) => {
    const path = new URL(String(input), 'http://localhost').pathname; const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    if (path === '/api/v1/agent-config/resources') return json({ items });
    if (path.endsWith('/resources/local')) return json({ items: [local], notices: [], checked_sources: [] });
    if (path.endsWith('/resources/local/preview')) return json({ preview_id: 'local-preview', local_id: local.local_id, resource_id: body.resource_id, definition, sources: local.sources });
    if (path.endsWith('/resources/local/import')) {
      imports.push(body); items = [...items, { resource_id: body.resource_id, version: '3', updated_at_ms: 1, definition }];
      const receipt: ResourceReceipt = { command_id: body.command_id, resource: { resource_id: body.resource_id, version: '3', name: local.name, kind: 'mcp' }, deleted_id: null }; return json(receipt);
    }
    return original(input, init);
  });
  const user = userEvent.setup(); saveToken('key'); render(<App/>);
  await screen.findByRole('button', { name: '对话工具' });
  await waitFor(() => expect(screen.getByRole('button', { name: '添加内容' })).toBeEnabled());
  return { ...b, imports, user, input: screen.getByRole('textbox', { name: '发送给主控的消息' }) as HTMLTextAreaElement };
}

function openResourcePicker() {
  fireEvent.click(screen.getByRole('button', { name: '添加内容' }));
  fireEvent.click(screen.getByRole('menuitem', { name: '技能与资源' }));
  fireEvent.click(screen.getByRole('button', { name: '打开资源库' }));
}

it('imports a local source from a slash, adds its exact version and preserves the authored draft without sending', async () => {
  const b = await enter('local-resource-draft');
  fireEvent.change(b.input, { target: { value: '原有说明  后续要求\n  保留空格' } }); b.input.focus();
  fireEvent.change(b.input, { target: { value: '原有说明 / 后续要求\n  保留空格', selectionStart: 6, selectionEnd: 6 } });
  fireEvent.click(await screen.findByRole('option', { name: /打开资源库/ }));
  const picker = await screen.findByRole('dialog', { name: '选择资源' });
  fireEvent.change(within(picker).getByRole('combobox', { name: '搜索可用资源' }), { target: { value: '本机文献' } });
  fireEvent.click(await within(picker).findByRole('option', { name: /本机文献.*Codex CLI/ }));
  fireEvent.click(await screen.findByRole('button', { name: '确认导入并加入草稿' }));
  await screen.findByText('本机文献 · v3 · 使用提议');
  await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  expect(b.input).toHaveValue('原有说明  后续要求\n  保留空格');
  await waitFor(() => expect(b.input).toHaveFocus()); expect(b.input.selectionStart).toBe(b.input.value.length);
  expect(b.imports).toHaveLength(1); expect(b.state.messages).toHaveLength(0); expect(b.state.project.authorization.model_calls).toBe(false);
  expect(b.transport.mock.calls.filter(([path, init]) => init?.method && init.method !== 'GET' && String(path) !== '/api/v1/app/update/check').map(([path]) => path)).toEqual(['/api/v1/projects/local-resource-draft/open', '/api/v1/agent-config/resources/local/preview', '/api/v1/agent-config/resources/local/import']);
  fireEvent.click(screen.getByRole('button', { name: '移除资源提议：本机文献' }));
});

it('keeps the actual ProjectChat picker open at the 16 proposal limit and leaves text intact', async () => {
  const resources: ResourceView[] = Array.from({ length: 17 }, (_, index) => ({ resource_id: `fixture-mcp-${index}`, version: '1', updated_at_ms: 1, definition: { kind: 'mcp', name: `来源 ${index}`, description: '', transport: 'stdio', command: 'node', url: null, args: [], env: {}, headers: {} } }));
  const b = await enter('local-resource-limit', resources); fireEvent.change(b.input, { target: { value: '保留我的研究目标' } });
  for (let index = 0; index < 16; index++) {
    openResourcePicker();
    const listbox = screen.getByRole('listbox', { name: '资源搜索结果' });
    fireEvent.click(await within(listbox).findByRole('option', { name: new RegExp(`^来源 ${index}\\s+`) }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  }
  openResourcePicker();
  const listbox = screen.getByRole('listbox', { name: '资源搜索结果' });
  fireEvent.click(await within(listbox).findByRole('option', { name: /^来源 16\s+/ }));
  expect(screen.getByRole('dialog', { name: '选择资源' })).toBeVisible();
  expect(screen.getByRole('alert')).toHaveTextContent('每条消息最多附 16 个资源提议');
  expect(b.input).toHaveValue('保留我的研究目标'); expect(b.state.messages).toHaveLength(0);
  fireEvent.click(screen.getByRole('button', { name: '关闭对话框' }));
  for (const remove of screen.getAllByRole('button', { name: /移除资源提议：来源/ })) fireEvent.click(remove);
}, 30000);
