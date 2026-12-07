import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { LabActivityContext } from '../labActivity';
import { instances as fixtureInstances, project as fixtureProject, runtimeCatalog, worker as fixtureWorker } from '../test/chatFixtures';
import { turnView } from '../test/feedFixtures';
import { error, json, task } from '../test/fixtures';
import ProjectChat from './ProjectChat';
import type { FeedMessage, TurnView } from './feed/types';
import type { Approval, ProjectSnapshot, QuestionRecord, WorkerCard } from './types';

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
let wave2Seq = 0;

function createWave2Backend(initialOverrides: Partial<ProjectSnapshot> = {}) {
  wave2Seq += 1;
  let version = 1n;
  const initial = fixtureProject({
    project_id: `project-wave2-${wave2Seq}`,
    conversation_id: `conv-wave2-${wave2Seq}`,
    conversation_name: 'Wave 2 集成验证对话',
    coordinator: { instance_id: 'claude-one', session_id: 'lab-session-w2' },
    executor_ids: ['codex-one'],
    mode: 'fine',
    authorization: { native_config: true, model_calls: true, max_turns: 0, used_turns: 0 },
    available_actions: ['select_coordinator', 'authorize', 'send', 'pause'],
    coordinator_process: { state: 'ready', reason: null, session_id: 'lab-session-w2', native_confirmed: true },
    ...initialOverrides,
  });

  const state = {
    project: initial,
    instances: fixtureInstances.map(item => ({ ...item, availability: 'available' as const, detail: null })),
    workers: [] as WorkerCard[],
    messages: [] as FeedMessage[],
    turns: [] as TurnView[],
    approvalPosts: [] as Array<{ path: string; body: unknown }>,
    answerPosts: [] as Array<{ path: string; body: unknown }>,
    nextQueuePosts: [] as Array<{ path: string; body: unknown }>,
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
      return json({ items: state.workers });
    }
    if (url.pathname.endsWith('/plans') && method === 'GET') {
      return json({ items: [] });
    }
    if (/\/task-records\/[^/]+$/.test(url.pathname) && method === 'GET') {
      return json(task({ id: decodeURIComponent(url.pathname.split('/').at(-1)!) }));
    }
    if (url.pathname.endsWith('/task-records') && method === 'GET') {
      return json({ items: [], next_after: null });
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
    if (url.pathname.endsWith('/workspace-files') && method === 'GET') {
      return json({ root: state.project.workspace, path: '', entries: [] });
    }
    if (url.pathname.endsWith('/git/status') && method === 'GET') {
      return json({ is_repo: true, branch: 'main', dirty: false, ahead: 0, behind: 0, files: [], staged_count: 0, unstaged_count: 0, untracked_count: 0 });
    }
    if (url.pathname.endsWith('/time-travel') && method === 'GET') {
      return json({ current_revision: 1, entries: [] });
    }
    if (url.pathname.endsWith('/browser/session') && method === 'GET') {
      return json({ session: null });
    }
    if (url.pathname.endsWith('/feed/stream') && method === 'GET') {
      return error('stream_unavailable', 404);
    }
    if (url.pathname.endsWith('/feed') && method === 'GET') {
      const since = url.searchParams.get('since');
      const newer = <T extends { rev: string }>(items: T[]) => (
        since ? items.filter(item => BigInt(item.rev) > BigInt(since)) : items
      );
      const maxRev = [...state.messages, ...state.turns].reduce(
        (acc, item) => (BigInt(item.rev) > acc ? BigInt(item.rev) : acc),
        0n,
      );
      return json({
        rev: String(maxRev),
        more: false,
        messages: newer(state.messages),
        activities: [],
        turns: newer(state.turns),
        runs: [],
        history_before: null,
      });
    }
    if (url.pathname.includes('/approvals/') && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}'));
      const approvalId = decodeURIComponent(url.pathname.split('/').at(-1)!);
      state.approvalPosts.push({ path: url.pathname, body });
      state.project = {
        ...bumpVersion(),
        pending_approvals: state.project.pending_approvals.filter(item => item.id !== approvalId),
      };
      return json(state.project);
    }
    if (url.pathname.includes('/questions/') && url.pathname.endsWith('/answer') && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}'));
      const questionId = decodeURIComponent(url.pathname.split('/').at(-2)!);
      state.answerPosts.push({ path: url.pathname, body });
      state.project = {
        ...bumpVersion(),
        pending_questions: state.project.pending_questions.filter(item => item.id !== questionId),
      };
      return json(state.project);
    }
    if (url.pathname.includes('/messages/') && url.pathname.endsWith('/next') && method === 'POST') {
      const body = JSON.parse(String(init?.body ?? '{}'));
      const messageId = decodeURIComponent(url.pathname.split('/').at(-2)!);
      state.nextQueuePosts.push({ path: url.pathname, body });
      state.messages = state.messages.map(msg => (
        msg.id === messageId
          ? {
              ...msg,
              delivery: 'queued',
              effective_pending: true,
              rev: String(BigInt(msg.rev) + 10n),
              current_delivery: msg.current_delivery
                ? { ...msg.current_delivery, state: 'next_turn', can_send_next: false, reason: '已转为下一轮顺序投递' }
                : undefined,
            }
          : msg
      ));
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

  return { state, transport };
}

