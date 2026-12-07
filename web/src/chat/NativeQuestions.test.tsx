import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../App';
import { ApiClient, saveToken } from '../api';
import { chatBackend, project } from '../test/chatFixtures';
import type { QuestionRecord } from './types';

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const options = ['1. 重试 — 仅同一任务', '2. 不重试 — 如实结束', '3. Type something.'];
let caseNumber = 0;
function question(): QuestionRecord {
  return { id: 'native/q', task_id: null, run_id: null, instance_id: 'claude-one', question: '请选择是否重试', answer: null, answered_by: null, answers: [], revision: null, dependent_work: null,
    native: { input: { kind: 'select', options }, response_delivery: 'pending', cancelled: false }, closed_reason: null };
}
async function start(item = question()) {
  const projectId = `project-native-${++caseNumber}`;
  vi.spyOn(ApiClient.prototype, 'uiDrafts').mockImplementation(async function (this: ApiClient, id: string) {
    return { project_id: id, conversation_id: this.conversationId ?? 'default', items: [] };
  });
  vi.spyOn(ApiClient.prototype, 'saveUiDraft').mockImplementation(async function (this: ApiClient, id: string, body) {
    return { project_id: id, conversation_id: this.conversationId ?? 'default', draft: { kind: body.kind, key: body.key, version: String(Number(body.expected_version) + 1), write_id: body.write_id, value: body.value, updated_at_ms: '1' } };
  });
  const backend = chatBackend(project({ project_id: projectId, mode: 'automatic', coordinator: { instance_id: 'claude-one', session_id: 's' }, pending_questions: [item], question_history: [item] }));
  saveToken('key'); render(<App/>);
  await screen.findByRole('heading', { name: '审查实例' });
  await screen.findByRole('region', { name: '回答主控问题' });
  await waitFor(() => expect(screen.getByLabelText('发送给主控的消息')).toBeEnabled());
  return backend;
}

it('shows the coordinator question in main chat and posts only the explicit selected option', async () => {
  const { transport } = await start();
  expect(transport.mock.calls.some(([path]) => String(path).includes('/answer'))).toBe(false);
  expect(screen.queryByRole('region', { name: '需要你的答复' })).not.toBeInTheDocument();
  expect(screen.getByLabelText('发送给主控的消息')).toBeEnabled();
  expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled();
  fireEvent.click(screen.getByLabelText(options[1])); fireEvent.click(screen.getByRole('button', { name: '提交答复' }));
  await waitFor(() => expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument());
  const call = transport.mock.calls.find(([path]) => String(path).endsWith('/questions/native%2Fq/answer'))!;
  expect(JSON.parse(String(call[1]?.body))).toEqual({ command_id: expect.any(String), text: options[1] });
});

function formQuestion(): QuestionRecord {
  return { ...question(), question: '请确认实验设置', native: { input: { kind: 'form', questions: [
    { id: 'method', header: '方法', question: '如何比较？', options: [{ label: '固定样本', description: '让不同方法可直接比较' }, { label: '全部样本', description: '检查整体分布' }], allow_other: true },
    { id: 'scope', header: '范围', question: '说明实验范围', options: null, allow_other: false },
  ] }, response_delivery: 'pending', cancelled: false } };
}

it('answers all Codex form questions explicitly and submits the exact id-to-answer transport', async () => {
  const { transport } = await start(formQuestion());
  const panel = screen.getByRole('region', { name: '回答主控问题' });
  expect(panel.querySelector('header')).toHaveTextContent('回答主控问题');
  expect(panel.querySelector('.question-inline-text')).toHaveTextContent('请确认实验设置');
  expect(panel.querySelector('.native-question-form')).toBeInTheDocument();
  expect(panel.querySelector('.question-text')).not.toBeInTheDocument();
  expect(screen.getByText('让不同方法可直接比较')).toBeVisible();
  expect(screen.getByRole('button', { name: '下一题' })).toBeEnabled();
  expect(screen.getByText('已答 0 / 2')).toBeVisible();
  fireEvent.click(screen.getByRole('radio', { name: /固定样本/ }));
  expect(screen.getByText('已答 1 / 2')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: '下一题' }));
  expect(screen.getByRole('textbox', { name: '范围' })).toHaveFocus();
  expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled();
  fireEvent.change(screen.getByRole('textbox', { name: '范围' }), { target: { value: '先核对三组输入版本' } });
  fireEvent.click(screen.getByRole('button', { name: '提交答复' }));
  await waitFor(() => expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument());
  const call = transport.mock.calls.find(([path]) => String(path).endsWith('/questions/native%2Fq/answer'))!;
  expect(JSON.parse(JSON.parse(String(call[1]?.body)).text)).toEqual({ method: ['固定样本'], scope: ['先核对三组输入版本'] });
});

