import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from './TaskWorkbench';
import { saveToken, type CreateTask, type SessionSummary, type TaskCommand, type TaskDetail } from './api';
import { audit, error, json, requirements, session, task, workspace } from './test/fixtures';

function backend(initial: TaskDetail[] = []) {
  const state = { tasks: initial, failWorkspace: false, unauthorized: false, taskAfter: null as string | null, moreTasks: [] as TaskDetail[], sessions: [] as SessionSummary[], moreSessions: [] as SessionSummary[], sessionAfter: null as string | null, workspace, requests: [] as { path: string; init?: RequestInit }[] };
  const transport = vi.fn<typeof fetch>().mockImplementation(async (input, init) => {
    const path = String(input); state.requests.push({ path, init });
    if (state.unauthorized) return error('authentication_required', 401);
    if (path === '/api/v1/workspace') return state.failWorkspace ? Promise.reject(new TypeError('offline')) : json(state.workspace);
    if (path.startsWith('/api/v1/sessions')) return json({ items: path.includes('after=') ? state.moreSessions : state.sessions, next_after: path.includes('after=') ? null : state.sessionAfter });
    if (path === '/api/v1/tasks' && init?.method === 'POST') {
      const body = JSON.parse(String(init.body)) as CreateTask; const created = task({ id: body.task_id, current_revision: { number: 1, requirements: body.requirements, reason: null }, revisions: [{ number: 1, requirements: body.requirements, reason: null }] }); state.tasks.push(created);
      return json({ command_id: body.command_id, committed_version: created.version, task: created });
    }
    if (path.startsWith('/api/v1/tasks?')) return json({ items: path.includes('after=') ? state.moreTasks : state.tasks, next_after: path.includes('after=') ? null : state.taskAfter });
    if (path.endsWith('/commands')) {
      const id = decodeURIComponent(path.slice('/api/v1/tasks/'.length, -'/commands'.length)); const body = JSON.parse(String(init?.body)) as TaskCommand; const current = state.tasks.find(item => item.id === id)!;
      const next = { ...current, version: String(BigInt(current.version) + 1n) };
      if (body.action.type === 'revise') { next.current_revision = { number: current.current_revision.number + 1, requirements: body.action.requirements, reason: body.action.reason }; next.revisions = [...current.revisions, next.current_revision]; }
      if (body.action.type === 'pause') { next.status = 'paused'; next.control = 'paused'; next.available_actions = ['revise', 'resume', 'cancel']; }
      if (body.action.type === 'resume') { next.status = 'awaiting_authorization'; next.control = 'active'; next.available_actions = ['revise', 'pause', 'cancel']; }
      if (body.action.type === 'cancel') { next.status = 'cancelled'; next.control = 'cancelled'; next.available_actions = []; }
      state.tasks = state.tasks.map(item => item.id === id ? next : item); return json({ command_id: body.command_id, committed_version: next.version, task: next });
    }
    if (path.includes('/audit?')) return json({ items: [audit], next_after: null });
    const found = [...state.tasks, ...state.moreTasks].find(item => item.id === decodeURIComponent(path.slice('/api/v1/tasks/'.length)));
    return found ? json(found) : error('not_found', 404);
  });
  vi.stubGlobal('fetch', transport); return { state, transport };
}
async function ready() { expect(await screen.findByRole('heading', { name: '任务管理' })).toBeVisible(); }
async function openTask(goal = requirements.goal) { fireEvent.click(await screen.findByText(goal)); await screen.findByRole('button', { name: '修订要求' }); expect(screen.getByRole('complementary', { name: '任务详情' })).toBeVisible(); }
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

