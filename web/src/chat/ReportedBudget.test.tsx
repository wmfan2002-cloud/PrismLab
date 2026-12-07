import { useState } from 'react';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { project } from '../test/chatFixtures';
import { AuthorizationDialog } from './AgentSetup';
import SessionRecoveryDialog from './SessionRecoveryDialog';
import { recoveryBlockedReason } from './RecoveryDialog';
import { ReportedBudgetFields, ReportedBudgetSummary, reportedBudgetReason, validReportedLimits } from './ReportedBudget';
import type { ProjectSnapshot, ReportedBudgetLimits, ReportedBudgetStatus, RecoveryItem } from './types';

function budget(overrides: Partial<ReportedBudgetStatus> = {}): ReportedBudgetStatus {
  return { limits: { tokens: null, cost_usd: null }, reported_tokens: '0', reported_cost_usd: '0', in_flight_turns: 0, unknown_token_turns: 0, unknown_cost_turns: 0, unrecorded_turns: 0, token_coverage: [], blockers: [], ...overrides };
}
function authorization(snapshot: ProjectSnapshot) {
  const api = new ApiClient('qa');
  const save = vi.spyOn(api, 'authorize').mockResolvedValue({ ...snapshot, version: '2' });
  const props = { api, project: snapshot, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined) };
  return { ...render(<AuthorizationDialog {...props}/>), save, props };
}

