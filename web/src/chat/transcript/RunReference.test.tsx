import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { executorLatest, feedInstances, feedWorker, runActivity, T0 } from '../../test/feedFixtures';
import type { RunActivity } from '../feed/types';
import RunReference, { runTurnText } from './RunReference';
import { activityLine } from './presentation';

const instance = feedInstances[1];
afterEach(() => { vi.useRealTimers(); });

describe('executor run reference card', () => {
  it('shows goal, revision, instance, the injected worker state and the latest activity of a running Run', () => {
    vi.useFakeTimers(); vi.setSystemTime(T0 + 95000);
    const { rerender } = render(<RunReference run={runActivity} worker={feedWorker} instance={instance} state={{ label: '执行中', tone: 'teal' }}/>);
    const card = screen.getByRole('article', { name: '执行者运行：复核检索实验的失败用例' });
    expect(card).toHaveTextContent('审查实例'); expect(card).toHaveTextContent('Claude Code');
    // Unchanged initial revision stays quiet; revised runs display their revision badge.
    expect(screen.queryByText('r1')).not.toBeInTheDocument();
    expect(screen.getByText('执行中')).toHaveClass('status-badge', 'teal');
    expect(screen.getByText('正在运行 · 已用 30s')).toBeVisible();
    act(() => { vi.advanceTimersByTime(2000); }); expect(screen.getByText('正在运行 · 已用 32s')).toBeVisible();
    expect(screen.getByText('运行')).toHaveClass('activity-verb'); expect(screen.getByText('pytest tests/test_retrieval.py -k recall')).toHaveClass('activity-object', 'mono');
    expect(screen.getByText('运行中')).toBeVisible();
    rerender(<RunReference run={runActivity} worker={{ ...feedWorker, revision: 2, current_revision: 2 }} instance={instance} state={{ label: '执行中', tone: 'teal' }}/>);
    expect(screen.getByText('r2')).toBeVisible();
  });
  it('never says the latest tool is running when the Run’s turn is not running', () => {
    render(<RunReference run={{ ...runActivity, turn_state: 'accepted' }} worker={feedWorker}/>);
    expect(screen.getByText('最近轮次：已送达，等待原生开始')).toBeVisible();
    expect(screen.queryByText('运行中')).not.toBeInTheDocument(); expect(screen.getByText('已发出，等待原生结果')).toBeVisible();
  });
  it('does not infer approval or execution for a pending latest tool', () => {
    render(<RunReference run={{ ...runActivity, latest_activity: { ...executorLatest, status: 'pending' } }} worker={feedWorker}/>);
    expect(screen.getByText('等待原生反馈')).toBeVisible();
    expect(screen.queryByText(/运行中|已批准|已允许/)).not.toBeInTheDocument();
  });
  it('opens the run view only through the callback', () => {
    const open = vi.fn(); const { rerender } = render(<RunReference run={runActivity} worker={feedWorker} onOpen={open}/>);
    fireEvent.click(screen.getByRole('button', { name: '查看运行过程：复核检索实验的失败用例' })); expect(open).toHaveBeenCalledTimes(1);
    rerender(<RunReference run={runActivity} worker={feedWorker}/>); expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });
  it('falls back to the given goal or a generic heading and omits the latest line when there is none', () => {
    const { rerender } = render(<RunReference run={{ ...runActivity, latest_activity: null, turn_state: null }} goal="整理复核报告"/>);
    expect(screen.getByRole('article', { name: '执行者运行：整理复核报告' })).toHaveTextContent('执行者');
    expect(screen.getByText('尚无原生轮次')).toBeVisible(); expect(document.querySelector('.run-reference-latest')).toBeNull();
    rerender(<RunReference run={{ ...runActivity, latest_activity: { ...executorLatest, status: 'completed' }, turn_state: 'completed' }}/>);
    const settled = screen.getByRole('article', { name: '执行者运行：执行者运行' });
    expect(settled).toBeVisible(); expect(settled).toHaveAttribute('data-settled', 'true'); expect(settled).toHaveAttribute('data-tone', 'success');
    expect(screen.queryByText('最近轮次：已完成')).not.toBeInTheDocument();
  });
  it('offers a plain-text latest-activity line with the same status words', () => {
    expect(activityLine(executorLatest, 'running')).toBe('运行 pytest tests/test_retrieval.py -k recall · 运行中');
    expect(activityLine(executorLatest, 'completed')).toBe('运行 pytest tests/test_retrieval.py -k recall · 已发出，等待原生结果');
    expect(activityLine({ ...executorLatest, kind: 'plan', plan: [], status: 'completed' }, null)).toBe('更新计划 0/0 项完成 · 已更新');
  });
  it('formats the Run turn line', () => {
    const run = (turn_state: RunActivity['turn_state'], active_since_ms: number | null = null) => ({ turn_state, active_since_ms });
    expect(runTurnText(run('running'), 0)).toBe('正在运行'); expect(runTurnText(run('running', 1000), 500)).toBe('正在运行 · 已用 0ms');
    expect(runTurnText(run('failed'), 0)).toBe('最近轮次：失败'); expect(runTurnText(run(null), 0)).toBe('尚无原生轮次');
  });
});
