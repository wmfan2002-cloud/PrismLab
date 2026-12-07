import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import type { TeamDetail, TeamOverviewItem } from '../conversations/types';
import { project, worker } from '../test/chatFixtures';
import { task } from '../test/fixtures';
import MonitorWorkspace from './MonitorWorkspace';
import { MonitorAgents, MonitorBudget, summarizeBudgets } from './MonitorInsights';
import type { ReportedBudgetStatus } from '../chat/types';

const detail = (extra: Partial<TeamDetail> = {}): TeamDetail => ({ coordinator: null, collaborators: [], execution_active: false, total_tasks: 0, task_counts: { awaiting_authorization: 0, pending_execution: 0, running: 0, awaiting_review: 0, completed: 0, needs_attention: 0, paused: 0, cancelled: 0 }, attention: { questions: 0, approvals: 0, recoveries: 0 }, work: [], work_total: 0, ...extra });
const team = (extra: Partial<TeamOverviewItem> = {}): TeamOverviewItem => ({ project_id: 'p', conversation_id: 'a', name: '方法探索', workspace: 'D:/study', open: true, status: 'idle', detail: detail(), ...extra });
function setup(items: TeamOverviewItem[] = [team()]) {
  const api = new ApiClient('key');
  const overview = vi.spyOn(api, 'teamOverview').mockResolvedValue({ project_id: 'p', items });
  vi.spyOn(api, 'publishedMaterials').mockResolvedValue({ items: [] });
  const clients = Object.fromEntries(items.map(item => { const client = new ApiClient('key').forConversation('p', item.conversation_id); vi.spyOn(client, 'project').mockResolvedValue(project({ project_id: 'p', conversation_id: item.conversation_id })); vi.spyOn(client, 'workers').mockResolvedValue({ items: [] }); vi.spyOn(client, 'tasks').mockResolvedValue({ items: [], next_after: null }); return [item.conversation_id, client]; }));
  vi.spyOn(api, 'forConversation').mockImplementation((_projectId, id) => clients[id]);
  const props = { api, project: project({ project_id: 'p', conversation_id: 'a', conversation_name: '方法探索' }), connected: true, onFailure: vi.fn(), onTask: vi.fn(), onConversation: vi.fn(), onAttention: vi.fn(), onSharedMaterials: vi.fn() };
  return { props, overview, clients };
}