describe('reported-use budget controls', () => {
  it('shows estimates separately and identifies each unpriced runtime without reducing the unknown total', () => {
    render(<ReportedBudgetSummary budget={budget({ native_cost_turns: 2, reported_cost_usd: '0.3', unknown_cost_turns: 3, estimated_cost_turns: 2, estimated_cost_usd: '0.04', unpriced_sources: [{ runtime: 'codex', turn_ids: ['a', 'b'], estimated_turns: 2, unknown_turns: 0 }, { runtime: null, turn_ids: ['c'], estimated_turns: 0, unknown_turns: 1 }] })}/>);
    expect(screen.getByText('原生报告下界 USD')).toBeVisible();
    expect(screen.getByText('0.3')).toBeVisible(); expect(screen.getByText('0.04')).toBeVisible();
    expect(screen.getByText('估算 USD · 2 轮')).toBeVisible(); expect(screen.getByText(/缺少原生费用 3 轮/)).toBeVisible();
    expect(screen.getByText('Codex：2 轮有估算 · 0 轮费用未知')).toBeVisible();
    expect(screen.getByText('原生来源未记录：0 轮有估算 · 1 轮费用未知')).toBeVisible();
    expect(screen.getByText('费用完全未知')).toBeVisible(); expect(screen.getByText('1 轮')).toBeVisible();
    fireEvent.click(screen.getByText('查看轮次标识 · 2')); expect(screen.getByText('a')).toBeVisible(); expect(screen.getByText('b')).toBeVisible();
  });

  it('requires explicit unpriced consent, sends true/false, and does not resume or bypass other blockers', async () => {
    const snapshot = project({ status: 'paused', authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 1, reported_budget: { tokens: '100', cost_usd: '1', allow_unpriced: false } }, reported_budget: budget({ limits: { tokens: '100', cost_usd: '1', allow_unpriced: false }, blockers: ['cost_usage_unknown'], unpriced_sources: [] }) });
    const first = authorization(snapshot);
    const toggle = screen.getByRole('checkbox', { name: '费用未知时继续' }); expect(toggle).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: '估算计入上限' })).not.toBeChecked();
    fireEvent.click(toggle); fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(first.save).toHaveBeenCalledOnce());
    expect(first.save.mock.calls[0][1].reported_budget).toEqual({ tokens: '100', cost_usd: '1', allow_unpriced: true });
    expect(first.props.onSaved).toHaveBeenCalledWith(expect.objectContaining({ status: 'paused' })); first.unmount();
    const second = authorization({ ...snapshot, authorization: { ...snapshot.authorization, reported_budget: { tokens: '100', cost_usd: '1', allow_unpriced: true } } });
    expect(screen.getByRole('checkbox', { name: '费用未知时继续' })).toBeChecked();
    fireEvent.click(screen.getByRole('checkbox', { name: '费用未知时继续' })); fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(second.save).toHaveBeenCalledOnce());
    expect(second.save.mock.calls[0][1].reported_budget?.allow_unpriced).toBe(false);
    for (const blocker of ['tokens_reached', 'cost_reached', 'token_usage_unknown'] as const) expect(reportedBudgetReason(budget({ limits: { tokens: '100', cost_usd: '1', allow_unpriced: true }, blockers: [blocker] }))).not.toBeNull();
  });
  it('validates exact decimal quantities without Number rounding', () => {
    expect(validReportedLimits({ tokens: '18446744073709551615', cost_usd: '0.000000001' })).toBe(true);
    expect(validReportedLimits({ tokens: null, cost_usd: null })).toBe(true);
    for (const tokens of ['', '0', '1.5', '-2', '18446744073709551616', '123456789012345678901']) expect(validReportedLimits({ tokens, cost_usd: null })).toBe(false);
    for (const cost_usd of ['', '0', '0.000', '-1', '1e3', '0.0000000001', '9'.repeat(41), '9'.repeat(39)]) expect(validReportedLimits({ tokens: null, cost_usd })).toBe(false);
  });

  it('keeps empty, unknown, in-flight and scope evidence visible without inventing totals', () => {
    const { rerender } = render(<ReportedBudgetSummary/>);
    expect(screen.queryByLabelText('已报告用量')).not.toBeInTheDocument();
    rerender(<ReportedBudgetSummary budget={budget({ reported_tokens: '9007199254740993', reported_cost_usd: '0.100000001', in_flight_turns: 2, unknown_token_turns: 3, unknown_cost_turns: 1, token_coverage: [{ scope: 'main_loop', turns: 1 }, { scope: 'assistant_messages', turns: 2 }], limits: { tokens: '18446744073709551615', cost_usd: '0.5' } })}/>);
    expect(screen.getByText(/9,007,199,254,740,993/)).toBeVisible();
    expect(screen.getByText('0.100000001 / 0.5')).toBeVisible();
    expect(screen.getByText('在途 2 轮 · token 未知 3 轮 · USD 未知 1 轮')).toBeVisible();
    expect(screen.getByText(/Claude 主循环（不含子 Agent）/)).toBeVisible();
    expect(screen.getByText(/不含压缩等其他调用/)).toBeVisible();
    rerender(<ReportedBudgetSummary budget={budget()} compact/>);
    expect(screen.getAllByText('0')).toHaveLength(2);
    expect(screen.queryByText(/token 合计为/)).not.toBeInTheDocument();
  });

  it('distinguishes unknown reports from thresholds and does not add a blocker to old snapshots', () => {
    expect(reportedBudgetReason()).toBeNull();
    expect(reportedBudgetReason(budget())).toBeNull();
    expect(reportedBudgetReason(budget({ blockers: ['tokens_reached'] }))).toMatch(/已达到用量上限/);
    expect(reportedBudgetReason(budget({ blockers: ['cost_reached'], counted_cost_usd: '1' }))).toMatch(/达到费用上限/);
    expect(reportedBudgetReason(budget({ blockers: ['cost_usage_unknown'], unpriced_sources: [] }))).toMatch(/缺少可计入的费用/);
    for (const blocker of ['token_usage_unknown', 'cost_usage_unknown'] as const) expect(reportedBudgetReason(budget({ blockers: [blocker] }))).toMatch(/部分用量未能统计/);
  });

  it('requires values when enabling a metric and sends an explicit null when removing it', () => {
    const changed = vi.fn();
    function Editor() { const [value, setValue] = useState<ReportedBudgetLimits>({ tokens: null, cost_usd: null }); return <ReportedBudgetFields value={value} onChange={next => { changed(next); setValue(next); }}/>; }
    render(<Editor/>);
    fireEvent.click(screen.getByRole('checkbox', { name: '设置 token 上限' }));
    expect(screen.getByRole('textbox', { name: '累计 token 上限' })).toBeRequired();
    fireEvent.change(screen.getByRole('textbox', { name: '累计 token 上限' }), { target: { value: '100' } });
    fireEvent.click(screen.getByRole('checkbox', { name: '设置费用上限' }));
    fireEvent.change(screen.getByRole('textbox', { name: '累计费用上限（USD）' }), { target: { value: '0.1' } });
    fireEvent.click(screen.getByRole('checkbox', { name: '设置 token 上限' }));
    expect(changed).toHaveBeenLastCalledWith({ tokens: null, cost_usd: '0.1' });
    fireEvent.click(screen.getByRole('checkbox', { name: '设置费用上限' }));
    expect(changed).toHaveBeenLastCalledWith({ tokens: null, cost_usd: null });
  });

  it('preserves already granted permissions and saves exact new limits without resuming a paused project', async () => {
    const snapshot = project({ status: 'paused', authorization: { native_config: true, model_calls: true, used_turns: 4, max_turns: 10, reported_budget: { tokens: '100', cost_usd: '0.1' } }, reported_budget: budget({ limits: { tokens: '100', cost_usd: '0.1' }, blockers: ['cost_usage_unknown'], unknown_cost_turns: 1 }) });
    const { save, props } = authorization(snapshot);
    fireEvent.click(screen.getByText('Agent 使用开关'));
    expect(screen.getByRole('checkbox', { name: '启用 Agent' })).toBeChecked();
    expect(screen.getByText(/部分用量未能统计/)).toBeVisible();
    fireEvent.change(screen.getByRole('textbox', { name: '累计 token 上限' }), { target: { value: '9007199254740993' } });
    fireEvent.change(screen.getByRole('textbox', { name: '累计费用上限（USD）' }), { target: { value: '0.100000001' } });
    fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1]).toMatchObject({ allow_native_config: true, allow_model_calls: true, max_turns: 10, reported_budget: { tokens: '9007199254740993', cost_usd: '0.100000001' } });
    expect(props.onSaved).toHaveBeenCalledWith(expect.objectContaining({ status: 'paused' }));
  });

  it.each([
    { metric: 'token', label: '累计 token 上限', value: '200', limits: { tokens: '200', cost_usd: '0.1' } },
    { metric: 'USD', label: '累计费用上限（USD）', value: '0.2', limits: { tokens: '100', cost_usd: '0.2' } },
  ])('saves only a changed $metric threshold while preserving an existing 2000-turn authorization', async ({ label, value, limits }) => {
    const snapshot = project({ authorization: { native_config: true, model_calls: true, used_turns: 1501, max_turns: 2000, reported_budget: { tokens: '100', cost_usd: '0.1' } } });
    const { save } = authorization(snapshot);
    const maxTurns = screen.getByRole('spinbutton', { name: '轮次上限' });
    expect(maxTurns).toHaveValue(2000);
    expect(maxTurns).toHaveAttribute('max', '10000');
    expect(screen.getByText(/已使用 1501 \/ 2000 轮/)).toBeVisible();
    fireEvent.change(screen.getByRole('textbox', { name: label }), { target: { value } });
    expect(maxTurns).toBeValid();
    expect(maxTurns.closest('form')).toBeValid();
    fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1]).toMatchObject({ allow_native_config: true, allow_model_calls: true, max_turns: 2000, reported_budget: limits });
  });

  it('does not submit an empty enabled threshold and permits explicit metric removal', async () => {
    const { save } = authorization(project({ reported_budget: budget() }));
    fireEvent.click(screen.getByRole('checkbox', { name: '设置 token 上限' }));
    expect(screen.getByRole('button', { name: '保存对话设置' })).toBeDisabled();
    fireEvent.click(screen.getByRole('checkbox', { name: '设置 token 上限' }));
    fireEvent.click(screen.getByRole('button', { name: '保存对话设置' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][1].reported_budget).toEqual({ tokens: null, cost_usd: null });
  });

  it('blocks model recovery but still allows recording that a run ended', async () => {
    const item: RecoveryItem = { session_id: 'session', instance_id: 'worker', role: 'executor', task_id: 'task', run_id: 'run', revision: 1, can_resume: true, can_end: true, can_start_new: false, reason: '检查旧运行' };
    const snapshot = project({ authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 1 }, recovery_items: [item], recovery: { session_id: 'session', reason: '检查旧运行', available: true }, available_actions: ['recover', 'authorize'], reported_budget: budget({ blockers: ['token_usage_unknown'], unknown_token_turns: 1 }) });
    expect(recoveryBlockedReason(snapshot, true)).toMatch(/部分用量未能统计/);
    const api = new ApiClient('qa'); const recover = vi.spyOn(api, 'recoverSession').mockResolvedValue(snapshot);
    render(<SessionRecoveryDialog api={api} project={snapshot} item={item} connected onClose={vi.fn()} onSaved={vi.fn()} onRefresh={vi.fn().mockResolvedValue(undefined)} onFailure={vi.fn()}/>);
    expect(screen.getByRole('button', { name: '恢复原会话' })).toBeDisabled();
    const endButton = screen.getByRole('button', { name: '结束此运行' });
    expect(endButton).toBeEnabled();
    fireEvent.click(endButton);
    await waitFor(() => expect(recover).toHaveBeenCalledOnce());
    expect(recover.mock.calls[0][1].action).toBe('confirm_ended');
  });
});
