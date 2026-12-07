import { useState } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, type ApiError } from '../api';
import { LabActivityContext } from '../labActivity';
import { instances as fixtureInstances, project as fixtureProject, runtimeCatalog } from '../test/chatFixtures';
import { controlledBody, invalidation, READY, settle, type ControlledBody } from '../test/feedStreamFixtures';
import { error, json } from '../test/fixtures';
import ProjectChat, {
  INSTANCES_REFRESH_INTERVAL_MS,
  invalidateRuntimeCatalogCache,
  SNAPSHOT_ACTIVE_POLL_MS,
  SNAPSHOT_IDLE_SSE_POLL_MS,
  SNAPSHOT_MAX_BACKOFF_MS,
  snapshotBackoffDelay,
} from './ProjectChat';
import type { ProjectSnapshot } from './types';

let pollTestSeq = 0;

function createPollingBackend(options?: { withStream?: boolean }) {
  pollTestSeq += 1;
  const initial = fixtureProject({
    project_id: `project-poll-${pollTestSeq}`,
    conversation_id: `conv-poll-${pollTestSeq}`,
    conversation_name: '轮询弹性测试',
    status: 'idle',
    version: '1',
    coordinator: { instance_id: 'claude-one', session_id: 'lab-session-poll' },
    executor_ids: ['codex-one'],
    mode: 'automatic',
    authorization: { native_config: true, model_calls: true, max_turns: 0, used_turns: 0 },
    available_actions: ['select_coordinator', 'authorize', 'send', 'pause'],
    coordinator_process: { state: 'ready', reason: null, session_id: 'lab-session-poll', native_confirmed: true },
  });

  const counts = { project: 0, instances: 0, workers: 0, feed: 0 };
  const state = {
    project: initial,
    instances: fixtureInstances.map(item => ({ ...item, availability: 'available' as const, detail: null })),
    feedRev: '0',
    projectStatus: 200,
    unauthorized: false,
    stream: null as ControlledBody | null,
  };

  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const url = new URL(String(input), 'http://localhost');
    const method = init?.method ?? 'GET';

    if (url.pathname === '/api/v1/agent-runtimes' && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json(runtimeCatalog);
    }
    if (url.pathname === '/api/v1/resources' && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ items: [], total: 0, next_after: null });
    }
    if (url.pathname === '/api/v1/resources/builtin' && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ skills: [], mcp: [] });
    }
    if (url.pathname === '/api/v1/resources/local' && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ items: [] });
    }
    if (url.pathname.endsWith('/agent-config/resources/routing') && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ skills: [], mcp: [], native_mcp_on_demand: true });
    }
    if (url.pathname.endsWith('/team/preferences') && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ scope: 'global', effective: {}, global: {}, override_preferences: null });
    }
    if (url.pathname.includes('/agent-models/') && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ runtime: 'claude', default_model: 'claude-sonnet', models: [] });
    }
    if (url.pathname.endsWith('/sessions') && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ items: [], next_after: null });
    }
    if (url.pathname.endsWith('/instances') && method === 'GET') {
      counts.instances += 1;
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ items: state.instances });
    }
    if (url.pathname.endsWith('/tasks') && method === 'GET') {
      counts.workers += 1;
      if (state.unauthorized) return error('authentication_required', 401);
      return json({ items: [] });
    }
    if (url.pathname.endsWith('/feed/stream') && method === 'GET') {
      if (state.unauthorized) return error('authentication_required', 401);
      if (options?.withStream) {
        const body = controlledBody();
        state.stream = body;
        return new Response(body.body, {
          status: 200,
          headers: { 'Content-Type': 'text/event-stream' },
        });
      }
      return error('stream_unavailable', 404);
    }
    if (url.pathname.endsWith('/feed') && method === 'GET') {
      counts.feed += 1;
      if (state.unauthorized) return error('authentication_required', 401);
      return json({
        rev: state.feedRev,
        more: false,
        messages: [],
        activities: [],
        turns: [],
        runs: [],
        history_before: null,
      });
    }
    if (
      (url.pathname === `/api/v1/projects/${encodeURIComponent(state.project.project_id)}`
        || url.pathname === `/api/v1/projects/${encodeURIComponent(state.project.project_id)}/conversations/${encodeURIComponent(state.project.conversation_id ?? 'default')}`)
      && method === 'GET'
    ) {
      counts.project += 1;
      if (state.unauthorized) return error('authentication_required', 401);
      if (state.projectStatus !== 200) {
        return error('service_unavailable', state.projectStatus);
      }
      return json(state.project);
    }
    return error('not_found', 404);
  });

  return { state, counts, transport };
}

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

