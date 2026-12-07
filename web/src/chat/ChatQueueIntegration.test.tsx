import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { chatBackend, project } from '../test/chatFixtures';
import { turnView } from '../test/feedFixtures';
import ProjectChat from './ProjectChat';
import { material } from '../test/materialFixtures';
import { clickChatTool } from '../test/navigation';
import type { MaterialEvidenceRef } from '../evidence/types';
import { conversationKey } from '../conversations/presentation';
import { useDraftConnection } from '../drafts/store';

afterEach(() => vi.unstubAllGlobals());
let sequence = 0;
function setup() {
  const initial = project({ project_id: `queue-${++sequence}`, status: 'running', coordinator: { instance_id: 'codex-one', session_id: 'owned-session' },
    authorization: { native_config: true, model_calls: true, max_turns: 20, used_turns: 1 }, available_actions: ['send', 'pause', 'stop'], stoppable_scopes: [{ kind: 'coordinator' }],
    coordinator_process: { state: 'running', session_id: 'owned-session', native_confirmed: true, reason: null } });
  const backend = chatBackend(initial); backend.state.instances = backend.state.instances.map(item => ({ ...item, availability: 'available' }));
  backend.state.feed.turns = [turnView({ state: 'running', ended_at_ms: null })];
  const api = new ApiClient('key'); const onFailure = vi.fn();
  const draftVersions = new Map<string, number>();
  vi.spyOn(api, 'uiDrafts').mockResolvedValue({ project_id: initial.project_id, conversation_id: 'default', items: [] });
  vi.spyOn(api, 'saveUiDraft').mockImplementation(async (_project, body) => {
    const key = `${body.kind}:${body.key}`;
    const version = (draftVersions.get(key) ?? 0) + 1;
    draftVersions.set(key, version);
    return { project_id: initial.project_id, conversation_id: 'default', draft: { kind: body.kind, key: body.key, version: String(version), write_id: body.write_id, updated_at_ms: String(Date.now()), value: body.value } };
  });
  const callbacks = { onSnapshot: vi.fn(), onConnected: vi.fn(), onTaskManagement: vi.fn(), onNavigationLock: vi.fn() };
  function Harness({ visible = true, connected = true }: { visible?: boolean; connected?: boolean }) {
    const [draft, setDraft] = useState('');
    useDraftConnection(conversationKey(initial), api, connected, initial.name);
    return <ProjectChat api={api} initialProject={initial} connected={connected} draft={draft} onDraft={setDraft} onFailure={onFailure} {...callbacks} visible={visible}/>;
  }
  const view = render(<Harness/>);
  const sent = () => backend.transport.mock.calls.filter(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST');
  async function done(state: 'completed' | 'failed' = 'completed') {
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    backend.state.feed.turns = [turnView({ state, rev: '2' })];
    backend.state.project = { ...backend.state.project, version: '2', status: 'idle', stoppable_scopes: [], coordinator_process: { ...initial.coordinator_process!, state: 'ready' } };
    fireEvent(window, new Event('focus'));
    await waitFor(() => expect(document.querySelector('.composer-nested-shell')).not.toHaveAttribute('data-running'));
  }
  return { ...backend, ...view, Harness, sent, done, onFailure, api, initial };
}
async function queueDraft(text: string) {
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toBeEnabled());
  fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: text } });
  const add = screen.getByRole('button', { name: '加入待发送队列' });
  await waitFor(() => expect(add).toBeEnabled());
  fireEvent.click(add);
}