function renderWave2Chat(initialProject: ProjectSnapshot, transport: typeof fetch) {
  const api = new ApiClient('test-token', transport, initialProject.project_id, initialProject.conversation_id);
  function Harness() {
    const [draft, setDraft] = useState('');
    return (
      <LabActivityContext.Provider value={{ active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() }}>
        <ProjectChat
          api={api}
          initialProject={initialProject}
          connected
          draft={draft}
          onDraft={(next, expected) => setDraft(current => (expected !== undefined && current !== expected ? current : next))}
          onSnapshot={vi.fn()}
          onFailure={vi.fn()}
          onConnected={vi.fn()}
          onTaskManagement={vi.fn()}
          onNavigationLock={vi.fn()}
        />
      </LabActivityContext.Provider>
    );
  }
  return render(<Harness />);
}

beforeEach(() => {
  window.localStorage.clear();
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
  window.localStorage.clear();
});

describe('ProjectChat Wave 2 integration wiring (Slice B1)', () => {
  it('registers all four Wave 2 stylesheets in @layer components and upholds strict CSP in ProjectChat', () => {
    const stylesCss = readFileSync(resolve(TEST_DIR, '../styles.css'), 'utf8');
    const projectChatTsx = readFileSync(resolve(TEST_DIR, 'ProjectChat.tsx'), 'utf8');

    const utilitiesIndex = stylesCss.indexOf("@import 'tailwindcss/utilities.css' layer(utilities);");
    expect(utilitiesIndex).toBeGreaterThan(-1);

    for (const sheet of [
      "@import './chat/agent-request-tray.css' layer(components);",
      "@import './chat/steering-chip.css' layer(components);",
      "@import './panes/panes.css' layer(components);",
      "@import './shell/integrated-titlebar.css' layer(components);",
    ]) {
      const idx = stylesCss.indexOf(sheet);
      expect(idx).toBeGreaterThan(-1);
      expect(idx).toBeLessThan(utilitiesIndex);
    }

    expect(projectChatTsx).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=/);
    expect(projectChatTsx).not.toMatch(/<style[\s>]/i);
    expect(projectChatTsx).not.toMatch(/\.css['"]/);
  });

  it('wires AgentRequestBubbleTray above composer: hidden when empty, quick-approves with expected_selection, quick-answers worker question, and opens detail dialogs', async () => {
    const user = userEvent.setup();

    // 1. Empty state renders nothing.
    const emptyBackend = createWave2Backend({ pending_approvals: [], pending_questions: [] });
    const emptyView = renderWave2Chat(emptyBackend.state.project, emptyBackend.transport);
    await waitFor(() => expect(emptyView.container.querySelector('.chat-workbench-shell')).toBeInTheDocument());
    expect(screen.queryByText(/项待处理/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '批准' })).not.toBeInTheDocument();
    emptyView.unmount();

    // 2. Active dispatch approval + live worker question.
    const approval: Approval = {
      id: 'appr-wave2-1',
      task_id: 'task-one',
      instance_id: 'codex-one',
      kind: 'dispatch',
      summary: '派发消融实验脚本到分析实例',
      allow_available: true,
      deny_available: true,
      proposed_selection: {
        policy_version: '1',
        rule_ref: { rule_id: 'rule-eval', version: '1' },
        instance: { instance_id: 'codex-one', version: '1', label: '分析实例', runtime: 'codex' },
        mode: 'fine',
        model: { kind: 'explicit', id: 'gpt-5', source: 'task' },
        tools: {
          strategy: 'native_inherited',
          builtin_tools: null,
          external_mcp: 'inherited_unknown',
          skills: 'inherited_unknown',
          selection_supported: true,
        },
        per_run_max_turns: null,
        project_max_turns_at_dispatch: 0,
        native_configuration_source: 'owned_instance_profile',
        skipped_candidates: [],
      },
    };
    const questionRecord: QuestionRecord = {
      id: 'q-worker-1',
      task_id: 'task-one',
      run_id: 'run-one',
      instance_id: 'codex-one',
      revision: 1,
      dependent_work: null,
      question: '验证集切分比例保持 80/20 吗？',
      answer: null,
      answered_by: null,
      answers: [],
      options: undefined,
      allow_custom: true,
      native: null,
      closed_reason: null,
    };

    const backend = createWave2Backend({
      pending_approvals: [approval],
      pending_questions: [{ id: questionRecord.id, task_id: questionRecord.task_id, run_id: questionRecord.run_id, question: questionRecord.question, answer: null }],
      question_history: [questionRecord],
    });
    backend.state.workers = [{ ...fixtureWorker, exit: null }];

    const { container } = renderWave2Chat(backend.state.project, backend.transport);

    expect(await screen.findByText('2 项待处理')).toBeVisible();
    expect(screen.getByRole('tablist', { name: '切换待处理请求' })).toBeVisible();
    expect(screen.getByText('派发消融实验脚本到分析实例')).toBeVisible();

    // Open ApprovalDialog via 查看详情, then close modal cleanly.
    await user.click(screen.getByRole('button', { name: '查看详情' }));
    expect(await screen.findByRole('dialog')).toBeVisible();
    await user.click(screen.getByRole('button', { name: '关闭对话框' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());

    // Quick approve forwards expected_selection and removes approval from tray.
    await user.click(screen.getByRole('button', { name: '批准' }));
    await waitFor(() => expect(backend.state.approvalPosts).toHaveLength(1));
    expect(backend.state.approvalPosts[0].body).toMatchObject({
      decision: 'allow',
      expected_selection: approval.proposed_selection,
    });

    // Tray automatically advances to the remaining worker question.
    expect(await screen.findByText('1 项待处理')).toBeVisible();
    expect(screen.getByText('验证集切分比例保持 80/20 吗？')).toBeVisible();

    // Open QuestionDialog via full-detail button, then dismiss to return to quick reply.
    await user.click(screen.getByRole('button', { name: '打开完整回复（支持附件）' }));
    expect(await screen.findByRole('region', { name: '回答执行者问题' })).toBeVisible();
    await user.click(screen.getByRole('button', { name: '收起' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: '回答执行者问题' })).not.toBeInTheDocument());

    // Quick answer posts to /questions/.../answer and collapses the tray to null once resolved.
    await user.type(screen.getByLabelText('快捷回复'), '保持 80/20');
    await user.click(screen.getByRole('button', { name: '发送答复' }));

    await waitFor(() => expect(backend.state.answerPosts).toHaveLength(1));
    expect(backend.state.answerPosts[0].body).toMatchObject({ text: '保持 80/20' });
    await waitFor(() => expect(screen.queryByText(/项待处理/)).not.toBeInTheDocument());
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('wires SteeringTraceStrip above composer: empty returns null, failed_retained offers 改送下轮, and queued items clear when converted/idle', async () => {
    const user = userEvent.setup();
    const backend = createWave2Backend();

    const { container } = renderWave2Chat(backend.state.project, backend.transport);
    await waitFor(() => expect(container.querySelector('.chat-workbench-shell')).toBeInTheDocument());
    expect(screen.queryByRole('region', { name: '插话与排队投递追踪' })).not.toBeInTheDocument();

    const failedSteer: FeedMessage = {
      id: 'msg-steer-fail',
      rev: '10',
      sequence: '10',
      author: 'user',
      instance_id: null,
      task_id: null,
      run_id: null,
      kind: 'text',
      text: '先只跑前两组对照实验',
      delivery: 'failed',
      delivery_applicable: true,
      recipient: 'codex-one',
      turn_id: null,
      observed_at_ms: Date.UTC(2026, 10, 28, 12, 0),
      current_delivery: {
        target: {
          session_id: 'lab-session-w2',
          attempt_id: 'attempt-1',
          turn_id: 'turn-live',
          instance_id: 'claude-one',
          native_session_id: 'native-1',
          native_turn_id: 'native-turn-1',
          task_id: null,
          run_id: null,
        },
        state: 'not_written',
        write_id: null,
        write_receipt: 'not_written',
        native_receipt: null,
        rejection_code: 409,
        reason: '当前轮原生输入忙，已保留排队',
        created_at_ms: Date.UTC(2026, 10, 28, 12, 0),
        observed_at_ms: Date.UTC(2026, 10, 28, 12, 1),
        can_send_next: true,
      },
    };
    backend.state.turns = [turnView({ id: 'turn-live', state: 'running' })];
    backend.state.messages = [failedSteer];

    act(() => {
      fireEvent(window, new Event('focus'));
    });

    const strip = await screen.findByRole('region', { name: '插话与排队投递追踪' });
    expect(within(strip).getByRole('alert')).toHaveTextContent('插话未生效 · 已保留队列');
    expect(within(strip).getByText('先只跑前两组对照实验')).toBeVisible();
    expect(within(strip).getByText('@分析实例')).toBeVisible();
    expect(within(strip).getByRole('note')).toHaveTextContent('当前轮原生输入忙，已保留排队');

    await user.click(within(strip).getByRole('button', { name: '改送下轮' }));
    await waitFor(() => expect(backend.state.nextQueuePosts).toHaveLength(1));

    await waitFor(() => {
      expect(within(strip).getByRole('status')).toHaveTextContent('下轮送达 · 排队中');
    });
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('wires pane keyboard shortcuts (F/D/T/B/S) with input/modal guards', async () => {
    const user = userEvent.setup();
    const backend = createWave2Backend({
      pending_approvals: [{
        id: 'appr-modal-guard',
        task_id: null,
        instance_id: 'claude-one',
        kind: 'shell',
        summary: '检查环境依赖',
        allow_available: true,
        deny_available: true,
      }],
    });

    const { container } = renderWave2Chat(backend.state.project, backend.transport);

    // Keyboard shortcuts switch workspace views cleanly when focus is outside editable controls.
    act(() => {
      fireEvent.keyDown(document.body, { key: 'f' });
    });
    await waitFor(() => {
      expect(container.querySelector('button[data-context-view="files"]')).toHaveAttribute('aria-pressed', 'true');
      expect(container.querySelector('.collaboration-files-surface')).not.toHaveAttribute('hidden');
    });

    act(() => {
      fireEvent.keyDown(document.body, { key: 'd' });
    });
    await waitFor(() => {
      expect(container.querySelector('.collaboration-git-surface')).not.toHaveAttribute('hidden');
      expect(container.querySelector('[data-context-heading]')).toHaveTextContent('变更与快照');
    });

    act(() => {
      fireEvent.keyDown(document.body, { key: 't' });
    });
    await waitFor(() => {
      expect(container.querySelector('button[data-context-view="tasks"]')).toHaveAttribute('aria-pressed', 'true');
      expect(container.querySelector('.collaboration-body')).not.toHaveAttribute('hidden');
    });

    act(() => {
      fireEvent.keyDown(document.body, { key: 'b' });
    });
    await waitFor(() => {
      expect(container.querySelector('button[data-context-view="browser"]')).toHaveAttribute('aria-pressed', 'true');
      expect(container.querySelector('.collaboration-browser-surface')).not.toHaveAttribute('hidden');
    });

    // Guard: keystrokes inside composer textarea MUST NOT hijack user typing.
    const composerBox = screen.getByLabelText('发送给主控的消息');
    composerBox.focus();
    fireEvent.keyDown(composerBox, { key: 'f' });
    expect(container.querySelector('button[data-context-view="browser"]')).toHaveAttribute('aria-pressed', 'true');
    expect(container.querySelector('.collaboration-files-surface')).toHaveAttribute('hidden');
    composerBox.blur();

    // Guard: keystrokes while a modal dialog is open MUST NOT switch panes.
    await user.click(screen.getByRole('button', { name: '查看详情' }));
    expect(await screen.findByRole('dialog')).toBeVisible();
    fireEvent.keyDown(document.body, { key: 'f' });
    expect(container.querySelector('button[data-context-view="browser"]')).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByRole('button', { name: '关闭对话框' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());

    // Shortcut 's' returns focus to the right summary Context Rail card when rendered.
    const railCard = container.querySelector('[data-context-rail-card]') as HTMLElement | null;
    if (railCard) {
      act(() => {
        fireEvent.keyDown(document.body, { key: 's' });
      });
      await waitFor(() => expect(railCard).toHaveFocus());
    }

    expect(container.querySelector('[style]')).toBeNull();
  });
});
