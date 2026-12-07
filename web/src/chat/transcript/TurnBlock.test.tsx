import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { useState, type ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { activity, executorPlan, feedInstances, feedMessage, T0, turnView } from '../../test/feedFixtures';
import { summaryReport } from '../../test/summaryFixtures';
import type { TurnItem } from '../feed/feedStore';
import type { TurnState, TurnView } from '../feed/types';
import type { AgentInstance, SummaryReport } from '../types';
import TurnInfoCard from '../TurnInfoCard';
import { TranscriptProvider } from './context';
import TurnBlock from './TurnBlock';

const renderMessage = vi.fn((message: { text: string }) => <p>记录：{message.text}</p>);

function TurnHarness({
  turn,
  items = [],
  instances = feedInstances,
  report = null,
  live,
  compactHeader,
  renderSummary,
}: {
  turn: TurnView;
  items?: TurnItem[];
  instances?: AgentInstance[];
  report?: SummaryReport | null;
  live?: boolean;
  compactHeader?: boolean;
  renderSummary?: (report: SummaryReport) => ReactNode;
}) {
  const [inspectedTurnId, setInspectedTurnId] = useState<string | null>(null);
  return (
    <TranscriptProvider
      instances={instances}
      inspectedTurnId={inspectedTurnId}
      onInspectTurnDetails={target => setInspectedTurnId(current => (current === target.id ? null : target.id))}
    >
      <TurnBlock turn={turn} items={items} report={report} live={live} compactHeader={compactHeader} renderMessage={renderMessage} renderSummary={renderSummary}/>
      {inspectedTurnId === turn.id && (
        <TurnInfoCard turn={turn} instances={instances} onClose={() => setInspectedTurnId(null)}/>
      )}
    </TranscriptProvider>
  );
}

function block(turn: TurnView, items: TurnItem[] = [], extra: { report?: SummaryReport | null; live?: boolean; compactHeader?: boolean; renderSummary?: (report: SummaryReport) => ReactNode } = {}) {
  return render(<TurnHarness turn={turn} items={items} report={extra.report ?? null} live={extra.live} compactHeader={extra.compactHeader} renderSummary={extra.renderSummary}/>);
}
const footer = (container: HTMLElement) => container.querySelector('.turn-status') as HTMLElement;
afterEach(() => { vi.useRealTimers(); });

describe('turn block & floating turn info card', () => {
  it('preserves an open tool row when the turn grows from one read into a process and keeps focus across later rows', () => {
    const first = activity({ output_preview: { text: 'Preserved source excerpt', truncated: false, total_bytes: 24 } });
    const second = activity({ id: 'second', order: '2', summary: 'next.md' });
    const third = activity({ id: 'third', order: '3', summary: 'third.md' });
    const tree = (items: TurnItem[]) => <TranscriptProvider instances={feedInstances}><TurnBlock turn={turnView({ state: 'running' })} items={items} report={null} renderMessage={renderMessage}/></TranscriptProvider>;
    const { container, rerender } = render(tree([{ kind: 'activity', activity: first }]));
    fireEvent.click(screen.getByRole('button', { name: /读取.*projects.rs/ }));
    expect(screen.getByLabelText('工具输出')).toHaveTextContent('Preserved source excerpt');

    rerender(tree([{ kind: 'activity', activity: first }, { kind: 'activity', activity: second }]));
    const firstInProcess = screen.getByRole('button', { name: /读取.*projects.rs/ });
    expect(firstInProcess).toHaveAttribute('aria-expanded', 'true');
    const output = screen.getByLabelText('工具输出');
    expect(output).toBeVisible(); expect(output).toHaveTextContent('Preserved source excerpt');
    expect(container.querySelector('details.turn-process')).toHaveAttribute('open');
    expect(container.querySelector('.turn-process-summary')).toHaveTextContent('已读取 2 个文件');

    firstInProcess.focus();
    rerender(tree([{ kind: 'activity', activity: first }, { kind: 'activity', activity: second }, { kind: 'activity', activity: third }]));
    expect(screen.getByLabelText('工具输出')).toBe(output); expect(firstInProcess).toHaveFocus();
    expect(container.querySelector('.turn-process-summary')).toHaveTextContent('已读取 3 个文件');
  });

  it('heads the turn with instance, role, runtime and a short model identity', () => {
    const { unmount } = block(turnView({ observed_model: 'vendor/gpt-5-codex' }));
    const header = screen.getByRole('region', { name: '分析实例的轮次' }).querySelector('header')!;
    expect(header.querySelector('.turn-avatar')).toHaveAttribute('data-runtime', 'codex');
    expect(header).toHaveTextContent('分析实例');
    expect(header.querySelector('strong')).toHaveAttribute('title', '主控 · Codex');
    expect(header.querySelector('.turn-model')).toHaveTextContent('GPT 5 codex');
    expect(header.querySelector('.turn-model')).toHaveAttribute('title', 'vendor/gpt-5-codex');
    expect(header).not.toHaveTextContent('会话使用');
    expect(header).not.toHaveTextContent('思考深度未记录');
    unmount();

    block(turnView({ instance_id: 'claude-one', role: 'executor', revision: 2 }));
    const executor = screen.getByRole('region', { name: '审查实例的轮次' });
    expect(executor.querySelector('.turn-avatar')).toHaveAttribute('data-runtime', 'claude');
    expect(executor.querySelector('strong')).toHaveAttribute('title', '执行者 · Claude Code');
    expect(within(executor).getByText('r2')).toBeVisible();
  });

  it('always shows the agent icon even on compact consecutive turn headers', () => {
    block(turnView({ instance_id: 'claude-one', role: 'executor', observed_model: 'claude-sonnet-4-5' }), [], { compactHeader: true });
    const header = screen.getByRole('region', { name: '审查实例的轮次' }).querySelector('header')!;
    expect(header).toHaveClass('is-compact');
    expect(header.querySelector('.turn-avatar')).toHaveAttribute('data-runtime', 'claude');
    expect(header.querySelector('strong')).toHaveTextContent('审查实例');
    expect(header.querySelector('.turn-model-meta')).toBeNull();
  });

  it.each([undefined, null, 'vendor/historical-model'])('keeps historical model identity %s unchanged when the current instance model changes', observed_model => {
    const turn = turnView({ observed_model });
    const tree = (model: string | null) => (
      <TurnHarness
        turn={turn}
        instances={feedInstances.map(instance => instance.instance_id === turn.instance_id ? { ...instance, model } : instance)}
      />
    );
    const { container, rerender } = render(tree(null));
    const original = container.querySelector('.turn-model')?.textContent ?? null;
    expect(original).toBe(observed_model ? 'historical model' : null);
    fireEvent.click(screen.getByRole('button', { name: '本轮详情' }));
    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(container.querySelector('.turn-details')).toBeNull();
    expect(card).toHaveTextContent(observed_model ? 'vendor/historical-model' : '未记录');
    rerender(tree('qa-provider/gpt-research-very-long-model-name'));
    expect(container.querySelector('.turn-model')?.textContent ?? null).toBe(original);
    expect(container.querySelector('.turn-header')).not.toHaveTextContent('qa-provider/gpt-research-very-long-model-name');
    expect(card).not.toHaveTextContent('qa-provider/gpt-research-very-long-model-name');
  });

  it.each([
    [{}, '未记录', '思考深度未记录'],
    [{ requested_effort: 'high' }, 'high', '请求思考 high · 实际深度未报告'],
    [{ requested_effort: 'high', observed_effort: 'medium' }, 'medium', '思考 medium（原生报告） · 请求 high'],
  ] as const)('keeps the attempt effort %j independent of current instance settings', (facts, expectedToken, expectedTitle) => {
    const turn = turnView(facts);
    const tree = (reasoning_effort: string | null) => (
      <TurnHarness
        turn={turn}
        instances={feedInstances.map(instance => ({ ...instance, reasoning_effort }))}
      />
    );
    const { rerender } = render(tree(null));
    fireEvent.click(screen.getByRole('button', { name: '本轮详情' }));
    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(within(card).getByTitle(expectedTitle)).toHaveTextContent(expectedToken);
    rerender(tree('ultra'));
    expect(within(card).getByTitle(expectedTitle)).toHaveTextContent(expectedToken);
    expect(card).not.toHaveTextContent('ultra');
  });

  it('falls back to the role name when the instance is unknown', () => {
    block(turnView({ instance_id: 'gone', state: 'running', ended_at_ms: null }));
    expect(screen.getByRole('region', { name: '主控的轮次' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '本轮详情' }));
    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(within(card).getByTitle('该轮模型未记录')).toHaveTextContent('未记录');
    expect(within(card).getByTitle('思考深度未记录')).toHaveTextContent('未记录');
    expect(within(card).queryByText('用量未知')).not.toBeInTheDocument();
  });

  it('labels a finished turn with Lab-observed duration and says usage is unknown rather than 0', () => {
    const { container } = block(turnView());
    fireEvent.click(screen.getByRole('button', { name: '本轮详情' }));
    expect(footer(container)).toHaveAttribute('aria-label', '已完成');
    expect(footer(container)).toHaveTextContent('42s');
    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(within(card).getByText('42s')).toBeVisible();
    expect(within(card).getByText('用量未知')).toBeVisible();
    expect(screen.queryByText(/\b0 tokens/)).not.toBeInTheDocument();
  });

  it('shows upstream usage with unknown parts marked as unknown', () => {
    block(turnView({ usage: { source: 'upstream', scope: 'last_request', input_includes_cache: true, input_tokens: 12000, output_tokens: null, cost_usd: 0.0123 } }));
    fireEvent.click(screen.getByRole('button', { name: '本轮详情' }));
    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(within(card).getByText('12,000 入 / 未知 出')).toBeVisible();
    expect(within(card).getByText(/最后请求.*输入含缓存.*费用 \$0\.01/)).toBeVisible();
  });

  it('omits a duration it cannot know', () => {
    const { container } = block(turnView({ started_at_ms: null }));
    fireEvent.click(screen.getByRole('button', { name: '本轮详情' }));
    expect(footer(container)).not.toHaveTextContent('耗时');
    expect(within(screen.getByRole('complementary', { name: '本轮详情' })).getByText('用量未知')).toBeVisible();
  });

  it.each<[TurnState | 'future', string]>([
    ['planned', '等待投递'], ['writing', '正在投递原生输入'], ['accepted', '已送达，等待原生开始'], ['interrupted', '已中断'],
    ['failed', '失败'], ['reconcile', '待核对'], ['abandoned', '已放弃 · 结果未知'], ['future', '轮次状态未知'],
  ])('labels %s as "%s" in text and never as running', (state, label) => {
    const { container } = block(turnView({ state: state as TurnState, ended_at_ms: null }));
    expect(footer(container)).toHaveTextContent(label); expect(footer(container)).not.toHaveTextContent('正在运行');
    expect(footer(container).className).toMatch(/tone-/); expect(container.querySelector('.turn-spinner')).toBeNull();
  });

  it('ticks the elapsed time only while running', () => {
    vi.useFakeTimers(); vi.setSystemTime(T0 + 5000);
    const { container } = block(turnView({ state: 'running', ended_at_ms: null }), [], { live: true });
    expect(footer(container)).toHaveTextContent('正在运行'); expect(screen.getByText('已用 5.0s')).toBeVisible(); expect(container.querySelector('.turn-spinner')).not.toBeNull();
    act(() => { vi.advanceTimersByTime(7000); }); expect(screen.getByText('已用 12s')).toBeVisible();
    expect(screen.getByText('正在运行')).toHaveAttribute('aria-live', 'polite'); expect(screen.getByText('已用 12s')).not.toHaveAttribute('aria-live');
    expect(footer(container)).not.toHaveTextContent('用量');
  });

  it('shows the failure category where the turn failed, with the full reason and source folded under details', () => {
    const message = 'my-workbuddy-free: 非法模型 (invalid_request_error)\n[环境变量或凭据已隐藏]';
    const { container, unmount } = block(turnView({ state: 'failed', error: { code: 'codex_turn_failed', category: 'model_unavailable', source: 'native', message, truncated: false } }));
    const error = container.querySelector('.turn-error') as HTMLElement;
    expect(within(error).getByText('本轮失败 · 模型不可用')).toBeVisible();
    const detail = error.querySelector('pre') as HTMLElement;
    expect(detail).not.toBeVisible(); expect(within(error).getByText('codex_turn_failed')).not.toBeVisible();
    fireEvent.click(within(error).getByText('详情'));
    expect(detail).toBeVisible();
    expect(detail).toHaveTextContent('my-workbuddy-free: 非法模型 (invalid_request_error)');
    expect(detail).toHaveTextContent('[环境变量或凭据已隐藏]');
    expect(within(error).getByText(/来源：原生终态/)).toBeVisible();
    expect(within(error).getByRole('button', { name: '复制错误' })).toBeVisible();
    expect(within(error).queryByText(/已截断|前一部分/)).toBeNull();
    unmount();
    const second = block(turnView({ state: 'failed', error: { code: 'pi_stop_error', category: 'future_kind', source: 'none', message: null, truncated: false } }));
    expect(screen.getByText('本轮失败 · 其他错误')).toBeVisible();
    expect(screen.getByText('pi_stop_error')).not.toBeVisible();
    expect(screen.getByText('原生未提供更多说明。')).toBeInTheDocument();
    second.unmount();
    block(turnView({ state: 'failed', error: { code: 'claude_result_error', category: 'rate_limited', source: 'stderr', message: 'x'.repeat(300), truncated: true } }));
    expect(screen.getByText('本轮失败 · 请求过于频繁')).toBeVisible();
    expect(screen.getByText('x'.repeat(300))).not.toBeVisible();
    expect(screen.getByText('原因过长，只保留了前一部分。')).toBeInTheDocument();
    expect(screen.getByText(/来源：进程错误输出/)).toBeInTheDocument();
  });

  it('names the model a session reported and explains a model failure of a catalog session that keeps it', () => {
    const opencode: AgentInstance = { instance_id: 'opencode-one', version: '1', label: 'OpenCode 主控', runtime: 'opencode', model: null, roles: ['coordinator', 'executor'], availability: 'available', detail: null };
    const instances = [...feedInstances, opencode];
    const failure = { code: 'acp_prompt_rejected', category: 'model_unavailable', source: 'native', message: 'model "vendor/old-model" is set not to be served', truncated: false };
    const turn = turnView({ instance_id: 'opencode-one', state: 'failed', observed_model: 'vendor/old-model', error: failure });
    const { container, rerender, unmount } = render(<TranscriptProvider instances={instances}><TurnBlock turn={turn} items={[]} report={null} renderMessage={renderMessage}/></TranscriptProvider>);
    expect(container.querySelector('.turn-model')).toHaveTextContent('old model');
    expect(container.querySelector('.turn-model')).toHaveAttribute('title', 'vendor/old-model');
    const error = container.querySelector('.turn-error') as HTMLElement;
    expect(within(error).getByText('原生会话沿用模型 vendor/old-model，修改原生默认模型只影响新会话。')).toBeVisible();
    rerender(<TranscriptProvider instances={[...feedInstances, { ...opencode, model: 'vendor/new-model' }]}><TurnBlock turn={turn} items={[]} report={null} renderMessage={renderMessage}/></TranscriptProvider>);
    expect(container.querySelector('.turn-model')).toHaveTextContent('old model');
    expect(container.querySelector('.turn-model')).toHaveAttribute('title', 'vendor/old-model');
    expect(within(error).getByText('原生会话沿用模型 vendor/old-model，修改原生默认模型只影响新会话。')).toBeVisible();
    expect(within(error).queryByRole('button', { name: /^(?!复制错误$)/ })).toBeNull(); unmount();
    const codex = block(turnView({ instance_id: 'claude-one', state: 'failed', observed_model: 'claude-model', error: failure }));
    expect(codex.container.querySelector('.turn-error-hint')).toBeNull(); codex.unmount();
    const other = render(<TranscriptProvider instances={instances}><TurnBlock turn={{ ...turn, error: { ...failure, category: 'rate_limited' } }} items={[]} report={null} renderMessage={renderMessage}/></TranscriptProvider>);
    expect(other.container.querySelector('.turn-error-hint')).toBeNull();
  });

  it('opens complete historical facts in the floating turn-info card and closes cleanly', () => {
    const { container } = block(turnView({ observed_model: 'vendor/gpt-5-codex', requested_effort: 'high', observed_effort: 'medium' }));
    const toggle = screen.getByRole('button', { name: '本轮详情' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelector('.turn-header')).toHaveTextContent('思考 medium · 请求 high');
    expect(container.querySelector('.turn-details')).toBeNull();
    expect(screen.queryByRole('complementary', { name: '本轮详情' })).toBeNull();

    toggle.focus();
    fireEvent.click(toggle);
    expect(screen.getByRole('button', { name: '收起本轮详情' })).toBe(toggle);
    expect(toggle).toHaveFocus();
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(container.querySelector('.transcript-turn')).toHaveAttribute('data-inspected', 'true');

    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(document.getElementById(toggle.getAttribute('aria-controls')!)).toBe(card);
    expect(card).toHaveTextContent('vendor/gpt-5-codex');
    expect(card).toHaveTextContent('medium');
    expect(card).toHaveTextContent('请求 high · 实际 medium');
    expect(card).toHaveTextContent('用量未知');

    fireEvent.click(toggle);
    expect(screen.queryByRole('complementary', { name: '本轮详情' })).toBeNull();
    expect(toggle).toHaveFocus();
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelector('.transcript-turn')).not.toHaveAttribute('data-inspected');
  });

  it('keeps requested effort visibly unconfirmed until this turn reports its actual effort', () => {
    const turn = turnView({ state: 'running', requested_effort: 'high', observed_model: 'vendor/model' });
    const { container, rerender } = render(<TurnHarness turn={turn}/>);
    expect(container.querySelector('.turn-effort-summary')).toHaveTextContent('请求 high');
    expect(container.querySelector('.turn-effort-summary')).not.toHaveTextContent('思考 high');
    const toggle = screen.getByRole('button', { name: '本轮详情' });
    toggle.focus();
    fireEvent.click(toggle);
    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(within(card).getByTitle('请求思考 high · 实际深度未报告')).toHaveTextContent('high');
    rerender(<TurnHarness turn={{ ...turn, observed_effort: 'medium', state: 'completed' }}/>);
    expect(toggle).toHaveFocus();
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(container.querySelector('.turn-effort-summary')).toHaveTextContent('思考 medium · 请求 high');
    expect(within(card).getByTitle('思考 medium（原生报告） · 请求 high')).toHaveTextContent('medium');
    expect(within(card).getByText('用量未知')).toBeVisible();
  });

  it('renders plan updates in sequence, reasoning collapsed and routes records through the message slot', () => {
    const older = { ...executorPlan, id: 'old-plan', plan: [{ text: '旧计划', status: 'pending' as const }] };
    const items: TurnItem[] = [
      { kind: 'activity', activity: older },
      { kind: 'activity', activity: activity({ id: 'thinking', kind: 'reasoning', tool_name: 'reasoning', summary: '', output_preview: { text: '先确认失败用例', total_bytes: 21, truncated: false } }) },
      { kind: 'message', message: feedMessage({ id: 'routed', display_text: '已派发任务' }) },
      { kind: 'activity', activity: executorPlan },
      { kind: 'text', message: feedMessage({ id: 'prose', text: '**完成**复核' }) },
    ];
    const { container } = block(turnView(), items);
    const process = container.querySelector('details.turn-process') as HTMLElement;
    expect(process).not.toHaveAttribute('open');
    fireEvent.click(process.querySelector('summary')!);
    expect(process).toHaveAttribute('open');
    expect(screen.getByRole('button', { name: /已思考/ })).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelector('.reasoning-text')).toBeNull();
    expect(renderMessage).toHaveBeenCalledWith(expect.objectContaining({ id: 'routed' })); expect(screen.getByText('记录：主控正文')).toBeVisible();
    const latestPlan = screen.getByRole('button', { name: /更新计划\s*1\/3 项完成/ });
    fireEvent.click(latestPlan);
    expect(screen.getByText('核对召回率计算')).toBeVisible();
    expect(screen.queryByText('计划步骤过多或格式不受支持，只显示了部分步骤')).not.toBeInTheDocument();
    expect(container.querySelector('.assistant-text strong')).toHaveTextContent('完成');
  });

  it('warns on a plan activity when the native shape was only partly understood', () => {
    const partial = { ...executorPlan, flags: { private_file: false, unsupported_shape: true, hidden_fields: 0 } };
    block(turnView(), [{ kind: 'activity', activity: partial }]);
    fireEvent.click(screen.getByRole('button', { name: /更新计划\s*1\/3 项完成/ }));
    expect(screen.getByText('计划步骤过多或格式不受支持，只显示了部分步骤')).toBeVisible();
  });

  it('lets a SummaryOnly turn delegate to the injected summary renderer and show no prose', () => {
    const report = summaryReport({ turn_id: 'turn-c1' }); const renderSummary = vi.fn(() => <p>正式汇总</p>);
    const { container, unmount } = block(turnView({ summary_only: true }), [], { report, renderSummary });
    expect(renderSummary).toHaveBeenCalledWith(report); expect(screen.getByText('正式汇总')).toBeVisible();
    expect(container.querySelector('.turn-header')).toBeNull(); expect(container.querySelector('.assistant-text')).toBeNull(); unmount();
    block(turnView({ summary_only: true, state: 'running', ended_at_ms: null }), [], { live: true });
    expect(screen.getByRole('region', { name: '分析实例的自动汇总轮次' })).toHaveTextContent('自动汇总 · 正在运行');
  });

  it('shows a SummaryOnly turn’s failure banner and any non-prose traces it carries', () => {
    block(turnView({ summary_only: true, state: 'failed', error: { code: 'summary_failed', category: 'other', source: 'none', message: null, truncated: false } }), [{ kind: 'activity', activity: activity({ summary: 'notes.md' }) }]);
    expect(screen.getByText('本轮失败 · 其他错误')).toBeVisible(); expect(screen.getByRole('button', { name: /读取\s*notes\.md/ })).toBeVisible();
  });
});