describe('conversation pending draft integration', () => {
  it('keeps attached evidence through queue editing and an uncertain send, using the original command on retry', async () => {
    const state = setup(); const value = material();
    const reference: MaterialEvidenceRef = { owner: { project_id: state.initial.project_id, conversation_id: 'default' }, material: { material_id: value.material_id, version: value.version }, content_digest: 'a'.repeat(64), integrity_origin: 'authoritative_inline_record', location: { kind: 'text_span', start_byte: '0', end_byte: '4' } };
    vi.spyOn(state.api, 'materials').mockResolvedValue({ items: [value], total: 1, next_after: null });
    vi.spyOn(state.api, 'material').mockResolvedValue(value); vi.spyOn(state.api, 'materialVersions').mockResolvedValue({ items: [value], total: 1, next_after: null });
    vi.spyOn(state.api, 'materialTextExcerpt').mockResolvedValue({ reference, text: '原文', start_line: 1, end_line: 1, total_lines: 1, next_cursor: null });
    await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled()); clickChatTool('资料与成果');
    const dialog = await screen.findByRole('dialog', { name: '资料与成果' }); fireEvent.click(await within(dialog).findByRole('button', { name: /研究问题与验证计划/ }));
    fireEvent.click(await within(dialog).findByRole('button', { name: '引用原文片段' })); fireEvent.click(within(dialog).getByRole('button', { name: '读取片段' })); fireEvent.click(await within(dialog).findByRole('button', { name: '附到消息' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent(value.title);
    const add = screen.getByRole('button', { name: '加入待发送队列' });
    await waitFor(() => expect(add).toBeEnabled());
    fireEvent.click(add);
    expect(screen.queryByLabelText('随消息发送的引用')).not.toBeInTheDocument(); expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('1 个引用');
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '保留普通草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' })); expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent(value.title);
    fireEvent.click(screen.getByRole('button', { name: '保存待发送草稿' })); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('保留普通草稿');
    state.state.failNextMessage = true; await state.done();
    await screen.findByRole('button', { name: '重试原请求' }); const original = state.sent()[0][1]?.body;
    expect(JSON.parse(String(original))).toMatchObject({ text: '', evidence_refs: [reference] });
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(state.sent()).toHaveLength(2)); expect(state.sent()[1][1]?.body).toBe(original);
    await waitFor(() => expect(screen.queryByRole('region', { name: '待发送草稿' })).not.toBeInTheDocument()); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('保留普通草稿');
  }, 15_000);
  it('keeps queued edits separate from the ordinary draft and restores it on save and cancel', async () => {
    const { sent } = setup(); await queueDraft('排队内容');
    const input = screen.getByLabelText('发送给主控的消息');
    fireEvent.change(input, { target: { value: '暂不发送的原草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' })); expect(input).toHaveValue('排队内容');
    fireEvent.change(input, { target: { value: '修改后的排队内容' } }); fireEvent.click(screen.getByRole('button', { name: '保存待发送草稿' }));
    expect(input).toHaveValue('暂不发送的原草稿'); expect(within(screen.getByRole('region', { name: '待发送草稿' })).getByText('修改后的排队内容')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' })); fireEvent.change(input, { target: { value: '取消这次修改' } }); fireEvent.click(screen.getByRole('button', { name: '取消编辑' }));
    expect(input).toHaveValue('暂不发送的原草稿'); expect(sent()).toHaveLength(0);
    expect(screen.getByRole('button', { name: '停止项目助手本轮' })).toBeVisible();
  });
  it('automatically submits after the observed normal end while preserving the unsubmitted draft', async () => {
    const { sent, done } = setup(); await queueDraft('结束后执行');
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '我的普通草稿' } });
    expect(sent()).toHaveLength(0); await done(); await waitFor(() => expect(sent()).toHaveLength(1));
    expect(JSON.parse(String(sent()[0][1]?.body)).text).toBe('结束后执行');
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('我的普通草稿');
    await waitFor(() => expect(screen.queryByRole('region', { name: '待发送草稿' })).not.toBeInTheDocument());
  });
  it('holds while away and on failed turns until the user explicitly continues', async () => {
    const state = setup(); await queueDraft('离开后保留');
    state.rerender(<state.Harness visible={false}/>);
    expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('返回此对话后继续发送。');
    state.rerender(<state.Harness/>);
    await state.done('failed'); await act(async () => undefined); expect(state.sent()).toHaveLength(0);
    expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('上一轮已停止或需要核对');
    fireEvent.click(screen.getByRole('button', { name: '继续队列' })); await waitFor(() => expect(state.sent()).toHaveLength(1));
  });
  it('resumes a held queue during a normal turn with an explicit waiting state, then sends only after completion', async () => {
    const state = setup(); await queueDraft('正常结束后继续');
    fireEvent.click(screen.getByRole('button', { name: '暂停队列' }));
    const resume = await screen.findByRole('button', { name: '恢复自动发送' });
    await waitFor(() => expect(resume).toBeEnabled()); fireEvent.click(resume);
    expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('本轮正常结束后自动发送。');
    expect(state.sent()).toHaveLength(0);
    await state.done(); await waitFor(() => expect(state.sent()).toHaveLength(1));
  });
  it.each(['completed', 'failed'] as const)('acknowledges only the old failed turn when continuing multiple drafts (next=%s)', async nextState => {
    const state = setup(); await queueDraft('第一条'); await queueDraft('第二条'); await state.done('failed');
    fireEvent.click(screen.getByRole('button', { name: '继续队列' }));
    await waitFor(() => expect(state.sent()).toHaveLength(1));
    await waitFor(() => expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('1 条待发送'));
    expect(screen.getByRole('region', { name: '待发送草稿' })).not.toHaveTextContent('上一轮已停止或需要核对');
    // The first successful POST still has the old failed turn in the feed. Only a later native result releases the next draft.
    state.state.messages = state.state.messages.map(message => ({ ...message, sequence: '10', delivery: 'processed', turn_id: 'turn-c2' }));
    state.state.feed.turns = [turnView({ id: 'turn-c2', order: '3', rev: '11', state: nextState })];
    state.state.project = { ...state.state.project, version: '12', status: 'idle' };
    fireEvent(window, new Event('focus'));
    if (nextState === 'completed') {
      await waitFor(() => expect(state.sent()).toHaveLength(2));
      expect(state.sent().map(([, request]) => JSON.parse(String(request?.body)).text)).toEqual(['第一条', '第二条']);
    } else {
      await waitFor(() => expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('上一轮已停止或需要核对'));
      expect(state.sent()).toHaveLength(1);
    }
  });
  it.each(['paused', 'question', 'disconnected', 'editing'] as const)('does not dismiss a real queue blocker (%s)', async blocker => {
    const state = setup(); await queueDraft('保留排队内容');
    if (blocker === 'paused' || blocker === 'question') {
      state.state.project = { ...state.state.project, version: '2', ...(blocker === 'paused'
        ? { status: 'paused' as const, available_actions: ['send', 'resume'] }
        : { pending_questions: [{ id: 'queue-question', task_id: 'task-1', question: '确认条件', answer: null, closed_reason: null }] }) };
      fireEvent(window, new Event('focus'));
      await screen.findByText(blocker === 'paused' ? '推进已暂停；恢复推进后继续发送。' : '等待问题或审批处理后继续发送。');
      fireEvent.click(screen.getByRole('button', { name: '暂停队列' }));
    } else if (blocker === 'disconnected') {
      fireEvent.click(screen.getByRole('button', { name: '暂停队列' }));
      state.rerender(<state.Harness connected={false}/>);
    } else {
      fireEvent.click(screen.getByRole('button', { name: '暂停队列' }));
      fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' }));
    }
    const queue = screen.getByRole('region', { name: '待发送草稿' }); const before = queue.textContent;
    const resume = within(queue).getByRole('button', { name: '恢复自动发送' });
    expect(resume).toBeDisabled(); fireEvent.click(resume);
    expect(queue.textContent).toBe(before); expect(state.sent()).toHaveLength(0);
  });
  it('keeps an uncertain queue submission and retries the exact command rather than creating another input', async () => {
    const state = setup(); await queueDraft('结果未知时保留'); state.state.failNextMessage = true;
    await state.done(); await screen.findByRole('button', { name: '重试原请求' });
    expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('结果未知时保留');
    const original = state.sent()[0][1]?.body; fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(state.sent()).toHaveLength(2)); expect(state.sent()[1][1]?.body).toBe(original);
    await waitFor(() => expect(screen.queryByRole('region', { name: '待发送草稿' })).not.toBeInTheDocument());
  });
});
