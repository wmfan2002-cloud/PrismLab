import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import { instances, project } from '../test/chatFixtures';
import { feedResponse } from '../test/feedFixtures';
import { error, json } from '../test/fixtures';
import { material } from '../test/materialFixtures';
import type { MaterialUpdate, MaterialView } from '../materials/types';
import type { ProjectSnapshot } from './types';
import { chooseContext } from '../test/navigation';

type Team = { snapshot: ProjectSnapshot; assistant: string; versions: MaterialView[] };
const MATERIAL_ID = 'same-material';
function team(projectId: string, conversationId: string, projectName: string, conversationName: string, assistant: string, title: string, text: string): Team {
  return {
    snapshot: project({ project_id: projectId, name: projectName, workspace: `D:/study/${projectId}`, conversation_id: conversationId, conversation_name: conversationName, default_conversation_id: 'default', conversation_count: projectId === 'p' ? 2 : 1,
      coordinator: { instance_id: instances[0].instance_id, session_id: `session-${projectId}-${conversationId}` }, mode: 'automatic', available_actions: ['send', 'pause', 'authorize'],
      authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 } }),
    assistant, versions: [material({ material_id: MATERIAL_ID, title, content: { ...material().content, text } })],
  };
}
const originalScrollTo = HTMLElement.prototype.scrollTo;
function backend() {
  const teams: Record<string, Record<string, Team>> = {
    p: { default: team('p', 'default', '研究项目', '方法探索', '方法助手', '方法探索的依据', '方法组保留的第一版依据。'), beta: team('p', 'beta', '研究项目', '论文修订', '写作助手', '论文修订的依据', '论文组自己的第一版依据。') },
    q: { default: team('q', 'default', '另一个项目', '独立开发', '开发助手', '独立项目的依据', '另一个项目的第一版依据。') },
  };
  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const url = new URL(String(input), 'http://localhost'); const path = url.pathname; const method = init?.method ?? 'GET';
    if (path === '/api/v1/service') return json({ service_id: 'pinned-material-test', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    if (path === '/api/v1/projects') return json({ items: Object.values(teams).map(projectTeams => projectTeams.default.snapshot) });
    const projectMatch = path.match(/^\/api\/v1\/projects\/([^/]+)(.*)$/); if (!projectMatch) return error('not_found', 404);
    const [, projectId, suffix] = projectMatch; const projectTeams = teams[projectId]; if (!projectTeams) return error('not_found', 404);
    if (suffix === '/open') return json(projectTeams.default.snapshot);
    if (suffix === '/conversations') return json({ items: Object.values(projectTeams).map(({ snapshot }) => ({ project_id: projectId, conversation_id: snapshot.conversation_id, name: snapshot.conversation_name, workspace: snapshot.workspace, open: true, status: snapshot.status })) });
    const conversationMatch = suffix.match(/^\/conversations\/([^/]+)(.*)$/); if (!conversationMatch) return error('not_found', 404);
    const [, conversationId, route] = conversationMatch; const current = projectTeams[conversationId]; if (!current) return error('not_found', 404);
    if (route === '' || route === '/open') return json(current.snapshot);
    if (route === '/instances') return json({ items: [{ ...instances[0], label: current.assistant, availability: 'available', detail: null }] });
    if (route === '/tasks' || route === '/task-records' || route === '/sessions') return json({ items: [], next_after: null });
    if (route === '/ui-drafts' && method === 'GET') return json({ project_id: projectId, conversation_id: conversationId, items: [] });
    if (route === '/ui-drafts' && method === 'PUT') {
      const body = JSON.parse(String(init?.body));
      return json({ project_id: projectId, conversation_id: conversationId, draft: { ...body, version: String(Number(body.expected_version) + 1), updated_at_ms: '1' } });
    }
    if (route === '/feed') return json(feedResponse());
    const latest = current.versions.at(-1)!;
    if (route === '/materials') return json({ items: [{ ...latest, content: { ...latest.content, text: null } }], total: 1, next_after: null });
    if (route === `/materials/${MATERIAL_ID}/versions`) return json({ items: current.versions.map(value => ({ ...value, latest_version: latest.version, content: { ...value.content, text: null } })).reverse(), total: current.versions.length, next_after: null });
    if (route === `/materials/${MATERIAL_ID}` && method === 'PUT') {
      const body = JSON.parse(String(init?.body)) as MaterialUpdate;
      if (body.expected_version !== latest.version) return error('version_conflict', 409);
      const version = String(BigInt(latest.version) + 1n);
      const next: MaterialView = { ...latest, version, latest_version: version, title: body.title, category: body.category, tags: body.tags, change_note: body.change_note, origin: body.origin, inputs: body.inputs, content: { ...latest.content, text: body.content.kind === 'markdown' ? body.content.text : null } };
      current.versions.push(next); return json(next);
    }
    if (route === `/materials/${MATERIAL_ID}` && method === 'GET') {
      const version = url.searchParams.get('version'); const found = version ? current.versions.find(value => value.version === version) : latest;
      return found ? json({ ...found, latest_version: latest.version }) : error('not_found', 404);
    }
    return error('not_found', 404);
  });
  vi.stubGlobal('fetch', transport);
  if (typeof globalThis.ResizeObserver === 'undefined') {
    vi.stubGlobal('ResizeObserver', class ResizeObserver { observe() {} unobserve() {} disconnect() {} });
  }
  if (typeof HTMLElement.prototype.scrollTo !== 'function') {
    HTMLElement.prototype.scrollTo = (() => {}) as typeof HTMLElement.prototype.scrollTo;
  }
  saveToken('key'); render(<App/>);
  return { teams, transport };
}