describe('independent monitor workspace', () => {
  it('defaults to the workspace and sends exact conversation and task identities without opening teams while reading', async () => {
    const a = detail({ work: [{ task_id: 'same-task', title: '比较路线', status: 'running', assignment: null }], work_total: 1, total_tasks: 1, execution_active: true }); a.task_counts.running = 1;
    const b = detail({ work: [{ task_id: 'same-task', title: '修改论文', status: 'awaiting_review', assignment: null }], work_total: 1, total_tasks: 1 }); b.task_counts.awaiting_review = 1;
    const base = setup([team({ detail: a }), team({ conversation_id: 'b', name: '论文修订', detail: b })]);
    const open = vi.spyOn(base.props.api, 'openConversation'); render(<MonitorWorkspace {...base.props}/>);
    expect(await screen.findByRole('article', { name: '论文修订' })).toBeVisible();
    expect(screen.getByLabelText('监控对话范围')).toHaveValue('all'); expect(open).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '查看任务：修改论文' }));
    expect(base.props.onTask).toHaveBeenCalledWith('b', 'same-task');
    fireEvent.click(screen.getByRole('button', { name: '查看任务：比较路线' }));
    expect(base.props.onTask).toHaveBeenLastCalledWith('a', 'same-task');
  });
  it('filters by conversation, attention and query; unknown closed work is not counted as zero', async () => {
    const needs = detail({ attention: { questions: 2, approvals: 1, recoveries: 0 } });
    const base = setup([team({ detail: needs }), team({ conversation_id: 'closed', name: '历史路线', open: false, status: 'closed', detail: null })]);
    render(<MonitorWorkspace {...base.props}/>); await screen.findByRole('article', { name: '历史路线' });
    expect(screen.getByText('1 个对话未打开，未计入统计。')).toBeVisible();
    fireEvent.change(screen.getByLabelText('监控对话范围'), { target: { value: 'closed' } });
    expect(within(screen.getByLabelText('已读取工作统计')).getAllByText('—')).toHaveLength(3);
    expect(screen.getByText(/此对话尚未打开/)).toBeVisible();
    fireEvent.change(screen.getByLabelText('监控对话范围'), { target: { value: 'all' } });
    fireEvent.click(screen.getByRole('button', { name: '需要处理' }));
    expect(screen.queryByRole('article', { name: '历史路线' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '待答问题 2' })); expect(base.props.onAttention).toHaveBeenCalledWith('a', 'questions');
    fireEvent.change(screen.getByLabelText('搜索工作、对话或 Agent'), { target: { value: '不存在' } });
    expect(screen.getByText('没有符合筛选的工作')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看全部工作' })); expect(screen.getByRole('article', { name: '历史路线' })).toBeVisible();
  });
  it('retains last data on refresh failure and disables navigation while disconnected', async () => {
    const base = setup(); const view = render(<MonitorWorkspace {...base.props}/>); await screen.findByRole('article', { name: '方法探索' });
    base.overview.mockRejectedValueOnce(new ApiError('offline', '读取超时', 0));
    fireEvent.click(screen.getByRole('button', { name: '刷新状态' }));
    expect(await screen.findByText(/工作状态未刷新/)).toBeVisible(); expect(screen.getByRole('article', { name: '方法探索' })).toBeVisible();
    view.rerender(<MonitorWorkspace {...base.props} connected={false}/>);
    expect(screen.getByRole('button', { name: '进入对话：方法探索' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '刷新状态' })).toBeDisabled();
    expect(base.props.onConversation).not.toHaveBeenCalled();
  });
  it('keeps paused state, member configuration and truncated work explicit', async () => {
    const value = detail({ total_tasks: 6, work_total: 2, work: [{ task_id: 't', title: '检查依据', status: 'paused', assignment: { instance_id: 'worker', label: '证据复核', runtime: 'pi', runtime_label: 'Pi' } }], coordinator: { instance_id: 'main', version: '1', label: '分析助手', runtime: 'codex', runtime_label: 'Codex', model: 'configured-model' } });
    const base = setup([team({ status: 'paused', detail: value })]); render(<MonitorWorkspace {...base.props}/>);
    await screen.findByRole('article', { name: '方法探索' }); expect(screen.getByText(/此对话已暂停/)).toBeVisible();
    expect(screen.getByText('查看其余 1 项工作')).toBeVisible();
    const disclosure = screen.getByText('1 位主控 · 0 位执行者'); fireEvent.click(disclosure);
    expect(screen.getByText('配置 configured-model')).toBeInTheDocument(); expect(screen.getByText('证据复核 · Pi')).toBeVisible();
    expect(base.props.onConversation).not.toHaveBeenCalled();
  });
  it.each(['', 'Codex'])('shows the runtime identity once when the instance label is %j', async label => {
    const coordinator = { instance_id: 'main', version: '1', label, runtime: 'codex', runtime_label: 'Codex', model: null };
    const value = detail({ total_tasks: 1, work_total: 1, coordinator, work: [{ task_id: 't', title: '核对结果', status: 'running', assignment: coordinator }] });
    const base = setup([team({ detail: value })]); render(<MonitorWorkspace {...base.props}/>);
    const row = await screen.findByRole('button', { name: '查看任务：核对结果' });
    expect(within(row).getByText('Codex')).toBeVisible(); expect(row).not.toHaveTextContent('Codex · Codex');
    const disclosure = screen.getByText('1 位主控 · 0 位执行者'); fireEvent.click(disclosure);
    const member = within(disclosure.closest('details')!).getByText('主控').closest('.monitor-member')!;
    expect(member).toHaveTextContent('Codex主控默认模型'); expect(member).not.toHaveTextContent('主控 · Codex');
  });
  it('never borrows current conversation budget for another selected conversation', async () => {
    const base = setup([team(), team({ conversation_id: 'b', name: '另一对话' })]);
    render(<MonitorWorkspace {...base.props} initialConversationId="b"/>); await screen.findByRole('article', { name: '另一对话' });
    expect(screen.getByText('1 个对话尚无可用报告，未计入合计。')).toBeVisible(); expect(screen.queryByLabelText('已报告用量')).not.toBeInTheDocument();
    expect(base.props.api.forConversation).toHaveBeenCalledWith('p', 'b'); expect(base.props.api.forConversation).not.toHaveBeenCalledWith('p', 'a');
    fireEvent.click(screen.getByRole('button', { name: '浏览与导入' })); expect(base.props.onSharedMaterials).toHaveBeenCalledOnce();
  });
  it('shows loading and permits retry after an initial failure without inventing totals', async () => {
    const base = setup(); let fail!: (reason: unknown) => void;
    base.overview.mockReturnValueOnce(new Promise((_, reject) => { fail = reject; }));
    render(<MonitorWorkspace {...base.props}/>); expect(screen.getByText('正在读取工作状态…')).toBeVisible();
    expect(within(screen.getByLabelText('已读取工作统计')).getAllByText('—')).toHaveLength(4);
    await act(async () => fail(new ApiError('read_failed', '无法读取', 500)));
    fireEvent.click(await screen.findByRole('button', { name: '重新读取' }));
    await waitFor(() => expect(screen.getByRole('article', { name: '方法探索' })).toBeVisible());
    expect(screen.getByText(/更新于/)).toBeVisible();
  });
  it('searches beyond the overview priority rows, including later pages, without opening a conversation', async () => {
    const base = setup([team({ detail: detail({ total_tasks: 8, work_total: 7, work: [{ task_id: 'first', title: '当前优先任务', status: 'running', assignment: null }] }) })]);
    const pages = vi.mocked(base.clients.a.tasks).mockResolvedValueOnce({ items: [task({ id: 'first' })], next_after: 'next-page' }).mockResolvedValueOnce({ items: [task({ id: 'seventh', status: 'completed', current_revision: { number: 1, reason: null, requirements: { ...task().current_revision.requirements, goal: '第七项独有关键词' } } })], next_after: null });
    const open = vi.spyOn(base.props.api, 'openConversation'); render(<MonitorWorkspace {...base.props}/>); await screen.findByRole('article', { name: '方法探索' });
    expect(pages).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('搜索工作、对话或 Agent'), { target: { value: '独有关键词' } });
    fireEvent.click(await screen.findByRole('button', { name: '查看任务：第七项独有关键词' }));
    expect(pages).toHaveBeenNthCalledWith(2, 'next-page'); expect(base.props.onTask).toHaveBeenCalledWith('a', 'seventh'); expect(open).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: '查看任务：当前优先任务' })).not.toBeInTheDocument();
  });
  it('keeps incomplete searches distinct from no results and retries the failed read', async () => {
    const base = setup([team({ detail: detail({ total_tasks: 7, work_total: 7 }) })]);
    vi.mocked(base.clients.a.tasks).mockRejectedValueOnce(new ApiError('read_failed', '无法读取', 500));
    render(<MonitorWorkspace {...base.props}/>); await screen.findByRole('article', { name: '方法探索' });
    fireEvent.change(screen.getByLabelText('搜索工作、对话或 Agent'), { target: { value: 'missing' } });
    expect(await screen.findByText('部分任务未读取，搜索结果不完整。')).toBeVisible();
    expect(screen.queryByText('没有符合筛选的工作')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试搜索' }));
    expect(await screen.findByText('没有符合筛选的工作')).toBeVisible();
  });
  it('searches the work scope even when every task fits in the overview', async () => {
    const base = setup([team({ detail: detail({ total_tasks: 1, work_total: 1, work: [{ task_id: 'one', title: '复核实验', status: 'running', assignment: null }] }) })]);
    const pages = vi.mocked(base.clients.a.tasks).mockResolvedValue({ items: [task({ id: 'one', current_revision: { ...task().current_revision, requirements: { ...task().current_revision.requirements, goal: '复核实验', work_scope: '仅修改计时脚本' } } })], next_after: null });
    render(<MonitorWorkspace {...base.props}/>); await screen.findByRole('article', { name: '方法探索' });
    expect(pages).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('搜索工作、对话或 Agent'), { target: { value: '计时脚本' } });
    expect(await screen.findByRole('button', { name: '查看任务：复核实验' })).toBeVisible();
    expect(screen.getByText('匹配 1 项 · 共 1 项任务')).toBeVisible();
  });
  it('does not use a late search response after changing the selected conversation', async () => {
    const base = setup([team({ detail: detail({ total_tasks: 9 }) }), team({ conversation_id: 'b', name: '另一对话' })]);
    let finish!: (value: { items: ReturnType<typeof task>[]; next_after: null }) => void;
    vi.mocked(base.clients.a.tasks).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    render(<MonitorWorkspace {...base.props}/>); await screen.findByRole('article', { name: '方法探索' });
    fireEvent.change(screen.getByLabelText('搜索工作、对话或 Agent'), { target: { value: '秘密结果' } });
    await waitFor(() => expect(base.clients.a.tasks).toHaveBeenCalled());
    fireEvent.change(screen.getByLabelText('监控对话范围'), { target: { value: 'b' } });
    await act(async () => finish({ items: [task({ current_revision: { ...task().current_revision, requirements: { ...task().current_revision.requirements, goal: '秘密结果' } } })], next_after: null }));
    expect(screen.queryByRole('button', { name: '查看任务：秘密结果' })).not.toBeInTheDocument();
  });
});

