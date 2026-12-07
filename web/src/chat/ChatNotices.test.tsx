import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import ChatNotices from './ChatNotices';
import { chatReadiness } from './chatReadiness';
import { instances, project } from '../test/chatFixtures';
import type { AgentInstance, ReportedBudgetStatus } from './types';
import { LabActivityContext } from '../labActivity';

const authorized = { native_config: true, model_calls: true, max_turns: 10, used_turns: 2 };
const coordinator: AgentInstance = { ...instances[0], availability: 'available', detail: null };
const budget: ReportedBudgetStatus = { limits: { tokens: '100', cost_usd: null }, reported_tokens: '100', reported_cost_usd: '0', in_flight_turns: 0, unknown_token_turns: 0, unknown_cost_turns: 0, unrecorded_turns: 0, token_coverage: [], blockers: ['tokens_reached'] };
const props = () => ({ project: project(), coordinator, initializing: false, connected: true, locked: false, refreshError: '', onRetryRefresh: vi.fn(), onRetryFeed: vi.fn(), onStart: vi.fn(), onProfile: vi.fn(), onAuthorize: vi.fn() });

describe('chat preparation and actionable readiness', () => {
  it('removes stale read failures only after the lifecycle confirms service end', () => {
    const base = props(); const lifecycle = { active: true, serviceEnded: false, openExit: vi.fn(), work: vi.fn() };
    const view = render(<LabActivityContext.Provider value={lifecycle}><ChatNotices {...base} connected={false} refreshError="请检查启动终端" feedError="断开"/></LabActivityContext.Provider>);
    expect(screen.getByText(/读取最新状态失败/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看详情' }));
    expect(screen.getByText(/请检查启动终端/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); expect(base.onRetryRefresh).toHaveBeenCalledOnce();
    view.rerender(<LabActivityContext.Provider value={{ ...lifecycle, active: false, serviceEnded: true }}><ChatNotices {...base} connected={false} refreshError="请检查启动终端" feedError="断开"/></LabActivityContext.Provider>);
    expect(screen.queryByText(/请检查启动终端/)).not.toBeInTheDocument(); expect(screen.queryByText(/读取对话记录失败/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '重新读取' })).not.toBeInTheDocument();
    expect(screen.queryByRole('region', { name: '开始前需处理' })).not.toBeInTheDocument();
    view.rerender(<LabActivityContext.Provider value={{ ...lifecycle, active: false }}><ChatNotices {...base} connected={false} feedError="断开"/></LabActivityContext.Provider>);
    expect(screen.getByText(/读取对话记录失败/)).toBeVisible();
  });
  it.each(['missing', 'unsupported', 'needs_check'] as const)('prioritizes %s over missing authorization and retains the full diagnosis', availability => {
    const base = props(); const detail = '服务返回的完整诊断与处理依据';
    render(<ChatNotices {...base} coordinator={{ ...coordinator, availability, detail }}/>);
    const panel = screen.getByRole('region', { name: '开始前需处理' });
    expect(within(panel).getByRole('button', { name: '配置来源' })).toBeVisible();
    expect(screen.queryByText(detail)).not.toBeInTheDocument(); expect(screen.queryByText('本工作区的 Agent 使用已关闭，可在用量设置中开启。')).not.toBeInTheDocument();
    fireEvent.click(within(panel).getByRole('button', { name: '配置来源' })); expect(base.onProfile).toHaveBeenCalledOnce(); expect(base.onAuthorize).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole('button', { name: '查看说明' })); expect(screen.getByText(detail)).toBeVisible(); expect(screen.getByText('本工作区的 Agent 使用已关闭，可在用量设置中开启。')).toBeVisible();
    fireEvent.click(within(panel).getByRole('button', { name: '用量设置' })); expect(base.onAuthorize).toHaveBeenCalledOnce();
  });
  it.each([
    [{ native_config: false, model_calls: false }, '此对话的 Agent 使用已关闭，可在用量设置中开启。'],
    [{ native_config: false, model_calls: true }, '此对话的 Agent 使用已关闭，可在用量设置中开启。'],
    [{ native_config: true, model_calls: false }, '此对话的 Agent 使用已关闭，可在用量设置中开启。'],
  ] as const)('describes disabled Agent usage for missing permissions: %s', (permissions, message) => {
    const base = props(); render(<ChatNotices {...base} project={project({ conversation_id: 'conversation-1', authorization: { ...authorized, ...permissions } })}/>);
    expect(screen.getByRole('status')).toHaveTextContent(message);
    expect(screen.getByRole('button', { name: '用量设置' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '用量设置' })); expect(base.onAuthorize).toHaveBeenCalledOnce();
  });
  it('gives an explicit native turn limit and combines reported budget reasons without duplicate authorization actions', () => {
    const base = props(); const snapshot = project({ authorization: { ...authorized, used_turns: 10 } });
    const view = render(<ChatNotices {...base} project={snapshot}/>);
    expect(screen.getByRole('status')).toHaveTextContent('预算限制');
    expect(screen.queryByText('已达到你设置的 10 轮上限（已用 10 轮）。')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '用量设置' })); expect(base.onAuthorize).toHaveBeenCalledOnce();
    view.rerender(<ChatNotices {...base} project={{ ...snapshot, reported_budget: budget }}/>);
    expect(screen.getAllByRole('region', { name: '开始前需处理' })).toHaveLength(1);
    expect(screen.getAllByRole('button', { name: '用量设置' })).toHaveLength(1);
    expect(screen.getByRole('status')).toHaveTextContent('预算限制');
    fireEvent.click(screen.getByRole('button', { name: '查看说明' }));
    expect(screen.getByText('已达到用量上限，可在用量设置中调整。')).toBeVisible();
    expect(screen.getByText('已达到你设置的 10 轮上限（已用 10 轮）。')).toBeVisible();
  });
  it('keeps unknown reported usage explicit instead of suggesting a larger limit fixes it', () => {
    const state = project({ authorization: authorized, reported_budget: { ...budget, blockers: ['cost_usage_unknown'], unpriced_sources: [] } });
    const readiness = chatReadiness(state, coordinator);
    expect(readiness?.reason).toBe('需核对费用');
    expect(readiness?.details).toContain('部分轮次缺少可计入的费用，请在用量设置中核对定价。');
    expect(readiness?.action).toBe('authorize');
  });
  it('routes configured authorization with unresolved catalog readiness to its existing launch confirmation', () => {
    const base = props(); render(<ChatNotices {...base} project={project({ authorization: authorized })} coordinator={{ ...coordinator, runtime: 'opencode', runtime_label: 'OpenCode', availability: 'requires_authorization', detail: '请核对可执行文件。' }}/>);
    expect(screen.getByRole('status')).toHaveTextContent('请核对 分析实例 的启动程序与授权。');
    fireEvent.click(screen.getByRole('button', { name: '启动程序' })); expect(base.onProfile).toHaveBeenCalledOnce(); expect(base.onAuthorize).not.toHaveBeenCalled();
  });
  it('keeps read-only details usable but blocks actions while disconnected or a request is unresolved', () => {
    const base = props(); const view = render(<ChatNotices {...base} connected={false}/>);
    expect(screen.getByRole('button', { name: '用量设置' })).toBeDisabled(); expect(screen.getByRole('button', { name: '配置来源' })).toBeDisabled();
    view.rerender(<ChatNotices {...base} locked coordinator={undefined}/>); expect(screen.getByRole('button', { name: '设置主控' })).toBeDisabled();
    view.rerender(<ChatNotices {...base} locked/>); expect(screen.getByRole('button', { name: '用量设置' })).toBeDisabled();
  });
  it('does not invent preparation while loading, ready or recovering, and keeps budget action during recovery', () => {
    const base = props(); const view = render(<ChatNotices {...base} initializing/>); expect(screen.queryByRole('region', { name: '开始前需处理' })).not.toBeInTheDocument();
    view.rerender(<ChatNotices {...base} project={project({ authorization: authorized })}/>); expect(screen.queryByRole('region', { name: '开始前需处理' })).not.toBeInTheDocument();
    const recovery = { session_id: 'registered', reason: '核对原会话', available: true };
    view.rerender(<ChatNotices {...base} project={project({ recovery })}/>); expect(screen.queryByRole('region', { name: '开始前需处理' })).not.toBeInTheDocument();
    view.rerender(<ChatNotices {...base} project={project({ recovery, authorization: authorized, reported_budget: budget })}/>); expect(screen.getByRole('button', { name: '用量设置' })).toBeVisible(); expect(screen.queryByRole('button', { name: '配置来源' })).not.toBeInTheDocument();
    expect(chatReadiness(project({ authorization: authorized }), coordinator)).toBeNull();
    expect(chatReadiness(project(), undefined)).toBeNull();
  });
});