it('keeps other-answer drafts while switching choices and disables a closed form without losing input', async () => {
  const item = formQuestion(); const { state, transport } = await start(item);
  fireEvent.click(screen.getByRole('radio', { name: '其他答复' }));
  expect(screen.getByText('已答 0 / 2')).toBeVisible();
  fireEvent.change(screen.getByRole('textbox', { name: '方法 · 其他答复' }), { target: { value: '固定样本' } });
  expect(screen.getByRole('radio', { name: '其他答复' })).toBeChecked();
  fireEvent.click(screen.getByRole('radio', { name: /全部样本/ }));
  expect(screen.queryByRole('textbox', { name: '方法 · 其他答复' })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('radio', { name: '其他答复' }));
  expect(screen.getByRole('textbox', { name: '方法 · 其他答复' })).toHaveValue('固定样本');
  fireEvent.click(screen.getByRole('button', { name: '下一题' }));
  fireEvent.change(screen.getByRole('textbox', { name: '范围' }), { target: { value: '仅本地已有结果' } });
  state.project = { ...state.project, version: '2', pending_questions: [], question_history: [{ ...item, closed_reason: '本轮已停止。' }] };
  fireEvent(window, new Event('focus'));
  await waitFor(() => expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled());
  expect(screen.getByRole('textbox', { name: '范围' })).toHaveValue('仅本地已有结果');
  expect(screen.getByRole('textbox', { name: '范围' })).toBeDisabled();
  expect(transport.mock.calls.some(([path]) => String(path).includes('/answer'))).toBe(false);
});

it('posts explicit cancellation separately from closing the dialog', async () => {
  const { transport } = await start();
  expect(screen.getByLabelText('发送给主控的消息')).toBeEnabled(); fireEvent.click(screen.getByRole('button', { name: '收起' }));
  expect(transport.mock.calls.some(([path]) => String(path).includes('/answer'))).toBe(false);
  fireEvent.click(await screen.findByRole('button', { name: '回答：审查实例的问题' })); fireEvent.click(screen.getByRole('button', { name: '不回答并继续' }));
  await waitFor(() => expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument());
  const call = transport.mock.calls.find(([path]) => String(path).endsWith('/questions/native%2Fq/answer'))!;
  expect(JSON.parse(String(call[1]?.body))).toEqual({ command_id: expect.any(String), cancel: true });
});

it('restores each pending question draft and form page after switching or collapsing without sending ordinary input', async () => {
  const first = formQuestion();
  const { state, transport } = await start(first);
  const second = { ...question(), id: 'native/second', question: '补充一段背景', native: { input: { kind: 'input' as const, placeholder: null }, response_delivery: 'pending' as const, cancelled: false } };
  state.project = { ...state.project, version: '2', pending_questions: [first, second], question_history: [first, second] };
  fireEvent(window, new Event('focus'));
  await waitFor(() => expect(within(screen.getByRole('region', { name: '需要你的答复' })).getByText(second.question)).toBeVisible());
  const open = (text: string) => fireEvent.click(within(screen.getByRole('region', { name: '需要你的答复' })).getByText(text).closest('button')!);
  fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '普通草稿保持独立' } });
  fireEvent.click(screen.getByRole('radio', { name: '其他答复' }));
  fireEvent.change(screen.getByRole('textbox', { name: '方法 · 其他答复' }), { target: { value: '我的方案\n分两组' } });
  fireEvent.click(screen.getByRole('button', { name: '下一题' }));
  fireEvent.change(screen.getByRole('textbox', { name: '范围' }), { target: { value: '仅本地资料\n保留原单位' } });
  open(second.question);
  fireEvent.change(screen.getByRole('textbox', { name: '你的答复' }), { target: { value: '第二题草稿\n多行' } });
  open(first.question);
  expect(screen.getByRole('textbox', { name: '范围' })).toHaveValue('仅本地资料\n保留原单位');
  expect(screen.getByText('已答 2 / 2')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: '上一题' }));
  expect(screen.getByRole('radio', { name: '其他答复' })).toBeChecked();
  expect(screen.getByRole('textbox', { name: '方法 · 其他答复' })).toHaveValue('我的方案\n分两组');
  fireEvent.click(screen.getByRole('radio', { name: /固定样本/ }));
  fireEvent.keyDown(screen.getByRole('radio', { name: /固定样本/ }), { key: 'Escape' });
  // Collapsing the first coordinator question automatically opens the second uncollapsed coordinator question with its preserved draft.
  await waitFor(() => expect(screen.getByRole('textbox', { name: '你的答复' })).toHaveValue('第二题草稿\n多行'));
  fireEvent.keyDown(screen.getByRole('textbox', { name: '你的答复' }), { key: 'Escape' });
  await waitFor(() => expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument());
  open(first.question);
  expect(screen.getByRole('radio', { name: /固定样本/ })).toBeChecked();
  fireEvent.click(screen.getByRole('radio', { name: '其他答复' }));
  expect(screen.getByRole('textbox', { name: '方法 · 其他答复' })).toHaveValue('我的方案\n分两组');
  open(second.question);
  expect(screen.getByRole('textbox', { name: '你的答复' })).toHaveValue('第二题草稿\n多行');
  expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('普通草稿保持独立');
  expect(transport.mock.calls.some(([path]) => String(path).endsWith('/answer') || String(path).endsWith('/send'))).toBe(false);
});

it('uses the latest snapshot to disable an open question while preserving its answer draft', async () => {
  const { state, transport } = await start();
  fireEvent.click(screen.getByLabelText(options[0]));
  state.project = { ...state.project, version: '2', pending_questions: [], question_history: [{ ...question(), closed_reason: '用户已停止本轮。' }] };
  fireEvent(window, new Event('focus'));
  await waitFor(() => expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled());
  expect(screen.getByLabelText(options[0])).toBeChecked();
  expect(transport.mock.calls.some(([path]) => String(path).includes('/answer'))).toBe(false);
});
