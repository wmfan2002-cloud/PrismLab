import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import App from './App';
import { ApiClient, saveToken } from './api';
import type { ProjectSnapshot } from './chat/types';
import type { TeamOverviewItem } from './conversations/types';
import type { ResourceView } from './resources/types';
import { chatBackend, project } from './test/chatFixtures';
import { coordinatorPreview } from './test/projectEntryFixtures';
import { json } from './test/fixtures';
import { navigateTo } from './test/navigation';

beforeAll(async () => {
  if (typeof globalThis.ResizeObserver === 'undefined') {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  }
  if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
  if (!HTMLElement.prototype.scrollTo) HTMLElement.prototype.scrollTo = () => {};
  const originalComputedStyle = window.getComputedStyle.bind(window);
  window.getComputedStyle = ((element: Element, pseudo?: string | null) => {
    const style = originalComputedStyle(element, pseudo);
    return new Proxy(style, {
      get(target, prop) {
        const value = Reflect.get(target, prop);
        if (typeof value === 'function') return value.bind(target);
        if ((prop === 'paddingLeft' || prop === 'paddingRight' || prop === 'paddingTop' || prop === 'paddingBottom') && value === '') {
          return '0px';
        }
        return value;
      },
    });
  }) as typeof window.getComputedStyle;
  await Promise.all([
    import('./resources/ResourceLibrary'),
    import('./task-center/TaskCenterWorkspace'),
    import('./TaskWorkbench'),
    import('./monitor/MonitorWorkspace'),
    import('./settings/ChannelSettings'),
  ]);
});

const prompt: ResourceView = { resource_id: 'evidence-prompt', version: '1', updated_at_ms: 1, definition: { kind: 'prompt', name: '核对证据', description: '整理已有材料', body: '  请核对每条结论的来源。\n保留原始引文。\n' } };
const skill: ResourceView = { resource_id: 'review-skill', version: '7', updated_at_ms: 1, definition: { kind: 'skill', name: '证据复核', description: '保留准确版本', files: [{ path: 'SKILL.md', byte_length: 42 }], native_format_verified: false } };
const mcp: ResourceView = { resource_id: 'paper-mcp', version: '3', updated_at_ms: 1, definition: { kind: 'mcp', name: '论文检索', description: '保留来源', transport: 'http', command: null, url: 'https://papers.invalid/mcp', args: [], env: {}, headers: {} } };
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

