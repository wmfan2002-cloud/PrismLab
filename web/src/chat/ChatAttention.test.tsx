import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { chatBackend, project } from '../test/chatFixtures';
import type { ProjectSnapshot } from './types';
import ProjectChat from './ProjectChat';

afterEach(() => vi.unstubAllGlobals());
type Request = { id: number; kind: 'questions' | 'approvals' | 'recoveries' | 'all' };
const pending = { id: 'pending-current', task_id: null, question: '本对话仍未答的问题', answer: null };
let projectSeq = 0;
function setup(overrides: Partial<ProjectSnapshot> = {}) {
  const initial = project({ project_id: `project-attention-${++projectSeq}`, coordinator: { instance_id: 'codex-one', session_id: 'owned-session' }, pending_questions: [pending],
    authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 1 }, available_actions: ['send'], ...overrides });
  const backend = chatBackend(initial); backend.state.instances = backend.state.instances.map(item => ({ ...item, availability: 'available' }));
  const api = new ApiClient('key');
  const callbacks = { onSnapshot: vi.fn(), onConnected: vi.fn(), onFailure: vi.fn(), onTaskManagement: vi.fn(), onNavigationLock: vi.fn() };
  function Harness({ request, visible = true, locked = false, connected = true }: { request?: Request; visible?: boolean; locked?: boolean; connected?: boolean }) {
    const [draft, setDraft] = useState('');
    return <ProjectChat api={api} initialProject={initial} connected={connected} draft={draft} onDraft={setDraft} {...callbacks} visible={visible} interactionLocked={locked} attentionRequest={request}/>;
  }
  const view = render(<Harness/>);
  return { ...backend, ...view, api, Harness };
}

it('waits for the target conversation to be visible, connected and unlocked, then consumes each request only once', async () => {
  const state = setup(); await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toBeEnabled());
  if (screen.queryByRole('region', { name: '回答主控问题' })) fireEvent.click(screen.getByRole('button', { name: '收起' }));
  const request: Request = { id: 1, kind: 'questions' };
  state.rerender(<state.Harness request={request} visible={false}/>);
  expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
  state.rerender(<state.Harness request={request} locked/>);
  expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
  state.rerender(<state.Harness request={request} connected={false}/>);
  expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
  state.rerender(<state.Harness request={request}/>);
  expect(await screen.findByRole('region', { name: '回答主控问题' })).toHaveTextContent(pending.question);
  fireEvent.change(screen.getByRole('textbox', { name: '你的答复' }), { target: { value: '尚未提交' } });
  fireEvent.click(screen.getByRole('button', { name: '收起' }));
  state.rerender(<state.Harness request={{ ...request }}/>);
  expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
  state.rerender(<state.Harness request={{ id: 2, kind: 'questions' }}/>);
  expect(screen.getByRole('textbox', { name: '你的答复' })).toHaveValue('尚未提交');
});

it('waits for an in-flight command before consuming attention without cancelling or replacing the command', async () => {
  const state = setup(); await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toBeEnabled());
  if (screen.queryByRole('region', { name: '回答主控问题' })) fireEvent.click(screen.getByRole('button', { name: '收起' }));
  let resolve!: (value: ProjectSnapshot) => void;
  const send = vi.spyOn(state.api, 'sendMessage').mockReturnValue(new Promise(yes => { resolve = yes; }));
  fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '独立普通消息' } });
  fireEvent.click(screen.getByRole('button', { name: '发送消息' }));
  state.rerender(<state.Harness request={{ id: 3, kind: 'questions' }}/>);
  expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
  await act(async () => resolve({ ...state.state.project, version: '2' }));
  expect(await screen.findByRole('region', { name: '回答主控问题' })).toHaveTextContent(pending.question);
  expect(send).toHaveBeenCalledOnce();
});

it('opens the existing attention view when no matching pending question remains instead of reopening historical questions', async () => {
  const state = setup({ pending_questions: [], question_history: [{ ...pending, answer: '已答', instance_id: 'codex-one', run_id: null, revision: null, dependent_work: null, answered_by: 'user', answers: [] }] });
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toBeEnabled());
  expect(screen.queryByRole('button', { name: '关闭右栏' })).not.toBeInTheDocument();
  state.rerender(<state.Harness request={{ id: 4, kind: 'questions' }}/>);
  expect(screen.getByRole('button', { name: '关闭右栏' })).toBeVisible();
  expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
  expect(screen.queryByRole('dialog', { name: '问题与答复' })).not.toBeInTheDocument();
});

it('opens the existing recovery dialog for recovery attention', async () => {
  const state = setup({ pending_questions: [], recovery: { session_id: 'owned-session', reason: '原会话结果待核对', available: true }, available_actions: ['recover'] });
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toBeEnabled());
  state.rerender(<state.Harness request={{ id: 5, kind: 'recoveries' }}/>);
  expect(await screen.findByRole('dialog', { name: '恢复主控原生会话' })).toBeVisible();
});
