import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { conversationKey } from '../conversations/presentation';
import { useDraftConnection } from '../drafts/store';
import { LabActivityContext } from '../labActivity';
import { instances as fixtureInstances, project as fixtureProject, runtimeCatalog } from '../test/chatFixtures';
import { turnView } from '../test/feedFixtures';
import { error, json } from '../test/fixtures';
import ProjectChat from './ProjectChat';
import type { ProjectSnapshot, SideQuestionExchangeView } from './types';

let btwTestSeq = 0;

function createBtwBackend(initialOverrides: Partial<ProjectSnapshot> = {}) {
  btwTestSeq += 1;
  let version = 1n;
  const initial = fixtureProject({
    project_id: `project-btw-${btwTestSeq}`,
    conversation_id: `conv-btw-${btwTestSeq}`,
    conversation_name: '旁路测试对话',
    coordinator: { instance_id: 'claude-one', session_id: 'lab-session-1' },
    mode: 'automatic',
    authorization: { native_config: true, model_calls: true, max_turns: 0, used_turns: 0 },
    available_actions: ['select_coordinator', 'authorize', 'send', 'pause'],
    side_question: { available: true, supported: true, reason: null },
    side_questions: [],
    ...initialOverrides,
  });

  const state = {
    project: initial,
    instances: fixtureInstances.map(item => ({ ...item, availability: 'available' as const, detail: null })),
    messagePosts: [] as Array<{ path: string; body: unknown }>,
    sideQuestionPosts: [] as Array<{ path: string; body: { command_id: string; question: string } }>,
    nextSideQuestionError: null as { code: string; message: string; status: number } | null,
    sideQuestionGate: null as null | (() => Promise<void>),
    feedTurns: [] as ReturnType<typeof turnView>[],
    sideQuestionSeq: 0,
  };

  function bumpVersion() {
    version += 1n;
    state.project = { ...state.project, version: String(version) };
    return state.project;
  }

  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const url = new URL(String(input), 'http://localhost');
    const method = init?.method ?? 'GET';

    if (url.pathname === '/api/v1/agent-runtimes' && method === 'GET') {
      return json(runtimeCatalog);
    }
    if (url.pathname === '/api/v1/resources' && method === 'GET') {
      return json({ items: [], total: 0, next_after: null });
    }
    if (url.pathname === '/api/v1/resources/builtin' && method === 'GET') {
      return json({ skills: [], mcp: [] });
    }
    if (url.pathname === '/api/v1/resources/local' && method === 'GET') {
      return json({ items: [] });
    }
    if (url.pathname.endsWith('/agent-config/resources/routing') && method === 'GET') {
      return json({ skills: [], mcp: [], native_mcp_on_demand: true });
    }
    if (url.pathname.endsWith('/instances') && method === 'GET') {
      return json({ items: state.instances });
    }
    if (url.pathname.endsWith('/tasks') && method === 'GET') {
      return json({ items: [] });
    }
    if (url.pathname.endsWith('/sessions') && method === 'GET') {
      return json({ items: [], next_after: null });
    }
    if (url.pathname.endsWith('/team/preferences') && method === 'GET') {
      return json({ scope: 'global', effective: {}, global: {}, override_preferences: null });
    }
    if (url.pathname.includes('/agent-models/') && method === 'GET') {
      return json({ runtime: 'claude', default_model: 'claude-sonnet', models: [] });
    }
    if (url.pathname.endsWith('/feed/stream') && method === 'GET') {
      return error('stream_unavailable', 404);
    }
    if (url.pathname.endsWith('/feed') && method === 'GET') {
      return json({ rev: '0', more: false, messages: [], activities: [], turns: state.feedTurns, runs: [], history_before: null });
    }
    if (url.pathname.endsWith('/side-questions') && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}')) as { command_id: string; question: string };
      state.sideQuestionPosts.push({ path: url.pathname, body });
      if (state.sideQuestionGate) {
        const gate = state.sideQuestionGate;
        state.sideQuestionGate = null;
        await gate();
      }
      if (state.nextSideQuestionError) {
        const failure = state.nextSideQuestionError;
        state.nextSideQuestionError = null;
        return new Response(
          JSON.stringify({ error: { code: failure.code, message: failure.message } }),
          { status: failure.status, headers: { 'Content-Type': 'application/json' } },
        );
      }
      state.sideQuestionSeq += 1;
      const entry: SideQuestionExchangeView = {
        id: `sq-${state.sideQuestionSeq}`,
        command_id: body.command_id,
        question: body.question,
        answer: null,
        status: 'asking',
        error: null,
        asked_at_ms: Date.UTC(2026, 10, 27, 10, 0, state.sideQuestionSeq),
        answered_at_ms: null,
      };
      state.project = {
        ...bumpVersion(),
        side_questions: [...(state.project.side_questions ?? []), entry],
      };
      return json(state.project);
    }
    if (url.pathname.endsWith('/messages') && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}'));
      state.messagePosts.push({ path: url.pathname, body });
      return json(bumpVersion());
    }
    if (
      (url.pathname === `/api/v1/projects/${encodeURIComponent(state.project.project_id)}`
        || url.pathname === `/api/v1/projects/${encodeURIComponent(state.project.project_id)}/conversations/${encodeURIComponent(state.project.conversation_id ?? 'default')}`)
      && method === 'GET'
    ) {
      return json(state.project);
    }
    return error('not_found', 404);
  });

  function resolveSideQuestion(commandId: string, answer: string) {
    state.project = {
      ...bumpVersion(),
      side_questions: (state.project.side_questions ?? []).map(item => (
        item.command_id === commandId
          ? { ...item, status: 'answered', answer, answered_at_ms: item.asked_at_ms === null ? null : item.asked_at_ms + 1200 }
          : item
      )),
    };
  }

  return { state, transport, resolveSideQuestion };
}