describe('connected workbench', () => {
  it('does not read data without a token and connects with a pasted per-tab key', async () => {
    const { transport } = backend(); render(<App/>); expect(screen.getByRole('heading', { name: '连接你的工作区' })).toBeVisible(); expect(transport).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'local-test-key' } }); fireEvent.click(screen.getByRole('button', { name: '连接工作区' }));
    await ready(); expect(transport.mock.calls[0][1]?.headers).toMatchObject({ Authorization: 'Bearer local-test-key' }); expect(screen.getByText('本地服务已连接')).toBeVisible();
  });
  it('renders empty state and allows presets without creating fake tasks', async () => {
    const { transport } = backend(); saveToken('key'); render(<App/>); await ready();
    expect(screen.getByRole('heading', { name: '从一个清晰的任务开始' })).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: /从一个想法开始/ }));
    expect((screen.getByLabelText(/^工作范围/) as HTMLTextAreaElement).value).toContain('本任务不执行实验'); expect(transport.mock.calls.every(([, options]) => options?.method === 'GET')).toBe(true);
    fireEvent.click(screen.getByLabelText('关闭对话框')); fireEvent.click(screen.getByRole('button', { name: /推进已有项目/ })); expect((screen.getByLabelText(/^工作范围/) as HTMLTextAreaElement).value).toContain('保留无关改动');
  });
  it('keeps activity shortcuts as editable task drafts and preserves standalone navigation callbacks', async () => {
    const { transport } = backend(); const back = vi.fn(); const choose = vi.fn(); saveToken('key'); render(<App onBackToChat={back} onChooseProject={choose}/>); await ready();
    fireEvent.click(screen.getByRole('button', { name: '返回主聊天' })); expect(back).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '选择项目' })); expect(choose).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '其他任务起点' })); fireEvent.click(screen.getByRole('button', { name: '从活动开始' }));
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '返回' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '其他任务起点' })); fireEvent.click(screen.getByRole('button', { name: '从活动开始' }));
    fireEvent.click(screen.getByRole('button', { name: /路线与方法比较/ }));
    expect(screen.getByRole('dialog', { name: '新建任务' })).toBeVisible();
    expect(screen.getByLabelText(/^工作范围/)).toHaveValue('在明确的资源和评价条件下比较技术路线或研究方法，提出推荐及最小验证方案。');
    expect(transport.mock.calls.every(([, init]) => init?.method === 'GET')).toBe(true);
  });
  it('creates, revises, pauses, resumes, cancels, and refreshes a real API task', async () => {
    const { state } = backend(); saveToken('key'); render(<App/>); await ready();
    fireEvent.click(screen.getAllByRole('button', { name: '新建任务' })[0]);
    fireEvent.change(screen.getByLabelText(/^目标/), { target: { value: '整理实验结果' } }); fireEvent.change(screen.getByLabelText(/^工作范围/), { target: { value: '只分析现有数据' } });
    fireEvent.change(screen.getByLabelText(/^交付内容/), { target: { value: '分析报告' } }); fireEvent.change(screen.getByLabelText(/^完成标准/), { target: { value: '结论可复核' } }); fireEvent.click(screen.getByRole('button', { name: '创建任务' }));
    expect(await screen.findByText('任务已创建')).toBeVisible(); expect(state.tasks).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: '修订要求' })); expect(screen.queryByText('任务已创建')).not.toBeInTheDocument(); fireEvent.change(screen.getByLabelText('修订原因'), { target: { value: '增加对照分析' } }); fireEvent.click(screen.getByRole('button', { name: '保存新修订' }));
    expect(await screen.findByText('新修订 r2 已保存')).toBeVisible(); expect(state.tasks[0].revisions).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: '暂停' })); fireEvent.change(screen.getByLabelText('操作原因'), { target: { value: '等待材料' } }); fireEvent.click(screen.getByRole('button', { name: '暂停任务' }));
    await waitFor(() => expect(state.tasks[0].status).toBe('paused')); expect(await screen.findByRole('button', { name: '恢复' })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: '恢复' })); expect(screen.getByText(/恢复任务控制，不会启动 Agent/)).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '恢复任务' }));
    await waitFor(() => expect(state.tasks[0].control).toBe('active')); await screen.findByRole('button', { name: '暂停' });
    fireEvent.click(screen.getByRole('button', { name: '取消任务' })); fireEvent.change(screen.getByLabelText('操作原因'), { target: { value: '改变方向' } }); fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '取消任务' }));
    await waitFor(() => expect(state.tasks[0].status).toBe('cancelled')); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(screen.queryByRole('button', { name: '修订要求' })).not.toBeInTheDocument(); fireEvent.click(screen.getByLabelText('刷新工作区')); await waitFor(() => expect(screen.getAllByText('已取消').length).toBeGreaterThan(0));
    fireEvent.click(screen.getByLabelText('关闭提示')); fireEvent.click(screen.getByLabelText('关闭任务详情')); expect(screen.queryByRole('complementary', { name: '任务详情' })).not.toBeInTheDocument();
  });
  it('filters loaded pages and uses opaque pagination rather than invented total counts', async () => {
    const { state } = backend([task()]); state.taskAfter = 'task/one?'; state.moreTasks = [task({ id: 'task/two?', status: 'completed', current_revision: { number: 2, reason: 'done', requirements: { ...requirements, goal: '<script>危险文本</script>' } }, available_actions: ['reopen'] })];
    saveToken('key'); const { container } = render(<App/>); await ready();
    fireEvent.change(screen.getByLabelText('搜索已载入的任务'), { target: { value: '不存在' } }); expect(screen.getByText('已载入任务中没有匹配项')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '清除筛选' })); fireEvent.click(screen.getByRole('button', { name: '加载更多任务' })); expect(await screen.findByText('已载入 2 项')).toBeVisible();
    expect(state.requests.some(item => item.path.includes('after=task%2Fone%3F'))).toBe(true); expect(container.querySelector('script')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '筛选与排序' })); fireEvent.change(screen.getByLabelText('按任务状态筛选'), { target: { value: 'completed' } }); expect(screen.getByText('匹配 1 项 · 已载入 2 项')).toBeVisible(); expect(screen.queryByText(requirements.goal)).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('搜索已载入的任务'), { target: { value: '危险' } }); fireEvent.click(screen.getByLabelText('清空搜索')); expect(screen.getByLabelText('搜索已载入的任务')).toHaveValue('');
    fireEvent.click(screen.getByText('<script>危险文本</script>')); expect(await screen.findByRole('button', { name: '重新打开' })).toBeVisible();
  });
  it('exposes task rows as detail-opening buttons rather than pressed selections', async () => {
    backend([task()]); saveToken('key'); render(<App/>); await ready();
    const row = screen.getByRole('button', { name: new RegExp(requirements.goal) });
    expect(row).toHaveAttribute('aria-expanded', 'false'); expect(row).not.toHaveAttribute('aria-pressed'); expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
    fireEvent.click(row);
    expect(row).toHaveAttribute('aria-expanded', 'true'); expect(row).toHaveAttribute('aria-controls', 'task-detail');
    expect(screen.getByRole('complementary', { name: '任务详情' })).toHaveAttribute('id', 'task-detail');
    await screen.findByRole('button', { name: '修订要求' });
    expect(document.getElementById(row.getAttribute('aria-controls')!)).toBe(screen.getByRole('complementary', { name: '任务详情' }));
    fireEvent.click(screen.getByLabelText('关闭任务详情'));
    expect(row).toHaveAttribute('aria-expanded', 'false'); expect(row).not.toHaveAttribute('aria-controls');
  });
  it('keeps the selected task and list reading position when filters hide its row', async () => {
    const { transport } = backend([task()]); saveToken('key'); render(<App/>); await ready();
    expect(screen.queryByRole('complementary', { name: '任务详情' })).not.toBeInTheDocument(); const master = screen.getByRole('region', { name: '任务管理' }); master.scrollTop = 120;
    fireEvent.click(within(master).getByRole('button', { name: new RegExp(requirements.goal) })); await screen.findByRole('tab', { name: '任务' }); const inspector = screen.getByRole('complementary', { name: '任务详情' });
    fireEvent.change(screen.getByLabelText('搜索已载入的任务'), { target: { value: '另一项工作' } });
    expect(screen.getByText('当前任务被筛选隐藏。')).toBeVisible(); expect(within(inspector).getByRole('heading', { name: requirements.goal })).toBeVisible(); expect(master.scrollTop).toBe(120);
    fireEvent.click(screen.getByRole('button', { name: '关闭任务详情' })); expect(screen.getByLabelText('搜索已载入的任务')).toHaveValue('另一项工作'); expect(screen.queryByRole('complementary', { name: '任务详情' })).not.toBeInTheDocument();
    expect(transport.mock.calls.every(([, init]) => init?.method === 'GET')).toBe(true);
  });
  it('opens a new task target without keeping the previous inspector selected', async () => {
    const other = task({ id: 'other-task', current_revision: { number: 1, requirements: { ...requirements, goal: '复核统计口径' }, reason: null } });
    backend([task(), other]); saveToken('key'); const view = render(<App initialTaskId="task-one"/>); await ready();
    await screen.findByRole('heading', { name: requirements.goal, level: 2 }); view.rerender(<App initialTaskId="other-task"/>);
    const heading = await screen.findByRole('heading', { name: '复核统计口径', level: 2 }); expect(heading).toBeVisible();
    expect(within(screen.getByRole('complementary', { name: '任务详情' })).getByRole('button', { name: '关闭任务详情' })).toHaveFocus();
  });
  it('shows saved Lab sessions, loads more, and navigates to the bound task', async () => {
    const { state } = backend([task()]); state.sessions = [session]; state.sessionAfter = 'lab/?'; state.moreSessions = [{ ...session, session_id: 'second', instance_id: 'writer', native_confirmed: false, current_attempt: { ...session.current_attempt, kind: 'creation', state: 'reconcile', run_binding: null, observation: null } }];
    saveToken('key'); render(<App/>); await ready(); fireEvent.click(screen.getByRole('button', { name: 'Lab 会话' }));
    expect(await screen.findByText('已登记确认')).toBeVisible(); expect(screen.getByText(/进程是否在线请查看对话或运行状态/)).toBeVisible(); expect(screen.queryByText('在线')).not.toBeInTheDocument();
    expect(screen.getByText('Lab 渠道「研究渠道」（vendor.example） · native-model（原生确认）')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /加载更多会话/ })); expect((await screen.findAllByText('助手名称未记录')).length).toBeGreaterThan(0); expect(screen.getByText('writer')).not.toBeVisible(); expect(screen.getByText('未确认')).toBeVisible();
    expect(screen.getByText('未记录（此尝试早于渠道观察）')).toBeVisible();
    fireEvent.click(screen.getByLabelText('刷新工作区')); await waitFor(() => expect(screen.getByLabelText('刷新工作区')).toBeEnabled());
    expect(screen.getByText('已载入 2 个会话')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /查看关联任务/ })); expect(await screen.findByRole('button', { name: '修订要求' })).toBeVisible();
  });
  it('shows empty sessions and truthful capability information with functional navigation', async () => {
    backend(); saveToken('key'); render(<App/>); await ready(); fireEvent.click(screen.getByLabelText('展开导航')); fireEvent.click(screen.getAllByLabelText('收起导航')[0]);
    fireEvent.click(screen.getByRole('button', { name: 'Lab 会话' })); expect(await screen.findByText('还没有 Lab 会话')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '工作区信息' })); expect(screen.getByText('D:\\projects\\research')).toBeVisible(); expect(screen.getAllByText('尚未接入')).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: '任务管理' })); fireEvent.click(screen.getAllByRole('button', { name: '新建任务' })[0]); expect(screen.getByRole('dialog')).toBeVisible();
  });
  it('retains draft edits on disconnect and resumes decisions after authoritative refresh', async () => {
    const { state } = backend([task()]); saveToken('key'); render(<App/>); await ready(); await openTask();
    fireEvent.click(screen.getByRole('button', { name: '修订要求' })); fireEvent.change(screen.getByLabelText(/^目标/), { target: { value: '未提交草稿' } });
    state.failWorkspace = true; fireEvent(window, new Event('focus')); expect(await screen.findByText('连接已中断，输入已保留')).toBeVisible(); expect(screen.getByRole('button', { name: '保存新修订' })).toBeDisabled();
    expect(screen.getByLabelText(/^目标/)).toHaveValue('未提交草稿'); state.failWorkspace = false; fireEvent.click(screen.getByRole('button', { name: '重新检查连接' })); await waitFor(() => expect(screen.getByRole('button', { name: '保存新修订' })).toBeEnabled());
  });
  it('reauthenticates a connected workspace without discarding persisted data', async () => {
    const { state, transport } = backend([task()]); saveToken('old'); render(<App/>); await ready(); state.unauthorized = true; fireEvent.click(screen.getByLabelText('刷新工作区'));
    expect(await screen.findByText('需要重新连接')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: /重新连接/ }));
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'renewed' } }); state.unauthorized = false; fireEvent.click(screen.getByRole('button', { name: '连接工作区' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(screen.getByText(requirements.goal)).toBeVisible(); expect(transport.mock.calls.at(-1)?.[1]?.headers).toMatchObject({ Authorization: 'Bearer renewed' });
  });
  it('shows initial connection failures and retries an existing token', async () => {
    const { state } = backend(); state.failWorkspace = true; saveToken('key'); render(<App/>); expect(await screen.findByRole('alert')).toHaveTextContent('无法连接');
    state.failWorkspace = false; fireEvent.click(screen.getByRole('button', { name: '重新检查已有连接' })); await ready();
  });
  it('does not downgrade a newer mutation snapshot when a stale list arrives', async () => {
    const { state } = backend([task({ version: '18446744073709551615' })]); saveToken('key'); render(<App/>); await ready();
    state.tasks = [task({ version: '2', current_revision: { number: 1, reason: null, requirements: { ...requirements, goal: '过期目标' } } })];
    fireEvent.click(screen.getByLabelText('刷新工作区')); await waitFor(() => expect(screen.getByLabelText('刷新工作区')).toBeEnabled()); expect(screen.getByText(requirements.goal)).toBeVisible(); expect(screen.queryByText('过期目标')).not.toBeInTheDocument();
  });
  it('preserves a draft but blocks submission if the endpoint changes workspace', async () => {
    const { state } = backend([task()]); saveToken('key'); render(<App/>); await ready(); await openTask();
    fireEvent.click(screen.getByRole('button', { name: '修订要求' })); fireEvent.change(screen.getByLabelText(/^目标/), { target: { value: '原工作区草稿' } });
    state.workspace = { ...workspace, project_id: 'another', workspace: 'D:\\projects\\another' }; state.tasks = [];
    fireEvent(window, new Event('focus'));
    expect(await screen.findByText(/服务已切换到另一个工作区/)).toBeVisible(); expect(screen.getByLabelText(/^目标/)).toHaveValue('原工作区草稿'); expect(screen.getByRole('button', { name: '保存新修订' })).toBeDisabled();
  });
  it('refreshes on the bounded visible-page timer', async () => {
    const { transport } = backend(); saveToken('key'); vi.useFakeTimers();
    await act(async () => { render(<App/>); }); expect(screen.getByRole('heading', { name: '任务管理' })).toBeVisible();
    const before = transport.mock.calls.length; await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
    expect(transport.mock.calls.length).toBeGreaterThan(before);
  });
});