describe('ProjectChat polling throttling, backoff, and 401 resilience', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(1_700_000_000_000);
    invalidateRuntimeCatalogCache();
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible');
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

  it('computes bounded snapshot backoff schedule 3s -> 6s -> 12s -> 24s -> 30s', () => {
    expect([1, 2, 3, 4, 5, 6].map(snapshotBackoffDelay)).toEqual([
      3_000,
      6_000,
      12_000,
      24_000,
      SNAPSHOT_MAX_BACKOFF_MS,
      SNAPSHOT_MAX_BACKOFF_MS,
    ]);
  });

  it('throttles api.instances() on routine background ticks until project.version changes, 30s elapses, or focus fires', async () => {
    const { state, counts, transport } = createPollingBackend();
    const api = new ApiClient('token', transport, state.project.project_id, state.project.conversation_id);
    const onFailure = vi.fn<(err: ApiError) => void>();
    const onConnected = vi.fn();
    const onSnapshot = vi.fn<(snapshot: ProjectSnapshot) => void>();

    function Harness() {
      const [draft, setDraft] = useState('');
      return (
        <LabActivityContext.Provider value={{ active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() }}>
          <ProjectChat
            api={api}
            initialProject={state.project}
            connected
            draft={draft}
            onDraft={setDraft}
            onSnapshot={onSnapshot}
            onFailure={onFailure}
            onConnected={onConnected}
            onTaskManagement={vi.fn()}
            onNavigationLock={vi.fn()}
          />
        </LabActivityContext.Provider>
      );
    }

    render(<Harness />);
    await advance(0);
    // Initial mount uses initialProject snapshot (`skipInitialProjectFetch`), loading instances + workers once.
    expect(counts.instances).toBe(1);
    expect(counts.workers).toBe(1);
    expect(counts.project).toBe(0);

    // Routine 3s tick with unchanged version skips api.instances().
    await advance(SNAPSHOT_ACTIVE_POLL_MS);
    expect(counts.project).toBe(1);
    expect(counts.workers).toBe(2);
    expect(counts.instances).toBe(1);

    // Next 3s tick with changed version immediately follows up with api.instances().
    state.project = { ...state.project, version: '2' };
    await advance(SNAPSHOT_ACTIVE_POLL_MS);
    expect(counts.project).toBe(2);
    expect(counts.instances).toBe(2);

    // Subsequent ticks within 30s of the version-triggered fetch skip api.instances() again.
    await advance(INSTANCES_REFRESH_INTERVAL_MS - SNAPSHOT_ACTIVE_POLL_MS);
    expect(counts.instances).toBe(2);

    // Once >= 30s elapsed since the last instances fetch, staleness reconciliation refreshes instances.
    await advance(SNAPSHOT_ACTIVE_POLL_MS);
    expect(counts.instances).toBe(3);

    // Window focus forces an immediate full refresh including instances.
    fireEvent(window, new Event('focus'));
    await advance(0);
    expect(counts.instances).toBe(4);
  });

  it('relaxes idle snapshot polling to 15s when SSE is live and wakes promptly on SSE invalidation', async () => {
    const { state, counts, transport } = createPollingBackend({ withStream: true });
    const api = new ApiClient('token', transport, state.project.project_id, state.project.conversation_id);

    render(
      <LabActivityContext.Provider value={{ active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() }}>
        <ProjectChat
          api={api}
          initialProject={state.project}
          connected
          draft=""
          onDraft={vi.fn()}
          onSnapshot={vi.fn()}
          onFailure={vi.fn()}
          onConnected={vi.fn()}
          onTaskManagement={vi.fn()}
          onNavigationLock={vi.fn()}
        />
      </LabActivityContext.Provider>,
    );

    await advance(0);
    expect(state.stream).not.toBeNull();
    await act(async () => {
      state.stream!.send(READY);
      await settle();
    });

    // Complete the initial 3s timer scheduled before SSE reported live.
    await advance(SNAPSHOT_ACTIVE_POLL_MS);
    expect(counts.project).toBe(1);
    expect(counts.instances).toBe(1);

    // Now idle + SSE live => relaxes fallback polling to 15s.
    await advance(SNAPSHOT_IDLE_SSE_POLL_MS - 1);
    expect(counts.project).toBe(1);
    await advance(1);
    expect(counts.project).toBe(2);

    // While waiting on the next 15s timer, an SSE invalidation after >= 3s triggers a prompt refresh.
    await advance(4_000);
    expect(counts.project).toBe(2);
    state.project = { ...state.project, version: '2' };
    state.feedRev = '5';
    await act(async () => {
      state.stream!.send(invalidation('5'));
      await settle();
      await vi.advanceTimersByTimeAsync(32);
      await settle();
    });
    expect(counts.project).toBe(3);
    expect(counts.instances).toBe(2);
  });

  it('backs off exponentially on transient snapshot failures (3s -> 6s -> 12s -> 24s -> 30s) and resets on success', async () => {
    const { state, counts, transport } = createPollingBackend();
    const api = new ApiClient('token', transport, state.project.project_id, state.project.conversation_id);

    render(
      <LabActivityContext.Provider value={{ active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() }}>
        <ProjectChat
          api={api}
          initialProject={state.project}
          connected
          draft=""
          onDraft={vi.fn()}
          onSnapshot={vi.fn()}
          onFailure={vi.fn()}
          onConnected={vi.fn()}
          onTaskManagement={vi.fn()}
          onNavigationLock={vi.fn()}
        />
      </LabActivityContext.Provider>,
    );

    await advance(0);
    expect(counts.project).toBe(0);

    state.projectStatus = 503;
    // Initial scheduled tick fires at 3s -> failure #1 -> schedules 3s backoff.
    await advance(3_000);
    expect(counts.project).toBe(1);

    await advance(2_999);
    expect(counts.project).toBe(1);
    await advance(1);
    // Failure #2 -> schedules 6s backoff.
    expect(counts.project).toBe(2);

    await advance(5_999);
    expect(counts.project).toBe(2);
    await advance(1);
    // Failure #3 -> schedules 12s backoff.
    expect(counts.project).toBe(3);

    await advance(11_999);
    expect(counts.project).toBe(3);
    await advance(1);
    // Failure #4 -> schedules 24s backoff.
    expect(counts.project).toBe(4);

    await advance(23_999);
    expect(counts.project).toBe(4);
    await advance(1);
    // Failure #5 -> capped at 30s backoff.
    expect(counts.project).toBe(5);

    await advance(29_999);
    expect(counts.project).toBe(5);

    // Recover on the 30s retry -> backoff resets back to 3s.
    state.projectStatus = 200;
    await advance(1);
    expect(counts.project).toBe(6);

    await advance(3_000);
    expect(counts.project).toBe(7);
  });

  it('pauses automatic background polling on 401 and resumes on connected recovery or retryRefresh', async () => {
    const { state, counts, transport } = createPollingBackend();
    const api = new ApiClient('token', transport, state.project.project_id, state.project.conversation_id);
    const onFailure = vi.fn<(err: ApiError) => void>();

    function Harness({ connected }: { connected: boolean }) {
      return (
        <LabActivityContext.Provider value={{ active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() }}>
          <ProjectChat
            api={api}
            initialProject={state.project}
            connected={connected}
            draft=""
            onDraft={vi.fn()}
            onSnapshot={vi.fn()}
            onFailure={onFailure}
            onConnected={vi.fn()}
            onTaskManagement={vi.fn()}
            onNavigationLock={vi.fn()}
          />
        </LabActivityContext.Provider>
      );
    }

    const view = render(<Harness connected />);
    await advance(0);

    // Trigger 401 on the next background poll.
    state.unauthorized = true;
    await advance(SNAPSHOT_ACTIVE_POLL_MS);
    const totalPollsAt401 = counts.project + counts.instances + counts.workers + counts.feed;
    const failuresAt401 = onFailure.mock.calls.length;
    expect(onFailure.mock.calls.some(([err]) => err.status === 401)).toBe(true);

    // Advancing 60s and focusing the window must not fire additional 401 polls or spam onFailure.
    await advance(60_000);
    fireEvent(window, new Event('focus'));
    await advance(0);
    expect(counts.project + counts.instances + counts.workers + counts.feed).toBe(totalPollsAt401);
    expect(onFailure.mock.calls.length).toBe(failuresAt401);

    // Reconnecting (`connected`: false -> true) clears the 401 pause and fetches fresh state.
    view.rerender(<Harness connected={false} />);
    state.unauthorized = false;
    view.rerender(<Harness connected />);
    await advance(0);
    expect(counts.project).toBeGreaterThanOrEqual(1);
    expect(counts.instances).toBeGreaterThanOrEqual(2);

    // Trigger 401 again, confirm pause, then recover via explicit retry button (`retryRefresh`).
    state.unauthorized = true;
    await advance(SNAPSHOT_ACTIVE_POLL_MS);
    const projectAtSecond401 = counts.project;
    const totalPollsAtSecond401 = counts.project + counts.instances + counts.workers + counts.feed;
    const failuresAtSecond401 = onFailure.mock.calls.length;
    await advance(30_000);
    expect(counts.project + counts.instances + counts.workers + counts.feed).toBe(totalPollsAtSecond401);
    expect(onFailure.mock.calls.length).toBe(failuresAtSecond401);

    state.unauthorized = false;
    fireEvent.click(screen.getAllByRole('button', { name: '重新读取' })[0]);
    await advance(0);
    expect(counts.project).toBeGreaterThan(projectAtSecond401);
    expect(counts.project + counts.instances + counts.workers + counts.feed).toBeGreaterThan(totalPollsAtSecond401);
  });
});