/** Reuse the chat fixture for each team's ordinary API; this router adds only project-level navigation. */
let refinementSeq = 0;
function setup(resources: ResourceView[] = [prompt, skill]) {
  const projectId = `refinement-${++refinementSeq}`;
  const makeTeam = (id: string, name: string) => chatBackend(project({
    project_id: projectId, name: '研究项目', conversation_id: id, conversation_name: name, default_conversation_id: 'default', conversation_count: 2,
    coordinator: { instance_id: 'codex-one', session_id: `session-${id}` }, mode: 'automatic', available_actions: ['send', 'pause', 'authorize'],
    authorization: { native_config: true, model_calls: true, used_turns: 1, max_turns: 10 },
    // Identical question/approval IDs deliberately require the conversation scope to distinguish them.
    pending_questions: [{ id: 'shared-question', task_id: null, question: `${name}的问题`, answer: null }],
    pending_approvals: [{ id: 'shared-approval', task_id: null, instance_id: 'codex-one', kind: 'shell', summary: `${name}的执行请求` }],
  }));
  const teams = { default: makeTeam('default', '方法探索'), beta: makeTeam('beta', '论文修订') };
  const draftVersions = new Map<string, number>();
  for (const team of Object.values(teams)) team.state.instances = team.state.instances.map(instance => ({ ...instance, availability: 'available' }));
  const summary = (team: ProjectSnapshot): TeamOverviewItem => ({ project_id: team.project_id, conversation_id: team.conversation_id!, name: team.conversation_name!, workspace: team.workspace, open: true, status: 'needs_attention',
    detail: { coordinator: null, collaborators: [], execution_active: false, total_tasks: 0, task_counts: { awaiting_authorization: 0, pending_execution: 0, running: 0, awaiting_review: 0, completed: 0, needs_attention: 0, paused: 0, cancelled: 0 }, attention: { questions: team.pending_questions.length, approvals: team.pending_approvals.length, recoveries: 0 }, work: [], work_total: 0 } });
  const transport = vi.fn<typeof fetch>(async (input, init) => {
    const url = new URL(String(input), 'http://localhost'); const path = url.pathname; const method = init?.method ?? 'GET';
    if (path === '/api/v1/service') return json({ service_id: 'refinement-service', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    if (path === '/api/v1/agent-config/resources') return json({ items: resources });
    if (path === `/api/v1/projects/${projectId}/conversations`) return json({ items: Object.values(teams).map(team => summary(team.state.project)) });
    if (path === `/api/v1/projects/${projectId}/team-overview`) return json({ project_id: projectId, items: Object.values(teams).map(team => summary(team.state.project)) });
    if (path === `/api/v1/projects/${projectId}/published-materials`) return json({ items: [] });
    const match = path.match(new RegExp(`^/api/v1/projects/${projectId}/conversations/(default|beta)(.*)$`));
    if (match) {
      const convId = match[1] as keyof typeof teams;
      const team = teams[convId];
      if (match[2] === '/open') return json(team.state.project);
      if (match[2] === '/ui-drafts') {
        if (method === 'GET') return json({ project_id: projectId, conversation_id: convId, items: [] });
        const body = JSON.parse(String(init?.body ?? '{}'));
        const key = `${convId}:${body.kind}:${body.key}`;
        const version = String((draftVersions.get(key) ?? 0) + 1);
        draftVersions.set(key, Number(version));
        return json({ project_id: projectId, conversation_id: convId, draft: { kind: body.kind, key: body.key, version, write_id: body.write_id, updated_at_ms: '1', value: body.value } });
      }
      return team.transport(`/api/v1/projects/${projectId}${match[2]}${url.search}`, init);
    }
    return teams.default.transport(input, init);
  });
  vi.stubGlobal('fetch', transport); saveToken('key'); render(<App/>);
  return {
    projectId, teams, transport,
    writes: () => transport.mock.calls.filter(([path, init]) => init?.method && init.method !== 'GET' && !String(path).endsWith('/open') && !String(path).endsWith('/ui-drafts') && !String(path).startsWith('/api/v1/app/update/')),
    targetFeedReads: () => transport.mock.calls.filter(([path]) => String(path).includes('/conversations/beta/feed')),
  };
}

async function enter() {
  await screen.findByRole('heading', { name: '方法探索' });
  await waitFor(() => expect(screen.getByRole('button', { name: /^选择主控/ })).toBeEnabled());
}
function openResources() { fireEvent.click(within(screen.getByRole('complementary', { name: '主导航' })).getByRole('button', { name: '资源库' })); }
async function openSavedTab(kind: 'Skills' | 'MCP' | '提示词') {
  openResources();
  const library = await screen.findByRole('region', { name: '资源库工作区' });
  fireEvent.click(within(library).getByRole('button', { name: kind }));
  if (kind !== '提示词') {
    fireEvent.click(within(library).getByRole('button', { name: /^已保存/ }));
  }
  return library;
}
async function openTaskManagement() {
  fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
  const palette = await screen.findByRole('dialog', { name: '搜索与快速打开' });
  fireEvent.click(within(palette).getByRole('option', { name: /任务管理/ }));
}
async function openMonitor() {
  fireEvent.click(within(screen.getByRole('complementary', { name: '主导航' })).getByRole('button', { name: /^任务中心/ }));
  const center = await screen.findByRole('region', { name: '任务中心' });
  fireEvent.click(within(center).getByRole('tab', { name: '监控与用量' }));
}
async function chooseProposal(name: string) {
  fireEvent.click(screen.getByRole('button', { name: '添加内容' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: /技能与资源/ }));
  fireEvent.click(await screen.findByRole('menuitem', { name: new RegExp(name) }));
  await screen.findByRole('button', { name: `移除资源提议：${name}` });
}
afterEach(() => { vi.unstubAllGlobals(); window.localStorage.clear(); });

describe('App refined navigation integration', () => {
  it.each([skill, mcp])('adds and removes $definition.kind proposals from the library without rewriting the authored message', async resource => {
    const b = setup([resource]); Object.assign(b.teams.default.state.project, { pending_questions: [], pending_approvals: [] });
    await enter(); const draft = screen.getByLabelText('发送给主控的消息'); const authored = '希望使用我指定的证据方法。\n保持这行说明。';
    fireEvent.change(draft, { target: { value: authored } });
    for (let index = 0; index < 2; index++) {
      await openSavedTab(resource.definition.kind === 'skill' ? 'Skills' : 'MCP');
      fireEvent.click(await screen.findByRole('button', { name: '请求使用' }));
      await waitFor(() => expect(draft).toHaveFocus()); expect(draft).toHaveValue(authored);
      expect(screen.getAllByRole('button', { name: `移除资源提议：${resource.definition.name}` })).toHaveLength(1);
    }
    fireEvent.click(screen.getByRole('button', { name: `移除资源提议：${resource.definition.name}` }));
    expect(screen.queryByLabelText('随消息发送的引用')).not.toBeInTheDocument(); expect(draft).toHaveValue(authored);
    fireEvent.click(screen.getByRole('button', { name: '发送消息' }));
    await waitFor(() => expect(b.writes()).toHaveLength(1)); const sent = JSON.parse(String(b.writes()[0][1]?.body));
    expect(sent.text).toBe(authored); expect(sent).not.toHaveProperty('resource_refs');
  });

  it('sends a reference-only tool proposal after slash selection, without generated message text', async () => {
    const b = setup([mcp]); Object.assign(b.teams.default.state.project, { pending_questions: [], pending_approvals: [] });
    await enter(); const draft = screen.getByLabelText('发送给主控的消息');
    fireEvent.change(draft, { target: { value: '/', selectionStart: 1, selectionEnd: 1 } });
    const picker = await screen.findByRole('region', { name: '快捷命令' });
    fireEvent.click(await within(picker).findByRole('option', { name: /论文检索/ }));
    await waitFor(() => expect(draft).toHaveFocus()); expect(draft).toHaveValue('');
    await chooseProposal('论文检索'); expect(screen.getAllByRole('button', { name: '移除资源提议：论文检索' })).toHaveLength(1); expect(draft).toHaveValue('');
    const send = screen.getByRole('button', { name: '发送消息' }); expect(send).toBeEnabled(); fireEvent.click(send);
    await waitFor(() => expect(b.writes()).toHaveLength(1));
    expect(JSON.parse(String(b.writes()[0][1]?.body))).toMatchObject({ text: '', resource_refs: [{ source: 'library', kind: 'mcp', name: '论文检索', resource_id: 'paper-mcp', version: '3' }] });
  });

  it('keeps proposal edits and cancellation separate from ordinary draft references, including an uncertain queued send', async () => {
    const b = setup([mcp, skill]);
    Object.assign(b.teams.default.state.project, { pending_questions: [], pending_approvals: [], status: 'running', coordinator_process: { state: 'running', session_id: 'session-default', native_confirmed: true, reason: null } });
    await enter(); const draft = screen.getByLabelText('发送给主控的消息');
    await chooseProposal('论文检索');
    const queueBtn = screen.getByRole('button', { name: '加入待发送队列' });
    await waitFor(() => expect(queueBtn).toBeEnabled()); fireEvent.click(queueBtn);
    expect(await screen.findByRole('region', { name: '待发送草稿' })).toHaveTextContent('资源使用提议');
    fireEvent.change(draft, { target: { value: '继续保留我的普通草稿' } }); await chooseProposal('证据复核');
    fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' })); expect(draft).toHaveValue('');
    expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent('论文检索 · v3');
    fireEvent.click(screen.getByRole('button', { name: '移除资源提议：论文检索' })); await chooseProposal('证据复核');
    fireEvent.click(screen.getByRole('button', { name: '取消编辑' })); expect(draft).toHaveValue('继续保留我的普通草稿');
    expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent('证据复核 · v7');
    fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' }));
    expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent('论文检索 · v3');
    fireEvent.click(screen.getByRole('button', { name: '移除资源提议：论文检索' })); await chooseProposal('证据复核');
    fireEvent.click(screen.getByRole('button', { name: '保存待发送草稿' })); expect(draft).toHaveValue('继续保留我的普通草稿');
    b.teams.default.state.failNextMessage = true;
    b.teams.default.state.project = { ...b.teams.default.state.project, version: '2', status: 'idle', coordinator_process: { state: 'ready', session_id: 'session-default', native_confirmed: true, reason: null } };
    fireEvent(window, new Event('focus')); const send = await screen.findByRole('button', { name: '发送第 1 条待发送草稿' });
    await waitFor(() => expect(send).toBeEnabled()); fireEvent.click(send); await screen.findByRole('alert');
    fireEvent(window, new Event('focus')); await screen.findByRole('button', { name: '重试原请求' });
    const request = b.writes()[0][1]?.body; expect(JSON.parse(String(request))).toMatchObject({ text: '', resource_refs: [{ source: 'library', kind: 'skill', name: '证据复核', resource_id: 'review-skill', version: '7' }] });
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.writes()).toHaveLength(2));
    expect(b.writes()[1][1]?.body).toBe(request); await waitFor(() => expect(screen.queryByRole('region', { name: '待发送草稿' })).not.toBeInTheDocument());
    expect(draft).toHaveValue('继续保留我的普通草稿'); expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent('证据复核 · v7');
    fireEvent.click(screen.getByRole('button', { name: '移除资源提议：证据复核' }));
  });

  it.each(['资源库', '任务管理', '监控工作台', '设置'])('returns from %s to the same mounted draft with one action and no command', async destination => {
    const b = setup(); await enter();
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' }) as HTMLTextAreaElement;
    fireEvent.change(input, { target: { value: '暂不发送的分析问题' } });
    if (destination === '资源库') openResources();
    else if (destination === '任务管理') await openTaskManagement();
    else if (destination === '监控工作台') await openMonitor();
    else navigateTo(destination);
    const back = destination === '设置'
      ? within(await screen.findByRole('complementary', { name: '设置导航' })).getByRole('button', { name: '返回工作台' })
      : destination === '任务管理' || destination === '监控工作台'
        ? within(await screen.findByRole('region', { name: '任务中心' })).getByRole('button', { name: '返回对话' })
        : await screen.findByRole('button', { name: '返回对话' });
    fireEvent.click(back); await waitFor(() => expect(input).toHaveFocus());
    expect(screen.getByRole('textbox', { name: '发送给主控的消息' })).toBe(input);
    expect(input).toHaveValue('暂不发送的分析问题'); expect(input.selectionStart).toBe(input.value.length);
    expect(b.writes()).toHaveLength(0); expect(b.targetFeedReads()).toHaveLength(0);
  });

  it('preserves an exact resource proposal and the separate ordinary draft through a real resource roundtrip and queue edit', async () => {
    const b = setup();
    Object.assign(b.teams.default.state.project, { pending_questions: [], pending_approvals: [], status: 'running', coordinator_process: { state: 'running', session_id: 'session-default', native_confirmed: true, reason: null } });
    await enter(); await openSavedTab('Skills');
    fireEvent.click(await screen.findByRole('button', { name: '请求使用' }));
    await waitFor(() => expect(screen.getByLabelText('发送给主控的消息')).toHaveFocus());
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('');
    expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent('证据复核 · v7');
    const queueBtn = screen.getByRole('button', { name: '加入待发送队列' });
    await waitFor(() => expect(queueBtn).toBeEnabled()); fireEvent.click(queueBtn);
    const draft = screen.getByLabelText('发送给主控的消息'); fireEvent.change(draft, { target: { value: '仍在编辑的普通草稿' } });
    openResources(); fireEvent.click(screen.getByRole('button', { name: '返回对话' }));
    await waitFor(() => expect(draft).toHaveFocus()); expect(draft).toHaveValue('仍在编辑的普通草稿');
    expect(screen.getByRole('region', { name: '待发送草稿' })).toHaveTextContent('1 个引用');
    fireEvent.click(screen.getByRole('button', { name: '编辑第 1 条待发送草稿' }));
    expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent('证据复核 · v7');
    fireEvent.click(screen.getByRole('button', { name: '取消编辑' })); expect(draft).toHaveValue('仍在编辑的普通草稿');
    b.teams.default.state.project = { ...b.teams.default.state.project, version: '2', status: 'idle', coordinator_process: { state: 'ready', session_id: 'session-default', native_confirmed: true, reason: null } };
    fireEvent(window, new Event('focus'));
    await waitFor(() => expect(screen.getByRole('button', { name: '发送第 1 条待发送草稿' })).toBeEnabled());
    expect(b.writes()).toHaveLength(0); fireEvent.click(screen.getByRole('button', { name: '发送第 1 条待发送草稿' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: '待发送草稿' })).not.toBeInTheDocument());
    expect(JSON.parse(String(b.writes()[0][1]?.body))).toMatchObject({ text: '', resource_refs: [{ source: 'library', kind: 'skill', name: '证据复核', resource_id: 'review-skill', version: '7' }] });
    expect(draft).toHaveValue('仍在编辑的普通草稿');
  });
  it('appends a full-page resource to the ordinary draft and returns focus to its end without sending', async () => {
    const b = setup(); await enter();
    const draft = screen.getByRole('textbox', { name: '发送给主控的消息' }) as HTMLTextAreaElement;
    fireEvent.change(draft, { target: { value: '原有普通草稿' } }); draft.setSelectionRange(2, 2);
    const library = await openSavedTab('提示词');
    fireEvent.click(await within(library).findByRole('button', { name: '填入草稿' }));
    const expected = `原有普通草稿\n${prompt.definition.kind === 'prompt' ? prompt.definition.body : ''}`;
    await waitFor(() => expect(draft).toHaveFocus());
    expect(draft).toHaveValue(expected); expect(draft.selectionStart).toBe(expected.length); expect(draft.selectionEnd).toBe(expected.length);
    expect(screen.getByRole('heading', { name: '方法探索' })).toBeVisible(); expect(screen.queryByRole('region', { name: '资源库工作区' })).not.toBeInTheDocument();
    expect(b.writes()).toHaveLength(0); expect(b.targetFeedReads()).toHaveLength(0);
  });

  it('keeps the draft and reports the reference limit without claiming an unsuccessful insertion', async () => {
    const items = Array.from({ length: 17 }, (_, index) => ({ ...skill, resource_id: `review-${index}`, definition: { ...skill.definition, name: `证据复核 ${index}` } }));
    const b = setup(items); await enter();
    const draft = screen.getByRole('textbox', { name: '发送给主控的消息' });
    async function requestSavedSkill(name: string) {
      await openSavedTab('Skills');
      fireEvent.change(screen.getByLabelText('搜索资源'), { target: { value: name } });
      const row = (await screen.findByText(name, { selector: 'strong' })).closest('li')!;
      fireEvent.click(within(row).getByRole('button', { name: '请求使用' }));
    }
    for (const item of items.slice(0, 16)) {
      await requestSavedSkill(item.definition.name);
      await waitFor(() => expect(draft).toHaveFocus());
    }
    const previous = (draft as HTMLTextAreaElement).value;
    await requestSavedSkill('证据复核 16');
    expect(await screen.findByText('每条消息最多附 16 个资源提议。')).toBeVisible();
    expect(screen.getByRole('region', { name: '资源库工作区' })).toBeVisible();
    expect(screen.queryByText('已将「证据复核 16」填入草稿。')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '返回对话' })); expect(draft).toHaveValue(previous);
    expect(screen.getAllByRole('button', { name: /^移除资源提议：/ })).toHaveLength(16);
    fireEvent.click(screen.getByRole('button', { name: '移除资源提议：证据复核 0' }));
    await requestSavedSkill('证据复核 16');
    await waitFor(() => expect(draft).toHaveFocus()); expect(draft).toHaveValue(previous); expect(screen.getByLabelText('随消息发送的引用')).toHaveTextContent('证据复核 16 · v7');
    for (const remove of screen.getAllByRole('button', { name: /^移除资源提议：/ })) fireEvent.click(remove);
    expect(b.writes()).toHaveLength(0);
  }, 30000);

  it.each(['questions', 'approvals'] as const)('hands monitor %s to the exact target only after checking the open result', async kind => {
    const b = setup(); await enter();
    const pending = deferred<ProjectSnapshot>(); const open = vi.spyOn(ApiClient.prototype, 'openConversation').mockReturnValueOnce(pending.promise);
    await openMonitor();
    const target = await screen.findByRole('article', { name: '论文修订' });
    const action = within(target).getByRole('button', { name: kind === 'questions' ? '待答问题 1' : '待审批 1' });
    fireEvent.click(action);
    expect(open).toHaveBeenCalledWith(b.projectId, 'beta', { command_id: expect.any(String) });
    expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
    expect(screen.queryByText('论文修订的问题')).not.toBeInTheDocument();
    expect(screen.queryByRole('dialog', { name: '确认执行请求', hidden: true })).not.toBeInTheDocument();
    expect(b.targetFeedReads()).toHaveLength(0);
    const wrong = kind === 'questions' ? b.teams.default.state.project : { ...b.teams.beta.state.project, project_id: 'another-project' };
    await act(async () => pending.resolve(wrong));
    expect(await screen.findByText('打开结果不属于所选对话，请重新核对。')).toBeVisible();
    expect(screen.getByRole('region', { name: '监控工作台' })).toBeVisible();
    expect(screen.queryByRole('region', { name: '回答主控问题' })).not.toBeInTheDocument();
    expect(screen.queryByText('论文修订的问题')).not.toBeInTheDocument();
    expect(screen.queryByRole('dialog', { name: '确认执行请求', hidden: true })).not.toBeInTheDocument();
    expect(b.targetFeedReads()).toHaveLength(0);

    fireEvent.click(action);
    if (kind === 'questions') {
      const panel = await screen.findByRole('region', { name: '回答主控问题' });
      expect(panel).toHaveTextContent('论文修订的问题'); expect(panel).not.toHaveTextContent('方法探索的问题');
    } else {
      const dialog = await screen.findByRole('dialog', { name: '确认执行请求' });
      expect(dialog).toHaveTextContent('论文修订的执行请求'); expect(dialog).not.toHaveTextContent('方法探索的执行请求');
    }
    expect(open).toHaveBeenCalledTimes(2); expect(b.writes()).toHaveLength(0);
  });

  it('returns the topbar attention shortcut to the current pending view without opening another conversation', async () => {
    const b = setup(); await enter(); const open = vi.spyOn(ApiClient.prototype, 'openConversation');
    expect(screen.queryByRole('button', { name: '关闭右栏' })).not.toBeInTheDocument();
    fireEvent.change(screen.getByRole('textbox', { name: '发送给主控的消息' }), { target: { value: '仍未发送的当前草稿' } });
    openResources(); await screen.findByRole('region', { name: '资源库工作区' });
    fireEvent.click(screen.getByRole('button', { name: '查看待处理事项：2 项' }));
    const pending = await screen.findByRole('region', { name: '待处理事项' });
    expect(pending).toHaveTextContent('方法探索的问题'); expect(pending).toHaveTextContent('方法探索的执行请求');
    expect(screen.getByRole('button', { name: '关闭右栏' })).toBeVisible();
    expect(screen.getByRole('textbox', { name: '发送给主控的消息' })).toHaveValue('仍未发送的当前草稿');
    expect(screen.queryByRole('region', { name: '资源库工作区' })).not.toBeInTheDocument();
    expect(screen.queryByRole('dialog', { name: '确认执行请求' })).not.toBeInTheDocument();
    expect(open).not.toHaveBeenCalled(); expect(b.targetFeedReads()).toHaveLength(0); expect(b.writes()).toHaveLength(0);
    await waitFor(() => expect(within(pending).getByRole('heading', { name: '待处理事项 2' })).toHaveFocus());
  });
  it('uses the same complete attention count for actionable recovery and handoff recovery in chat and external pages while ignoring stale not_queued history', async () => {
    const b = setup();
    const preview = coordinatorPreview();
    Object.assign(b.teams.default.state.project, {
      pending_questions: [],
      pending_approvals: [],
      handoff_pending: true,
      handoff_recovery: { command_id: 'original-handoff', expected_version: preview.version, instance_id: preview.to!.instance_id, executor_ids: preview.executor_ids, mode: preview.mode, handoff: { expected_preview: preview, note: '保留交接说明' } },
      recovery_items: [{ session_id: 'exact-session', instance_id: 'codex-one', role: 'executor', task_id: 'exact-task', run_id: 'exact-run', revision: 1, can_resume: true, can_end: true, can_start_new: false, reason: '进程结束结果尚未确认' }],
      question_history: [{ id: 'saved-answer', task_id: null, run_id: null, instance_id: 'codex-one', revision: null, dependent_work: null, question: '已保存待投递', answer: '按原计划', answered_by: 'user', answers: [], native: { input: { kind: 'input', placeholder: null }, cancelled: false, response_delivery: 'not_queued' } }],
    });
    await enter(); expect(screen.getByRole('button', { name: '查看待处理事项' })).toHaveTextContent('待处理 2');
    openResources(); fireEvent.click(screen.getByRole('button', { name: '查看待处理事项：2 项' }));
    const list = await screen.findByRole('region', { name: '待处理事项' });
    expect(list).toHaveTextContent('执行者运行待核对'); expect(list).toHaveTextContent('主控交接待恢复');
    expect(list).not.toHaveTextContent('答复投递待处理');
    await waitFor(() => expect(within(list).getByRole('heading', { name: '待处理事项 2' })).toHaveFocus());
    expect(b.writes()).toHaveLength(0);
  });
});