const budget = (extra: Partial<ReportedBudgetStatus> = {}): ReportedBudgetStatus => ({ limits: { tokens: null, cost_usd: null }, reported_tokens: '1', reported_cost_usd: '0.1', in_flight_turns: 0, unknown_token_turns: 0, unknown_cost_turns: 0, unrecorded_turns: 0, token_coverage: [], blockers: [], ...extra });
describe('monitor scope usage', () => {
  it('shows real task-bound Agent runs and never invents an Agent for unassigned task cards', () => {
    render(<MonitorAgents team={team()} insight={{ workers: [{ ...worker, label: '已分派助手' }, { ...worker, task_id: 'unassigned', instance_id: null, run_id: null, label: '未分派' }], error: '' }} connected onTask={vi.fn()} onRetry={vi.fn()}/>);
    expect(screen.getByRole('button', { name: /^查看 已分派助手 的任务/ })).toBeVisible();
    expect(screen.queryByRole('button', { name: /^查看 未分派 的任务/ })).not.toBeInTheDocument();
  });
  it('adds exact USD and large token values, keeping estimates separate', () => {
    const largeTokens = 2n ** 53n + 1n;
    expect(summarizeBudgets([budget({ reported_tokens: largeTokens.toString(), estimated_cost_usd: '0.007', estimated_cost_turns: 1, unknown_cost_turns: 2 }), budget({ reported_cost_usd: '0.2' })])).toMatchObject({ tokens: (largeTokens + 1n).toLocaleString(), nativeCost: '0.3', estimate: '0.007', estimated: 1, unknownCost: 1 });
  });
  it('sums only scoped reports and reports missing conversations instead of assuming zero', () => {
    const teams = [team(), team({ conversation_id: 'b', name: 'B' }), team({ conversation_id: 'closed', detail: null })];
    const values = { a: { project: project({ reported_budget: budget({ unrecorded_turns: 3 }) }), error: '' }, b: { project: project({ reported_budget: budget({ reported_cost_usd: '0.2' }) }), error: '' } };
    const view = render(<MonitorBudget teams={teams} values={values} connected onRetry={vi.fn()}/>);
    expect(screen.getByText('$0.30')).toBeVisible(); expect(screen.getByText('1 个对话尚无可用报告，未计入合计。')).toBeVisible(); expect(screen.getByText('另有 3 轮尚未记录用量。')).toBeVisible();
    view.rerender(<MonitorBudget teams={[teams[1]]} values={values} connected onRetry={vi.fn()}/>);
    expect(screen.getByText('$0.20')).toBeVisible(); expect(screen.queryByText('$0.30')).not.toBeInTheDocument();
  });

  it('usage view exposes only explicit 全局 vs 选择工作区 scopes and aggregates multiple workspaces in global mode', async () => {
    const api = new ApiClient('key');
    vi.spyOn(api, 'teamOverview').mockImplementation(async projectId => (
      projectId === 'p1'
        ? { project_id: 'p1', items: [team({ project_id: 'p1', conversation_id: 'default', name: '主对话' })] }
        : { project_id: 'p2', items: [team({ project_id: 'p2', conversation_id: 'default', name: '论文实验' })] }
    ));
    vi.spyOn(api, 'publishedMaterials').mockResolvedValue({ items: [] });
    const open = vi.spyOn(api, 'openConversation');
    const c1 = new ApiClient('key').forConversation('p1', 'default');
    vi.spyOn(c1, 'project').mockResolvedValue(project({ project_id: 'p1', conversation_id: 'default', reported_budget: budget({ reported_tokens: '1200', reported_cost_usd: '0.15' }) }));
    vi.spyOn(c1, 'workers').mockResolvedValue({ items: [] });
    const c2 = new ApiClient('key').forConversation('p2', 'default');
    vi.spyOn(c2, 'project').mockResolvedValue(project({ project_id: 'p2', conversation_id: 'default', reported_budget: budget({ reported_tokens: '800', reported_cost_usd: '0.25' }) }));
    vi.spyOn(c2, 'workers').mockResolvedValue({ items: [] });
    vi.spyOn(api, 'forConversation').mockImplementation(projectId => (projectId === 'p1' ? c1 : c2));

    render(
      <MonitorWorkspace
        api={api}
        project={project({ project_id: 'p1', name: '工作区一', conversation_id: 'default' })}
        projects={[
          { project_id: 'p1', name: '工作区一' },
          { project_id: 'p2', name: '工作区二' },
        ]}
        connected
        initialView="usage"
        onFailure={vi.fn()}
        onTask={vi.fn()}
        onConversation={vi.fn()}
        onAttention={vi.fn()}
        onSharedMaterials={vi.fn()}
      />,
    );

    const modeGroup = screen.getByRole('group', { name: '统计范围模式' });
    expect(within(modeGroup).getByRole('button', { name: '全局' })).toHaveAttribute('aria-pressed', 'true');
    expect(within(modeGroup).getByRole('button', { name: '选择工作区' })).toHaveAttribute('aria-pressed', 'false');
    expect(screen.queryByText(/当前工作区/)).not.toBeInTheDocument();

    expect(await screen.findByText('2,000')).toBeVisible();
    expect(screen.getByText('$0.40')).toBeVisible();
    expect(screen.getByRole('region', { name: '各工作区用量明细' })).toBeVisible();
    expect(open).not.toHaveBeenCalled();

    fireEvent.click(within(modeGroup).getByRole('button', { name: '选择工作区' }));
    const wsSelect = screen.getByLabelText('选择统计工作区');
    expect(wsSelect).toHaveValue('p1');
    fireEvent.change(wsSelect, { target: { value: 'p2' } });
    expect(await screen.findByText('800')).toBeVisible();
    expect(screen.getByText('$0.25')).toBeVisible();
    expect(screen.queryByText('2,000')).not.toBeInTheDocument();
  });

  it('global mode breakdown and counts cover the same standalone chats as the totals', async () => {
    const api = new ApiClient('key');
    vi.spyOn(api, 'teamOverview').mockImplementation(async projectId => ({ project_id: projectId, items: [team({ project_id: projectId, conversation_id: 'default', name: `${projectId} 对话` })] }));
    vi.spyOn(api, 'publishedMaterials').mockResolvedValue({ items: [] });
    const clients = Object.fromEntries(([['p1', '1200'], ['p3', '300']] as const).map(([id, tokens]) => {
      const client = new ApiClient('key').forConversation(id, 'default');
      vi.spyOn(client, 'project').mockResolvedValue(project({ project_id: id, conversation_id: 'default', reported_budget: budget({ reported_tokens: tokens }) }));
      vi.spyOn(client, 'workers').mockResolvedValue({ items: [] });
      return [id, client];
    }));
    vi.spyOn(api, 'forConversation').mockImplementation(projectId => clients[projectId]);
    render(<MonitorWorkspace api={api} project={project({ project_id: 'p1', name: '工作区一', conversation_id: 'default' })}
      projects={[{ project_id: 'p3', name: '', is_scratch: true }, { project_id: 'p1', name: '工作区一' }]}
      connected initialView="usage" onFailure={vi.fn()} onTask={vi.fn()} onConversation={vi.fn()} onAttention={vi.fn()} onSharedMaterials={vi.fn()}/>);
    expect(await screen.findByText('1,500')).toBeVisible();
    const breakdown = screen.getByRole('region', { name: '各工作区用量明细' });
    expect(within(breakdown).getByText('1 个工作区 · 含独立对话')).toBeVisible();
    const rows = within(breakdown).getAllByRole('listitem');
    expect(rows.map(row => row.querySelector('.monitor-breakdown-name strong')?.textContent)).toEqual(['工作区一', '独立对话']);
    fireEvent.click(within(rows[1]).getByRole('button', { name: '切换统计范围到独立对话' }));
    expect(screen.getByLabelText('选择统计工作区')).toHaveValue('p3');
  });
});
