import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { activity, commandFailed, executorPlan, feedInstances, fileChange, labDispatch, mcpCall, searchTick } from '../../test/feedFixtures';
import type { ActivitySummary, TurnState } from '../feed/types';
import ActivityRow, { rowMeta } from './ActivityRow';
import { TranscriptProvider, type TranscriptCallbacks } from './context';

function row(item: ActivitySummary, turnState: TurnState | null = 'completed', callbacks: TranscriptCallbacks = {}) {
  return render(<TranscriptProvider instances={feedInstances} {...callbacks}><ActivityRow activity={item} turnState={turnState}/></TranscriptProvider>);
}
const trigger = () => screen.getAllByRole('button')[0];

describe('tool activity row', () => {
  it('is a collapsed one-line disclosure that toggles its detail panel', () => {
    const { container } = row(commandFailed);
    const button = screen.getByRole('button', { name: /运行\s*cargo test -p prismlab-web/ });
    expect(button).toHaveAttribute('aria-expanded', 'false'); expect(button).not.toHaveAttribute('aria-controls');
    expect(container.querySelector('.activity-panel')).toBeNull();
    fireEvent.click(button);
    expect(button).toHaveAttribute('aria-expanded', 'true'); const panel = document.getElementById(button.getAttribute('aria-controls')!)!;
    expect(within(panel).getByText('cargo test -p prismlab-web')).toBeVisible();
    fireEvent.click(button); expect(button).toHaveAttribute('aria-expanded', 'false'); expect(container.querySelector('.activity-panel')).toBeNull();
  });
  it('toggles from the keyboard with Enter and Space', async () => {
    const user = userEvent.setup(); row(searchTick);
    await user.tab(); expect(trigger()).toHaveFocus();
    await user.keyboard('{Enter}'); expect(trigger()).toHaveAttribute('aria-expanded', 'true');
    await user.keyboard(' '); expect(trigger()).toHaveAttribute('aria-expanded', 'false');
  });
  it('says "运行中" only while the owning turn is running', () => {
    const started = activity({ status: 'started' });
    const { rerender } = row(started, 'running'); expect(screen.getByText('运行中')).toBeVisible();
    for (const state of ['completed', 'accepted', null] as const) {
      rerender(<TranscriptProvider instances={feedInstances}><ActivityRow activity={started} turnState={state}/></TranscriptProvider>);
      expect(screen.queryByText('运行中')).not.toBeInTheDocument(); expect(screen.getByText('已发出，等待原生结果')).toBeVisible();
    }
  });
  it.each<[string, string | null, RegExp | null]>([
    ['pending', '等待原生反馈', /还没有收到原生反馈/],
    ['unresolved', '轮次已结束，未收到结果', /没有收到这次调用的结果/],
    ['declined', '已拒绝，未执行', /没有执行/],
    ['output_only', '收到输出（未观察到开始）', /没有收到开始事件/],
    ['awaiting_approval', '等待你批准', /请在审批对话框中/],
    ['completed', null, null],
    ['future_state', '状态未知', /状态无法识别/],
  ])('labels %s with readable text rather than colour alone', (status, label, help) => {
    const { container } = row(activity({ status }));
    const text = container.querySelector('.activity-status');
    if (label) expect(text).toHaveTextContent(label);
    else expect(text).toBeNull();
    expect(container.querySelector('.activity-row')!.className).toMatch(/tone-/);
    fireEvent.click(trigger());
    if (help) expect(screen.getByText(help)).toBeVisible(); else expect(container.querySelector('.activity-status-help')).toBeNull();
  });
  it('never infers approval or execution for a pending call, even while the turn runs', () => {
    const { container } = row(activity({ status: 'pending' }), 'running');
    expect(container.querySelector('.activity-status')).toHaveTextContent('等待原生反馈');
    expect(container.querySelector('.activity-row')).toHaveClass('tone-pending');
    expect(screen.queryByText('运行中')).not.toBeInTheDocument();
    fireEvent.click(trigger()); expect(screen.getByText('还没有收到原生反馈。')).toBeVisible();
  });
  it.each(['command', 'read'])('keeps an unconfirmed %s denial neutral until the native refusal is observed', kind => {
    // Real Fine API shape after Deny: the activity has an approval ID and
    // remains pending; no permission decision is present in this projection.
    const pending = activity({ id: `act:turn-fixture:denied-${kind}`, approval_id: `turn-fixture:denied-${kind}`, kind, status: 'pending', started_at_ms: null, ended_at_ms: null, input: [], output_preview: null });
    const { rerender } = row(pending, 'running');
    expect(screen.getByText('等待原生反馈')).toBeVisible();
    expect(screen.queryByText(/已批准|已允许|已拒绝，未执行|运行中/)).not.toBeInTheDocument();
    rerender(<TranscriptProvider instances={feedInstances}><ActivityRow activity={{ ...pending, status: 'declined' }} turnState="running"/></TranscriptProvider>);
    expect(screen.getByText('已拒绝，未执行')).toBeVisible();
    expect(screen.queryByText('等待原生反馈')).not.toBeInTheDocument();
  });
  it('shows the exit code, diff stat and duration as row meta', () => {
    expect(rowMeta(commandFailed)).toBe('退出码 101 · 8.2s');
    // The fixture's Lab-observed start/end (200ms apart) is a known duration; without both timestamps there is none.
    expect(rowMeta(fileChange)).toBe('+12 −3 · 200ms'); expect(rowMeta({ ...fileChange, ended_at_ms: null })).toBe('+12 −3');
    expect(rowMeta(activity({ duration: null, started_at_ms: null }))).toBe('');
    expect(rowMeta(activity({ kind: 'read', exit_code: 3, started_at_ms: null }))).toBe('');
    const { container } = row(commandFailed);
    expect(screen.getByText('失败')).toBeVisible(); expect(container.querySelector('.activity-meta')).toHaveTextContent('退出码 101 · 8.2s');
  });
  it('keeps third-party parameter values hidden and only names the keys', () => {
    row(mcpCall); expect(screen.getByRole('button', { name: /调用\s*github · search_issues/ })).toBeVisible();
    fireEvent.click(trigger());
    expect(screen.getAllByText('已隐藏')).toHaveLength(2); expect(screen.getByText('query')).toBeVisible(); expect(screen.getByText('repo')).toBeVisible();
    expect(screen.queryByText(/另有/)).not.toBeInTheDocument(); expect(screen.getByText('mcp__github__search_issues')).toBeVisible();
  });
  it('counts hidden parameters that are not listed and flags unsupported shapes', () => {
    row(activity({ kind: 'mcp', input: [{ label: 'token', value: null, hidden: true }], flags: { private_file: false, unsupported_shape: true, hidden_fields: 3 } }));
    fireEvent.click(trigger());
    expect(screen.getByText('另有 2 项参数未展示')).toBeVisible(); expect(screen.getByText('参数格式暂不支持展示，已隐藏')).toBeVisible();
  });
  it('renders a bodyless completed call statically, says parameters are not shown when expandable, and marks absent values', () => {
    const { container, rerender } = row(activity({ kind: 'other', tool_name: 'mystery_tool', summary: '', input: [] }));
    expect(container.querySelector('.activity-row')).toHaveClass('is-static');
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    expect(screen.getByText('调用')).toBeVisible(); expect(screen.getByText('mystery_tool')).toBeVisible();
    rerender(<TranscriptProvider instances={feedInstances}><ActivityRow activity={activity({ kind: 'other', tool_name: 'mystery_tool', summary: '', status: 'failed', input: [] })} turnState="completed"/></TranscriptProvider>);
    expect(screen.getByRole('button', { name: /调用\s*mystery_tool/ })).toBeVisible(); fireEvent.click(trigger());
    expect(screen.getByText('参数未展示')).toBeVisible();
    rerender(<TranscriptProvider instances={feedInstances}><ActivityRow activity={activity({ kind: 'web', input: [{ label: 'URL', value: null, hidden: false }] })} turnState="completed"/></TranscriptProvider>);
    expect(screen.getByText('未提供')).toBeVisible();
  });
  it('treats an unknown kind as a generic tool with its output preview', () => {
    row({ ...searchTick, kind: 'brand_new_kind' }); expect(screen.getByRole('button', { name: /调用\s*fn tick/ })).toBeVisible();
    fireEvent.click(trigger()); expect(screen.getByLabelText('工具输出')).toHaveTextContent('fn tick(&mut self)');
  });
  it('renders a Lab tool as a trace and links to the bound task', () => {
    const openRun = vi.fn(); const openTask = vi.fn();
    const { rerender } = row(labDispatch, 'completed', { onOpenRun: openRun, onOpenTask: openTask });
    expect(screen.getByRole('button', { name: /提出派工\s*复核检索实验的失败用例/ })).toBeVisible(); fireEvent.click(trigger());
    expect(screen.getByLabelText('工具输出')).toHaveTextContent('{"state":"awaiting_approval"}');
    expect(screen.queryByRole('button', { name: '查看相关任务' })).not.toBeInTheDocument();
    rerender(<TranscriptProvider instances={feedInstances} onOpenRun={openRun} onOpenTask={openTask}><ActivityRow activity={{ ...labDispatch, task_id: 'task-one', run_id: 'run-one' }} turnState="completed"/></TranscriptProvider>);
    fireEvent.click(screen.getByRole('button', { name: '查看相关任务' })); expect(openRun).toHaveBeenCalledWith('task-one', 'run-one');
    rerender(<TranscriptProvider instances={feedInstances} onOpenTask={openTask}><ActivityRow activity={{ ...labDispatch, task_id: 'task-one', run_id: null }} turnState="completed"/></TranscriptProvider>);
    fireEvent.click(screen.getByRole('button', { name: '查看相关任务' })); expect(openTask).toHaveBeenCalledWith('task-one');
  });
  it.each([['mcp__prismlab__lab_submit', '提交结果'], ['prismlab.lab_question', '提出问题'], ['lab_unknown_future', '调用 Lab 工具'], ['not_a_lab_tool', '调用 Lab 工具']])('names Lab tool %s as %s', (tool, verb) => {
    row({ ...labDispatch, tool_name: tool }); expect(screen.getByText(verb)).toBeVisible();
  });
  it('renders a plan update with text statuses', () => {
    const { container } = row(executorPlan, 'running'); expect(screen.getByRole('button', { name: /更新计划\s*1\/3 项完成/ })).toBeVisible();
    // A successful update reads "已更新", never "已完成", so it is not mistaken for a finished plan.
    expect(container.querySelector('.activity-status')).toHaveTextContent('已更新');
    fireEvent.click(trigger()); const panel = container.querySelector('.activity-panel') as HTMLElement;
    expect(within(panel).getByText('已完成')).toBeVisible(); expect(within(panel).getByText('进行中')).toBeVisible(); expect(within(panel).getByText('待办')).toBeVisible();
    expect(within(panel).getByText('核对召回率计算').closest('li')).toHaveClass('plan-step', 'in_progress');
  });
  it.each<[string, string, string]>([
    ['started', '更新中', 'tone-running'],
    ['completed', '已更新', 'tone-success'],
    ['failed', '已更新', 'tone-muted'],
    ['unresolved', '已更新', 'tone-muted'],
    ['declined', '已更新', 'tone-muted'],
    ['awaiting_approval', '已更新', 'tone-muted'],
    ['future_state', '已更新', 'tone-muted'],
  ])('states a %s plan revision as "%s" instead of tool wording', (status, label, tone) => {
    const { container } = row({ ...executorPlan, status }, 'running');
    expect(container.querySelector('.activity-status')).toHaveTextContent(label);
    expect(container.querySelector('.activity-row')).toHaveClass(tone);
    for (const wording of ['失败', '轮次已结束，未收到结果', '已拒绝，未执行', '运行中', '状态未知', '等待你批准']) expect(screen.queryByText(wording)).not.toBeInTheDocument();
    fireEvent.click(trigger()); expect(container.querySelector('.activity-status-help')).toBeNull();
  });
  it('warns that a plan was only partly shown', () => {
    const truncated = { private_file: false, unsupported_shape: true, hidden_fields: 0 };
    const whole = row(executorPlan); fireEvent.click(trigger());
    expect(screen.queryByText('计划步骤过多或格式不受支持，只显示了部分步骤')).not.toBeInTheDocument(); whole.unmount();
    const partial = row({ ...executorPlan, flags: truncated }); fireEvent.click(partial.container.querySelector('.activity-trigger') as HTMLElement);
    expect(screen.getByText('计划步骤过多或格式不受支持，只显示了部分步骤')).toBeVisible(); expect(screen.getByText('复现失败用例')).toBeVisible(); partial.unmount();
    const blank = row({ ...executorPlan, plan: [], flags: truncated }); fireEvent.click(blank.container.querySelector('.activity-trigger') as HTMLElement);
    expect(screen.getByText('计划为空')).toBeVisible(); expect(screen.getByText('计划步骤过多或格式不受支持，只显示了部分步骤')).toBeVisible();
  });
  it('opens an approval only through the callback and offers no approve or deny control', () => {
    const open = vi.fn(); row(activity({ status: 'awaiting_approval', approval_id: 'approval-1' }), 'running', { onOpenApproval: open });
    expect(screen.getByText('等待你批准')).toBeVisible();
    expect(screen.queryByRole('button', { name: /批准此请求|允许|拒绝/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看并决定' })); expect(open).toHaveBeenCalledWith('approval-1');
    expect(trigger()).toHaveAttribute('aria-expanded', 'false');
  });
});