afterEach(() => { HTMLElement.prototype.scrollTo = originalScrollTo; window.localStorage.clear(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
async function enterProject(name = '研究项目', conversation = '方法探索', assistant = '方法助手') {
  const entry = screen.queryByRole('region', { name: '选择项目' });
  if (entry) fireEvent.click(within(entry).getByRole('button', { name: new RegExp(`^${name}`) }));
  await screen.findByRole('heading', { name: conversation, level: 1 });
  // Resolve accessible controls once; polling the whole preserved-chat tree repeatedly can starve the render being awaited.
  const picker = await within(screen.getByLabelText('主控、模型与思考深度')).findByRole('button', { name: `选择主控（当前 ${assistant}）` });
  expect(picker).toBeVisible(); expect(picker).toHaveTextContent(assistant);
  const tools = screen.getByLabelText('对话工具', { selector: 'button' });
  await waitFor(() => { expect(tools).toBeVisible(); expect(tools).toBeEnabled(); });
}
async function switchTeam(name: string, assistant: string) {
  const nav = screen.getByRole('complementary', { name: '主导航' });
  const group = await within(nav).findByRole('group', { name: '研究项目 的对话' });
  const button = await within(group).findByRole('button', { name });
  await waitFor(() => expect(button).toBeEnabled()); fireEvent.click(button); await screen.findByRole('heading', { name, level: 1 });
  const picker = await within(screen.getByLabelText('主控、模型与思考深度')).findByRole('button', { name: `选择主控（当前 ${assistant}）` });
  expect(picker).toBeVisible(); expect(picker).toHaveTextContent(assistant);
}
function chooseSideView(label: '任务' | '资料' | '固定资料') {
  if (label !== '固定资料') {
    const back = screen.queryByRole('button', { name: '返回资料列表' }) ?? screen.queryByRole('button', { name: '返回文件列表' });
    if (back) fireEvent.click(back);
  }
  chooseContext(label);
}
async function pinFromLibrary(title: string) {
  chooseContext('资料'); fireEvent.click(screen.getByRole('button', { name: '管理资料' }));
  const dialog = await screen.findByRole('dialog', { name: '本对话资料' });
  fireEvent.click(await within(dialog).findByRole('button', { name: new RegExp(title) })); const pin = await within(dialog).findByRole('button', { name: '固定在聊天旁' });
  await waitFor(() => expect(pin).toBeEnabled()); fireEvent.click(pin);
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  const dock = await screen.findByRole('region', { name: '固定资料版本' }); expect(await within(dock).findByRole('tab', { name: `${title} · v1` })).toHaveAttribute('aria-selected', 'true'); return dock;
}
async function chooseAnotherProject() {
  const nav = screen.getByRole('complementary', { name: '主导航' }); const button = within(nav).getByRole('button', { name: '返回项目入口' });
  await waitFor(() => expect(button).toBeEnabled()); fireEvent.click(button);
  await screen.findByRole('region', { name: '选择项目' });
}

describe('App conversation-scoped pinned material consumer', () => {
  it.each(['expanded', 'compact', 'drawer'])('returns from resources to a usable composer after %s reading, preserving the exact reader', async mode => {
    if (mode === 'compact') { const bounds = HTMLElement.prototype.getBoundingClientRect; vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) { return this.classList.contains('chat-workspace') ? { width: 790, right: 790, left: 0, top: 0, bottom: 800, height: 800, x: 0, y: 0, toJSON() {} } : bounds.call(this); }); }
    if (mode === 'drawer') vi.spyOn(window, 'matchMedia').mockImplementation(query => ({ matches: query.includes('1030'), addEventListener: vi.fn(), removeEventListener: vi.fn() }) as unknown as MediaQueryList);
    backend(); await enterProject(); const input = screen.getByLabelText('发送给主控的消息') as HTMLTextAreaElement;
    fireEvent.change(input, { target: { value: '返回后继续编辑' } }); const dock = await pinFromLibrary('方法探索的依据');
    const reader = within(dock).getByRole('region', { name: '固定资料阅读区' }); reader.scrollTop = 193; fireEvent.scroll(reader);
    if (mode === 'expanded') fireEvent.click(screen.getByRole('button', { name: '放大阅读' }));
    fireEvent.click(within(screen.getByRole('complementary', { name: '主导航' })).getByRole('button', { name: '资源库' }));
    fireEvent.click(screen.getByRole('button', { name: '返回对话' }));
    await waitFor(() => expect(input).toHaveFocus()); expect(input).toBeVisible(); expect(input.closest('[hidden], [inert]')).toBeNull();
    expect(input).toHaveValue('返回后继续编辑'); expect(input.selectionStart).toBe(input.value.length);
    chooseContext('固定资料'); const restored = await screen.findByRole('region', { name: '固定资料版本' });
    expect(within(restored).getByText('v1')).toBeVisible(); expect(await within(restored).findByText('方法组保留的第一版依据。')).toBeVisible();
    await waitFor(() => expect(within(restored).getByRole('region', { name: '固定资料阅读区' }).scrollTop).toBe(193));
  });
  it('focuses the reader after an explicit shelf or library pin without moving focus on later updates', async () => {
    backend(); await enterProject(); chooseContext('资料');
    const row = await screen.findByRole('button', { name: /^方法探索的依据 / }); row.focus(); fireEvent.click(row);
    let reading = await screen.findByRole('region', { name: '固定资料阅读区' }); await waitFor(() => expect(reading).toHaveFocus());
    const draft = screen.getByLabelText('发送给主控的消息'); draft.focus(); fireEvent.change(draft, { target: { value: '继续核对当前版本。' } }); expect(draft).toHaveFocus();
    fireEvent.click(screen.getByRole('button', { name: '查看完整资料' })); const dialog = await screen.findByRole('dialog', { name: '本对话资料' });
    const pin = await within(dialog).findByRole('button', { name: '固定在聊天旁' }); await waitFor(() => expect(pin).toBeEnabled()); pin.focus(); fireEvent.click(pin);
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); reading = screen.getByRole('region', { name: '固定资料阅读区' }); await waitFor(() => expect(reading).toHaveFocus());
    expect(draft).toHaveValue('继续核对当前版本。');
    fireEvent.click(screen.getByRole('button', { name: '收起阅读区' }));
    expect(screen.queryByRole('region', { name: '固定资料阅读区' })).not.toBeInTheDocument();
    expect(screen.getByRole('heading', { name: '本对话资料' })).toHaveFocus();
  });

  it('returns to the pinned paragraph after inspecting a pending question without answering or sending a message', async () => {
    const b = backend(); b.teams.p.default.snapshot.pending_questions = [{ id: 'q-reading', task_id: null, question: '先核对哪一份资料？', answer: null }];
    await enterProject(); const dock = await pinFromLibrary('方法探索的依据'); const reading = dock.querySelector<HTMLElement>('.material-dock-reading')!;
    reading.scrollTop = 237; fireEvent.scroll(reading); fireEvent.click(screen.getByRole('button', { name: '查看待处理事项' }));
    fireEvent.click(screen.getByRole('button', { name: /先核对哪一份资料/ })); const dialog = await screen.findByRole('region', { name: '回答主控问题' });
    expect(within(dialog).getByText('先核对哪一份资料？')).toBeVisible(); fireEvent.click(within(dialog).getByRole('button', { name: '收起' }));
    chooseContext('固定资料'); expect(reading.scrollTop).toBe(237); expect(reading).toHaveFocus();
    expect(b.teams.p.default.snapshot.pending_questions[0].answer).toBeNull(); expect(b.transport.mock.calls.some(([path, init]) => /\/(answer|messages|authorize|dispatch)$/.test(String(path)) && init?.method === 'POST')).toBe(false);
  });

  it.each([false, true])('reveals and focuses an inline answer after opening it from the reading task drawer (narrow: %s)', async narrow => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: narrow, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    const b = backend(); b.teams.p.default.snapshot.pending_questions = [{ id: 'reading-question', task_id: null, question: '应采用哪个实验条件？', answer: null }];
    await enterProject(); const draft = screen.getByLabelText('发送给主控的消息'); fireEvent.change(draft, { target: { value: '独立普通草稿' } });
    await pinFromLibrary('方法探索的依据'); if (!narrow) fireEvent.click(screen.getByRole('button', { name: '放大阅读' }));
    fireEvent.click(screen.getByRole('button', { name: '查看待处理事项' })); const card = screen.getByRole('button', { name: /需要你的答复 应采用哪个实验条件/ }); card.focus(); fireEvent.click(card);
    const question = await screen.findByRole('region', { name: '回答主控问题' }); const answer = within(question).getByLabelText('你的答复');
    await waitFor(() => expect(answer).toHaveFocus()); expect(question.closest('[hidden], [inert]')).toBeNull(); expect(draft).toHaveValue('独立普通草稿');
    if (narrow) expect(screen.queryByRole('complementary', { name: '协作与固定资料' })).not.toBeInTheDocument();
    else expect(screen.getByRole('complementary', { name: '协作与固定资料' })).toBeVisible();
    fireEvent.change(answer, { target: { value: '仍在核对的答复' } });
    chooseContext('任务'); fireEvent.click(screen.getByRole('button', { name: /需要你的答复 应采用哪个实验条件/ }));
    await waitFor(() => expect(answer).toHaveFocus()); expect(answer).toHaveValue('仍在核对的答复'); expect(screen.getByRole('region', { name: '回答主控问题' })).toBe(question);
    fireEvent.click(within(question).getByRole('button', { name: '收起' }));
    chooseContext('任务'); fireEvent.click(screen.getByRole('button', { name: /需要你的答复 应采用哪个实验条件/ }));
    expect(await screen.findByLabelText('你的答复')).toHaveValue('仍在核对的答复'); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('独立普通草稿');
    expect(b.transport.mock.calls.some(([path, init]) => /\/(answer|messages|authorize|dispatch)$/.test(String(path)) && init?.method === 'POST')).toBe(false);
  });
  it('returns directly to a pinned reading position after closing the sidebar', async () => {
    backend(); await enterProject(); const dock = await pinFromLibrary('方法探索的依据');
    const reading = dock.querySelector<HTMLElement>('.material-dock-reading')!; reading.scrollTop = 137; fireEvent.scroll(reading);
    fireEvent.click(screen.getByRole('button', { name: '关闭右栏' }));
    chooseContext('固定资料');
    const restored = await screen.findByRole('region', { name: '固定资料版本' }); await within(restored).findByText('方法组保留的第一版依据。');
    await waitFor(() => expect(restored.querySelector('.material-dock-reading')?.scrollTop).toBe(137));
    expect(screen.getByRole('region', { name: '固定资料阅读区' })).toHaveFocus();
    fireEvent.click(within(restored).getByRole('button', { name: '回到开头' })); expect(restored.querySelector('.material-dock-reading')?.scrollTop).toBe(0);
  });

  it('restores separate same-ID reading positions and focuses the destination conversation after switching teams', async () => {
    backend(); await enterProject(); let dock = await pinFromLibrary('方法探索的依据');
    let reading = dock.querySelector<HTMLElement>('.material-dock-reading')!; reading.scrollTop = 137; fireEvent.scroll(reading);
    await switchTeam('论文修订', '写作助手'); expect(screen.getByRole('heading', { name: '论文修订', level: 1 })).toHaveFocus();
    dock = await pinFromLibrary('论文修订的依据'); reading = dock.querySelector<HTMLElement>('.material-dock-reading')!; reading.scrollTop = 286; fireEvent.scroll(reading);
    await switchTeam('方法探索', '方法助手'); dock = await screen.findByRole('region', { name: '固定资料版本' }); await within(dock).findByText('方法组保留的第一版依据。');
    await waitFor(() => expect(dock.querySelector('.material-dock-reading')?.scrollTop).toBe(137)); expect(screen.getByRole('heading', { name: '方法探索', level: 1 })).toHaveFocus();
    expect(screen.queryByText('论文组自己的第一版依据。')).not.toBeInTheDocument();
    await switchTeam('论文修订', '写作助手'); dock = await screen.findByRole('region', { name: '固定资料版本' }); await within(dock).findByText('论文组自己的第一版依据。');
    await waitFor(() => expect(dock.querySelector('.material-dock-reading')?.scrollTop).toBe(286));
  });

  it('keeps v1 pinned after saving v2 through the real material editor and preserves the chat draft across side views', async () => {
    const b = backend(); await enterProject(); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '先核对固定依据，再讨论补充实验。' } });
    let dock = await pinFromLibrary('方法探索的依据'); expect(within(dock).getByText('方法组保留的第一版依据。')).toBeVisible();
    const reading = within(dock).getByRole('region', { name: '固定资料阅读区' }); reading.scrollTop = 137; fireEvent.scroll(reading);
    fireEvent.click(within(dock).getByRole('button', { name: '查看完整资料' })); const dialog = await screen.findByRole('dialog', { name: '本对话资料' });
    fireEvent.click(await within(dialog).findByRole('button', { name: '编辑资料' }));
    fireEvent.change(within(dialog).getByLabelText('记录正文'), { target: { value: '新增第二版的补充实验条件。' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '保存新版本' })); const savedPreview = await within(dialog).findByRole('region', { name: '版本内容' }); expect(await within(savedPreview).findByText('新增第二版的补充实验条件。')).toBeVisible();
    expect(b.teams.p.default.versions.at(-1)?.version).toBe('2'); fireEvent.click(within(dialog).getByRole('button', { name: '关闭对话框' }));
    dock = screen.getByRole('region', { name: '固定资料版本' }); expect(within(dock).getByText('v1')).toBeVisible(); expect(within(dock).getByText('方法组保留的第一版依据。')).toBeVisible();
    expect(within(dock).queryByText('新增第二版的补充实验条件。')).not.toBeInTheDocument();
    chooseSideView('任务');
    expect(screen.getByRole('region', { name: '任务与运行' })).toBeVisible(); expect(dock).not.toBeVisible(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('先核对固定依据，再讨论补充实验。');
    chooseSideView('固定资料'); expect(dock).toBeVisible(); expect(within(dock).getByText('v1')).toBeVisible();
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('先核对固定依据，再讨论补充实验。');
    fireEvent.click(within(dock).getByRole('button', { name: '查看完整资料' })); const reopened = await screen.findByRole('dialog', { name: '本对话资料' });
    expect(await within(reopened).findByText('方法组保留的第一版依据。')).toBeVisible(); expect(within(reopened).getByRole('button', { name: '查看最新版本 v2' })).toBeVisible();
    expect(reading.scrollTop).toBe(137); fireEvent.click(within(reopened).getByRole('button', { name: '查看最新版本 v2' }));
    await within(reopened).findByText('新增第二版的补充实验条件。'); fireEvent.click(within(reopened).getByRole('button', { name: '固定在聊天旁' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); dock = screen.getByRole('region', { name: '固定资料版本' });
    expect(within(dock).getByText('v2')).toBeVisible(); expect(within(dock).getByRole('region', { name: '固定资料阅读区' }).scrollTop).toBe(0);
    await waitFor(() => expect(within(dock).getByRole('region', { name: '固定资料阅读区' })).toHaveFocus());
    expect(b.transport.mock.calls.some(([path, init]) => /\/(messages|authorize|dispatch)$/.test(String(path)) && init?.method === 'POST')).toBe(false);
  });

  it('keeps same-ID material pins and drafts independent across two conversations and restores both on return', async () => {
    const b = backend(); await enterProject(); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '方法组的草稿' } }); await pinFromLibrary('方法探索的依据');
    await switchTeam('论文修订', '写作助手'); expect(screen.queryByRole('region', { name: '固定资料版本' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '打开右栏' })); expect(screen.queryByRole('button', { name: '继续阅读' })).not.toBeInTheDocument(); fireEvent.keyDown(screen.getByRole('button', { name: '任务' }), { key: 'Escape' }); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('');
    expect(b.transport.mock.calls.some(([path]) => String(path).includes('/conversations/beta/materials'))).toBe(false);
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '论文组的草稿' } }); await pinFromLibrary('论文修订的依据');
    await switchTeam('方法探索', '方法助手'); let dock = await screen.findByRole('region', { name: '固定资料版本' });
    expect(await within(dock).findByText('方法组保留的第一版依据。')).toBeVisible(); expect(within(dock).getByText('v1')).toBeVisible(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('方法组的草稿');
    await switchTeam('论文修订', '写作助手'); dock = await screen.findByRole('region', { name: '固定资料版本' });
    expect(await within(dock).findByText('论文组自己的第一版依据。')).toBeVisible(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('论文组的草稿');
    fireEvent.click(within(dock).getByRole('button', { name: '收起阅读区' })); expect(screen.queryByRole('region', { name: '固定资料版本' })).not.toBeInTheDocument();
    await switchTeam('方法探索', '方法助手'); dock = await screen.findByRole('region', { name: '固定资料版本' }); expect(await within(dock).findByText('方法组保留的第一版依据。')).toBeVisible();
  });

  it('hides the reader without deleting its tabs or positions when a third version is later pinned', async () => {
    const b = backend(); await enterProject(); let dock = await pinFromLibrary('方法探索的依据');
    let reading = within(dock).getByRole('region', { name: '固定资料阅读区' }); reading.scrollTop = 137; fireEvent.scroll(reading);
    const original = b.teams.p.default.versions[0];
    b.teams.p.default.versions.push({ ...original, version: '2', latest_version: '2', content: { ...original.content, text: '第二版依据。' } });
    chooseSideView('资料'); let row = await screen.findByRole('button', { name: /^方法探索的依据 / }); await waitFor(() => expect(row).toHaveTextContent('v2')); fireEvent.click(row);
    dock = screen.getByRole('region', { name: '固定资料版本' }); await within(dock).findByText('第二版依据。'); reading = within(dock).getByRole('region', { name: '固定资料阅读区' }); reading.scrollTop = 79; fireEvent.scroll(reading);
    fireEvent.click(within(dock).getByRole('button', { name: '收起阅读区' })); expect(screen.queryByRole('region', { name: '固定资料版本' })).not.toBeInTheDocument();
    b.teams.p.default.versions.push({ ...original, version: '3', latest_version: '3', content: { ...original.content, text: '第三版依据。' } });
    const refresh = screen.getByRole('button', { name: '刷新成果列表' }); await waitFor(() => expect(refresh).toBeEnabled()); fireEvent.click(refresh);
    row = await screen.findByRole('button', { name: /^方法探索的依据 / }); await waitFor(() => expect(row).toHaveTextContent('v3')); fireEvent.click(row);
    dock = screen.getByRole('region', { name: '固定资料版本' }); await within(dock).findByText('第三版依据。'); expect(within(dock).getAllByRole('tab')).toHaveLength(3);
    fireEvent.click(within(dock).getByRole('tab', { name: '方法探索的依据 · v1' })); await within(dock).findByText('方法组保留的第一版依据。');
    await waitFor(() => expect(within(dock).getByRole('region', { name: '固定资料阅读区' }).scrollTop).toBe(137));
    fireEvent.click(within(dock).getByRole('tab', { name: '方法探索的依据 · v2' })); await within(dock).findByText('第二版依据。');
    await waitFor(() => expect(within(dock).getByRole('region', { name: '固定资料阅读区' }).scrollTop).toBe(79));
    expect(b.transport.mock.calls.some(([path, init]) => /\/(messages|authorize|dispatch)$/.test(String(path)) && init?.method === 'POST')).toBe(false);
  });

  it('opens the command palette for quick switching without reporting an offline pinned material or discarding the draft', async () => {
    backend(); await enterProject(); const dock = await pinFromLibrary('方法探索的依据');
    const draft = screen.getByLabelText('发送给主控的消息'); fireEvent.change(draft, { target: { value: '先保留依据，再找另一条工作线。' } }); draft.focus();
    fireEvent.keyDown(draft, { key: 'k', ctrlKey: true });
    const dialog = await screen.findByRole('dialog', { name: '搜索与快速打开' });
    const search = within(dialog).getByRole('combobox', { name: '搜索内容或操作' });
    expect(search).toHaveFocus();
    expect(draft).toHaveValue('先保留依据，再找另一条工作线。');
    expect(within(dock).getByText('v1')).toBeInTheDocument(); expect(within(dock).getByText('方法组保留的第一版依据。')).toBeInTheDocument();
    expect(within(dock).queryByText(/连接中断|连接恢复后/)).not.toBeInTheDocument();
    fireEvent.keyDown(search, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '搜索与快速打开' })).not.toBeInTheDocument());
    expect(draft).toBeEnabled();
    expect(draft).toHaveValue('先保留依据，再找另一条工作线。'); expect(within(dock).getByText('方法组保留的第一版依据。')).toBeVisible();
  });

  it('does not share a pin with another Project using the same conversation and material IDs', async () => {
    backend(); await enterProject(); await pinFromLibrary('方法探索的依据'); await chooseAnotherProject(); await enterProject('另一个项目', '独立开发', '开发助手');
    expect(screen.queryByRole('region', { name: '固定资料版本' })).not.toBeInTheDocument(); await pinFromLibrary('独立项目的依据');
    await chooseAnotherProject(); await enterProject(); let dock = await screen.findByRole('region', { name: '固定资料版本' });
    expect(await within(dock).findByText('方法组保留的第一版依据。')).toBeVisible(); expect(within(dock).queryByText('另一个项目的第一版依据。')).not.toBeInTheDocument();
    await chooseAnotherProject(); await enterProject('另一个项目', '独立开发', '开发助手'); dock = await screen.findByRole('region', { name: '固定资料版本' });
    expect(await within(dock).findByText('另一个项目的第一版依据。')).toBeVisible(); expect(within(dock).getByText('v1')).toBeVisible();
  });
});