function renderProjectChat(
  initialProject: ProjectSnapshot,
  transport: typeof fetch,
  options?: { withDraftConnection?: boolean },
) {
  const api = new ApiClient('test-token', transport, initialProject.project_id, initialProject.conversation_id);
  const onSnapshot = vi.fn();

  function Harness() {
    const [draft, setDraft] = useState('');
    useDraftConnection(
      options?.withDraftConnection ? conversationKey(initialProject) : undefined,
      api,
      Boolean(options?.withDraftConnection),
      initialProject.name,
    );
    return (
      <LabActivityContext.Provider value={{ active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() }}>
        <ProjectChat
          api={api}
          initialProject={initialProject}
          connected
          draft={draft}
          onDraft={(next, expected) => setDraft(current => (expected !== undefined && current !== expected ? current : next))}
          onSnapshot={onSnapshot}
          onFailure={vi.fn()}
          onConnected={vi.fn()}
          onTaskManagement={vi.fn()}
          onNavigationLock={vi.fn()}
        />
      </LabActivityContext.Provider>
    );
  }

  const view = render(<Harness />);
  return { ...view, onSnapshot, api };
}

beforeEach(() => {
  vi.spyOn(ApiClient.prototype, 'uiDrafts').mockImplementation(async function (this: ApiClient, id: string) {
    return { project_id: id, conversation_id: this.conversationId ?? 'default', items: [] };
  });
  vi.spyOn(ApiClient.prototype, 'saveUiDraft').mockImplementation(async function (this: ApiClient, id: string, body) {
    return {
      project_id: id,
      conversation_id: this.conversationId ?? 'default',
      draft: {
        kind: body.kind,
        key: body.key,
        version: String(Number(body.expected_version) + 1),
        write_id: body.write_id,
        value: body.value,
        updated_at_ms: '1',
      },
    };
  });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('ProjectChat /btw read-only side questions', () => {
  it('intercepts /btw in the main composer, posts to /side-questions (never /messages), and updates asking -> answered', async () => {
    const { state, transport, resolveSideQuestion } = createBtwBackend();
    renderProjectChat(state.project, transport);

    const composer = await screen.findByLabelText('发送给主控的消息');
    await waitFor(() => expect(screen.getByRole('button', { name: '旁路提问 (/btw)' })).toHaveAttribute('aria-expanded', 'false'));

    fireEvent.change(composer, { target: { value: '/btw 当前进度如何' } });
    fireEvent.click(screen.getByLabelText('发送消息'));

    await waitFor(() => expect(state.sideQuestionPosts).toHaveLength(1));
    expect(state.messagePosts).toHaveLength(0);
    expect(state.sideQuestionPosts[0].path).toMatch(/\/side-questions$/);
    expect(state.sideQuestionPosts[0].body.question).toBe('当前进度如何');
    expect(composer).toHaveValue('');

    const card = screen.getByRole('region', { name: '旁路提问' });
    expect(card).toBeVisible();
    expect(within(card).getByText('当前进度如何')).toBeVisible();
    expect(within(card).getByText('等待回答…')).toBeVisible();
    expect(screen.getByRole('button', { name: '旁路提问 (/btw)' })).toHaveAttribute('aria-expanded', 'true');

    resolveSideQuestion(state.sideQuestionPosts[0].body.command_id, '已完成模型对比，正在汇总指标。');

    await waitFor(
      () => expect(within(card).getByText('已完成模型对比，正在汇总指标。')).toBeVisible(),
      { timeout: 4000 },
    );
    expect(within(card).queryByText('等待回答…')).not.toBeInTheDocument();
    expect(state.messagePosts).toHaveLength(0);
  });

  it('opens the card with side_question.reason and preserves draft when /btw is unavailable', async () => {
    const reason = '当前主控运行时不支持强制无工具的旁路提问。';
    const { state, transport } = createBtwBackend({
      status: 'paused',
      available_actions: ['resume', 'authorize'],
      side_question: { available: false, supported: true, reason },
    });
    renderProjectChat(state.project, transport);

    const composer = await screen.findByLabelText('发送给主控的消息');
    fireEvent.change(composer, { target: { value: '/btw 现在改了哪些文件？' } });
    fireEvent.click(screen.getByLabelText('发送消息'));

    const card = await screen.findByRole('region', { name: '旁路提问' });
    expect(card).toBeVisible();
    expect(within(card).getByText(reason)).toBeVisible();
    expect(within(card).getByRole('textbox', { name: '旁路提问内容' })).toBeDisabled();
    expect(composer).toHaveValue('/btw 现在改了哪些文件？');
    expect(state.messagePosts).toHaveLength(0);
    expect(state.sideQuestionPosts).toHaveLength(0);
  });

  it('opens the card and clears bare /btw without sending to main chat', async () => {
    const { state, transport } = createBtwBackend();
    renderProjectChat(state.project, transport);

    const composer = await screen.findByLabelText('发送给主控的消息');
    fireEvent.change(composer, { target: { value: '  /btw  ' } });
    fireEvent.keyDown(composer, { key: 'Enter' });

    const card = await screen.findByRole('region', { name: '旁路提问' });
    expect(card).toBeVisible();
    expect(composer).toHaveValue('');
    expect(state.messagePosts).toHaveLength(0);
    expect(state.sideQuestionPosts).toHaveLength(0);
  });

  it('toggles BtwSideQuestionCard from the composer toolbar and submits while coordinator is busy', async () => {
    const { state, transport, resolveSideQuestion } = createBtwBackend({
      coordinator_process: {
        state: 'running',
        reason: null,
        session_id: 'lab-session-1',
        native_confirmed: true,
      },
      stoppable_scopes: [{ kind: 'coordinator' }],
    });
    renderProjectChat(state.project, transport);

    const toggle = await screen.findByRole('button', { name: '旁路提问 (/btw)' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('region', { name: '旁路提问' })).not.toBeInTheDocument();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const card = screen.getByRole('region', { name: '旁路提问' });
    expect(within(card).getByRole('status')).toHaveTextContent('主控仍在后台推进，旁路提问不会打断当前轮次');

    const btwInput = within(card).getByRole('textbox', { name: '旁路提问内容' });
    fireEvent.change(btwInput, { target: { value: '这轮实验用了哪个超参？' } });
    fireEvent.click(within(card).getByRole('button', { name: '发送' }));

    await waitFor(() => expect(state.sideQuestionPosts).toHaveLength(1));
    expect(state.sideQuestionPosts[0].body.question).toBe('这轮实验用了哪个超参？');
    expect(state.messagePosts).toHaveLength(0);
    expect(within(card).getByText('等待回答…')).toBeVisible();

    resolveSideQuestion(state.sideQuestionPosts[0].body.command_id, '学习率 3e-4，batch size 32。');
    await waitFor(
      () => expect(within(card).getByText('学习率 3e-4，batch size 32。')).toBeVisible(),
      { timeout: 4000 },
    );

    fireEvent.click(within(card).getByRole('button', { name: '清空' }));
    expect(within(card).queryByText('学习率 3e-4，batch size 32。')).not.toBeInTheDocument();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('region', { name: '旁路提问' })).not.toBeInTheDocument();
  });

  it('surfaces side-question API failures inside the card without touching main chat', async () => {
    const { state, transport } = createBtwBackend();
    state.nextSideQuestionError = {
      code: 'side_question_session_cap',
      message: '已达到同时打开会话上限，请稍后再试。',
      status: 409,
    };
    renderProjectChat(state.project, transport);

    const toggle = await screen.findByRole('button', { name: '旁路提问 (/btw)' });
    fireEvent.click(toggle);

    const card = screen.getByRole('region', { name: '旁路提问' });
    const btwInput = within(card).getByRole('textbox', { name: '旁路提问内容' });
    fireEvent.change(btwInput, { target: { value: '当前是否达到会话上限？' } });
    fireEvent.click(within(card).getByRole('button', { name: '发送' }));

    await waitFor(() => expect(within(card).getByText('已达到同时打开会话上限，请稍后再试。')).toBeVisible());
    expect(btwInput).toHaveValue('当前是否达到会话上限？');
    expect(state.messagePosts).toHaveLength(0);
    expect(state.sideQuestionPosts).toHaveLength(1);
  });

  it('never leaks /btw edited inside a queued draft to /messages and drops any persisted queued /btw before sendMessage', async () => {
    const { state, transport } = createBtwBackend({
      status: 'running',
      coordinator_process: {
        state: 'running',
        reason: null,
        session_id: 'lab-session-1',
        native_confirmed: true,
      },
      stoppable_scopes: [{ kind: 'coordinator' }],
    });
    state.feedTurns = [turnView({ state: 'running', ended_at_ms: null })];
    renderProjectChat(state.project, transport, { withDraftConnection: true });

    const composer = await screen.findByLabelText('发送给主控的消息');
    fireEvent.change(composer, { target: { value: '稍后继续验证基线' } });
    const queueAdd = screen.getByRole('button', { name: '加入待发送队列' });
    await waitFor(() => expect(queueAdd).toBeEnabled());
    fireEvent.click(queueAdd);

    expect(await screen.findByRole('region', { name: '待发送草稿' })).toHaveTextContent('稍后继续验证基线');
    fireEvent.change(composer, { target: { value: '保留普通主草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' }));
    expect(composer).toHaveValue('稍后继续验证基线');

    fireEvent.change(composer, { target: { value: '/btw 当前验证进展如何？' } });
    fireEvent.click(screen.getByRole('button', { name: '保存待发送草稿' }));

    await waitFor(() => expect(state.sideQuestionPosts).toHaveLength(1));
    expect(state.sideQuestionPosts[0].body.question).toBe('当前验证进展如何？');
    expect(state.messagePosts).toHaveLength(0);
    expect(screen.queryByRole('region', { name: '待发送草稿' })).not.toBeInTheDocument();
    expect(composer).toHaveValue('保留普通主草稿');
    expect(screen.getByRole('region', { name: '旁路提问' })).toBeVisible();
  });

  it('routes a pre-existing queued /btw draft to BtwSideQuestionCard instead of /messages', async () => {
    const { state, transport } = createBtwBackend({
      status: 'idle',
      coordinator_process: {
        state: 'ready',
        reason: null,
        session_id: 'lab-session-1',
        native_confirmed: true,
      },
    });
    vi.spyOn(ApiClient.prototype, 'uiDrafts').mockImplementation(async function (this: ApiClient, id: string) {
      return {
        project_id: id,
        conversation_id: this.conversationId ?? 'default',
        items: [
          {
            kind: 'queue',
            key: 'main',
            version: '1',
            write_id: 'seed-btw-queue',
            updated_at_ms: '1',
            value: {
              items: [{ id: 'queued-btw-1', text: '/btw 历史队列里的旁路提问', afterTurn: null }],
              hold: '手动暂停',
              waitingFor: null,
            },
          },
        ],
      };
    });

    renderProjectChat(state.project, transport, { withDraftConnection: true });

    const queueRegion = await screen.findByRole('region', { name: '待发送草稿' });
    expect(queueRegion).toHaveTextContent('/btw 历史队列里的旁路提问');
    const sendNow = within(queueRegion).getByRole('button', { name: '发送第 1 条待发送草稿' });
    await waitFor(() => expect(sendNow).toBeEnabled());
    fireEvent.click(sendNow);

    await waitFor(() => expect(state.sideQuestionPosts).toHaveLength(1));
    expect(state.sideQuestionPosts[0].body.question).toBe('历史队列里的旁路提问');
    expect(state.messagePosts).toHaveLength(0);
    expect(screen.queryByRole('region', { name: '待发送草稿' })).not.toBeInTheDocument();
    expect(screen.getByRole('region', { name: '旁路提问' })).toBeVisible();
  });

  it('keeps /btw in SlashCommandMenu and never opens the Resource Library on Tab or Enter', async () => {
    const { state, transport } = createBtwBackend();
    renderProjectChat(state.project, transport);

    const composer = await screen.findByLabelText('发送给主控的消息');
    fireEvent.change(composer, { target: { value: '/btw', selectionStart: 4, selectionEnd: 4 } });

    const slashMenu = await screen.findByRole('region', { name: '快捷命令' });
    const btwOption = within(slashMenu).getByRole('option', { name: /旁路提问/ });
    expect(btwOption).toHaveAttribute('aria-selected', 'true');

    // Tab picks /btw quick command and opens BtwSideQuestionCard, never Resource Library.
    fireEvent.keyDown(composer, { key: 'Tab' });
    expect(await screen.findByRole('region', { name: '旁路提问' })).toBeVisible();
    expect(screen.queryByRole('dialog', { name: '选择资源' })).not.toBeInTheDocument();
    expect(composer).toHaveValue('');
    expect(state.messagePosts).toHaveLength(0);

    // Close card, type /btw again, and press Enter while SlashCommandMenu is open.
    fireEvent.click(screen.getByRole('button', { name: '关闭旁路提问' }));
    expect(screen.queryByRole('region', { name: '旁路提问' })).not.toBeInTheDocument();

    fireEvent.change(composer, { target: { value: '/btw', selectionStart: 4, selectionEnd: 4 } });
    expect(await screen.findByRole('region', { name: '快捷命令' })).toBeVisible();
    fireEvent.keyDown(composer, { key: 'Enter' });

    expect(await screen.findByRole('region', { name: '旁路提问' })).toBeVisible();
    expect(screen.queryByRole('dialog', { name: '选择资源' })).not.toBeInTheDocument();
    expect(screen.queryByRole('region', { name: '快捷命令' })).not.toBeInTheDocument();
    expect(composer).toHaveValue('');

    // Type /btw <question> with caret right after /btw (so SlashCommandMenu is open) and press Enter.
    fireEvent.change(composer, { target: { value: '/btw 现在改了哪几个文件？', selectionStart: 4, selectionEnd: 4 } });
    expect(await screen.findByRole('region', { name: '快捷命令' })).toBeVisible();
    fireEvent.keyDown(composer, { key: 'Enter' });

    await waitFor(() => expect(state.sideQuestionPosts).toHaveLength(1));
    expect(state.sideQuestionPosts[0].body.question).toBe('现在改了哪几个文件？');
    expect(screen.queryByRole('dialog', { name: '选择资源' })).not.toBeInTheDocument();
    expect(state.messagePosts).toHaveLength(0);
  });

  it('restores failed main-composer /btw <question> only when still empty on the same conversation, and isolates across conversation switches', async () => {
    const backendA = createBtwBackend({ project_id: 'proj-iso', conversation_id: 'conv-a', conversation_name: '会话 A' });
    const backendB = createBtwBackend({ project_id: 'proj-iso', conversation_id: 'conv-b', conversation_name: '会话 B' });

    let releaseFirstFailure!: () => void;
    backendA.state.sideQuestionGate = () => new Promise<void>(resolve => { releaseFirstFailure = resolve; });
    backendA.state.nextSideQuestionError = {
      code: 'side_question_unavailable',
      message: '旁路通道暂时不可用',
      status: 503,
    };

    const apiA = new ApiClient('test-token', backendA.transport, 'proj-iso', 'conv-a');
    const apiB = new ApiClient('test-token', backendB.transport, 'proj-iso', 'conv-b');

    function MultiConversationHarness() {
      const [activeConv, setActiveConv] = useState<'a' | 'b'>('a');
      const [drafts, setDrafts] = useState<Record<string, string>>({});
      const currentProject = activeConv === 'a' ? backendA.state.project : backendB.state.project;
      const currentApi = activeConv === 'a' ? apiA : apiB;
      const scope = conversationKey(currentProject);
      return (
        <LabActivityContext.Provider value={{ active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() }}>
          <button type="button" onClick={() => setActiveConv('a')}>切到会话 A</button>
          <button type="button" onClick={() => setActiveConv('b')}>切到会话 B</button>
          <ProjectChat
            key={scope}
            api={currentApi}
            initialProject={currentProject}
            connected
            draft={drafts[scope] ?? ''}
            onDraft={(next, expected) => setDrafts(prev => (
              expected !== undefined && (prev[scope] ?? '') !== expected
                ? prev
                : { ...prev, [scope]: next }
            ))}
            onSnapshot={vi.fn()}
            onFailure={vi.fn()}
            onConnected={vi.fn()}
            onTaskManagement={vi.fn()}
            onNavigationLock={vi.fn()}
          />
        </LabActivityContext.Provider>
      );
    }

    render(<MultiConversationHarness />);

    // 1. Failed main-composer /btw restores `/btw <question>` while staying on conv-a with an empty draft.
    const composerA = await screen.findByLabelText('发送给主控的消息');
    fireEvent.change(composerA, { target: { value: '/btw 会话 A 失败恢复测试' } });
    fireEvent.click(screen.getByLabelText('发送消息'));

    await waitFor(() => expect(backendA.state.sideQuestionPosts).toHaveLength(1));
    expect(composerA).toHaveValue('');

    await act(async () => { releaseFirstFailure(); });
    await waitFor(() => expect(composerA).toHaveValue('/btw 会话 A 失败恢复测试'));
    expect(within(screen.getByRole('region', { name: '旁路提问' })).getByText('旁路通道暂时不可用')).toBeVisible();

    // 2. If user switches to conv-b before conv-a's /btw fails, conv-b's draft and BtwSideQuestionCard stay isolated.
    let releaseSecondFailure!: () => void;
    backendA.state.sideQuestionGate = () => new Promise<void>(resolve => { releaseSecondFailure = resolve; });
    backendA.state.nextSideQuestionError = {
      code: 'side_question_unavailable',
      message: '会话 A 的延迟失败',
      status: 503,
    };
    fireEvent.click(screen.getByLabelText('发送消息'));
    await waitFor(() => expect(backendA.state.sideQuestionPosts).toHaveLength(2));
    expect(composerA).toHaveValue('');

    fireEvent.click(screen.getByRole('button', { name: '切到会话 B' }));
    const composerB = await screen.findByLabelText('发送给主控的消息');
    expect(composerB).toHaveValue('');
    expect(screen.queryByRole('region', { name: '旁路提问' })).not.toBeInTheDocument();

    await act(async () => { releaseSecondFailure(); });
    await act(async () => { await Promise.resolve(); });

    expect(composerB).toHaveValue('');
    fireEvent.click(screen.getByRole('button', { name: '旁路提问 (/btw)' }));
    const cardB = screen.getByRole('region', { name: '旁路提问' });
    expect(within(cardB).getByRole('textbox', { name: '旁路提问内容' })).toHaveValue('');
    expect(within(cardB).queryByText('会话 A 的延迟失败')).not.toBeInTheDocument();
    expect(backendA.state.messagePosts).toHaveLength(0);
    expect(backendB.state.messagePosts).toHaveLength(0);
  });
});
