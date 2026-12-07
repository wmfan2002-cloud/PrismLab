import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import type { ResourceView } from '../resources/types';
import { chatBackend, project } from '../test/chatFixtures';
import { json } from '../test/fixtures';

const prompt: ResourceView = { resource_id: 'comparison', version: '3', updated_at_ms: 1, definition: { kind: 'prompt', name: '比较实验方法', description: '比较标准与实验安排', body: '请先列出比较标准。\n再核对尾标词。' } };
const body = prompt.definition.kind === 'prompt' ? prompt.definition.body : '';
afterEach(() => vi.unstubAllGlobals());

async function enter() {
  const b = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null } }));
  const original = b.transport.getMockImplementation()!;
  b.transport.mockImplementation((input, init) => new URL(String(input), 'http://localhost').pathname === '/api/v1/agent-config/resources' ? Promise.resolve(json({ items: [prompt] })) : original(input, init));
  vi.stubGlobal('innerWidth', 390); vi.stubGlobal('innerHeight', 844);
  vi.spyOn(window, 'matchMedia').mockImplementation(media => ({ media, matches: media.includes('max-width'), onchange: null, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => true }));
  const user = userEvent.setup(); saveToken('key'); render(<App/>);
  await screen.findByRole('button', { name: '比较技术路线' });
  return { ...b, user, input: screen.getByRole('textbox', { name: '发送给主控的消息' }) as HTMLTextAreaElement,
    writes: () => b.transport.mock.calls.filter(([path, init]) => init?.method && init.method !== 'GET' && String(path) !== '/api/v1/app/update/check').map(([path]) => path) };
}

async function openResourcePicker(user: ReturnType<typeof userEvent.setup>) {
  const opener = screen.getByRole('button', { name: '添加内容' });
  await user.click(opener);
  await user.click(screen.getByRole('menuitem', { name: '技能与资源' }));
  await user.click(screen.getByRole('button', { name: '打开资源库' }));
  return opener;
}

it.each(['keyboard', 'pointer'] as const)('returns focus to the appended draft after selecting a resource with %s', async interaction => {
  const b = await enter(); await b.user.click(screen.getByRole('button', { name: '比较技术路线' })); const originalDraft = b.input.value;
  b.input.setSelectionRange(2, 2);
  const opener = await openResourcePicker(b.user);
  const picker = await screen.findByRole('dialog', { name: '选择资源' }); const search = within(picker).getByRole('combobox', { name: '搜索可用资源' });
  await b.user.type(search, '尾标词'); expect(await within(picker).findByRole('option', { name: /比较实验方法/ })).toBeVisible();
  await b.user.clear(search); await b.user.type(search, '比较实验方法');
  if (interaction === 'keyboard') await b.user.keyboard('{Enter}');
  else await b.user.click(within(picker).getByRole('option', { name: /比较实验方法/ }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: '选择资源' })).not.toBeInTheDocument());
  const expected = `${originalDraft}\n${body}`; expect(b.input).toHaveValue(expected);
  await waitFor(() => expect(b.input).toHaveFocus()); expect(b.input.selectionStart).toBe(expected.length); expect(b.input.selectionEnd).toBe(expected.length);
  expect(opener).not.toHaveFocus(); expect(b.writes()).toEqual(['/api/v1/projects/project-research/open']); expect(b.state.messages).toEqual([]); expect(b.state.project.authorization.model_calls).toBe(false);
});

it('returns to the opener when resource selection is cancelled and leaves the draft intact', async () => {
  const b = await enter(); fireEvent.change(b.input, { target: { value: '保留尚未发送的内容' } });
  const opener = screen.getByRole('button', { name: '添加内容' }); await b.user.click(opener);
  expect(screen.getByRole('menu', { name: '添加内容' })).toBeVisible(); await b.user.keyboard('{Escape}');
  await waitFor(() => expect(screen.queryByRole('menu', { name: '添加内容' })).not.toBeInTheDocument());
  await waitFor(() => expect(opener).toHaveFocus()); expect(b.input).toHaveValue('保留尚未发送的内容');
  await b.user.click(b.input); await b.user.type(b.input, ' /');
  await b.user.click(await screen.findByRole('option', { name: /打开资源库/ }));
  await screen.findByRole('dialog', { name: '选择资源' }); await b.user.keyboard('{Escape}');
  await waitFor(() => expect(screen.queryByRole('dialog', { name: '选择资源' })).not.toBeInTheDocument());
  await waitFor(() => expect(b.input).toHaveFocus()); expect(b.input).toHaveValue('保留尚未发送的内容 /'); expect(b.writes()).toEqual(['/api/v1/projects/project-research/open']);
});

it('returns focus to the draft end after replacing a slash between existing text', async () => {
  const b = await enter(); fireEvent.change(b.input, { target: { value: '前文  后文' } }); b.input.focus();
  fireEvent.change(b.input, { target: { value: '前文 / 后文', selectionStart: 4, selectionEnd: 4 } });
  await b.user.click(await screen.findByRole('option', { name: /打开资源库/ }));
  const picker = await screen.findByRole('dialog', { name: '选择资源' }); await within(picker).findByRole('option', { name: /比较实验方法/ });
  await b.user.keyboard('{Enter}'); const expected = `前文 ${body} 后文`;
  await waitFor(() => expect(b.input).toHaveFocus()); expect(b.input).toHaveValue(expected); expect(b.input.selectionStart).toBe(expected.length); expect(b.input.selectionEnd).toBe(expected.length);
  expect(b.writes()).toEqual(['/api/v1/projects/project-research/open']);
});
