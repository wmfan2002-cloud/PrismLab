import { fireEvent, render, screen, within } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import {
  activity, executorTurn, feedInstances, feedMessage, feedResponse, feedWorker, liveCommand, mainFeed, runActivity, runFeed, runningTurn,
  streamingText, summaryOnlyReport, turnView,
} from '../../test/feedFixtures';
import { applyFeed, emptyFeed, type FeedState } from '../feed/feedStore';
import type { FeedResponse, FeedScope, TurnState } from '../feed/types';
import type { AgentInstance, SummaryReport } from '../types';
import TurnInfoCard from '../TurnInfoCard';
import Transcript, { type TranscriptProps } from './Transcript';
import { structuredMessages } from '../../test/structuredMessages';

const main = applyFeed(emptyFeed, mainFeed);
function view(props: Partial<TranscriptProps> & { feed?: FeedState; scope?: FeedScope } = {}) {
  return render(<Transcript feed={main} scope="main" instances={feedInstances} workers={[feedWorker]} {...props}/>);
}
function InspectableTranscript({ feed, instances = feedInstances }: { feed: FeedState; instances?: AgentInstance[] }) {
  const [inspectedTurnId, setInspectedTurnId] = useState<string | null>(null);
  const inspected = inspectedTurnId ? feed.turns[inspectedTurnId] : null;
  return <>
    <Transcript
      feed={feed}
      scope="main"
      instances={instances}
      workers={[feedWorker]}
      inspectedTurnId={inspectedTurnId}
      onInspectTurnDetails={turn => setInspectedTurnId(current => (current === turn.id ? null : turn.id))}
    />
    {inspected && <TurnInfoCard turn={inspected} instances={instances} onClose={() => setInspectedTurnId(null)}/>}
  </>;
}
function withTurnState(state: TurnState): FeedState {
  return applyFeed(main, feedResponse({ rev: '2000', turns: [{ ...runningTurn, rev: '2000', state }] }));
}
/** Direct children of the transcript, labelled by what they render. */
function outline(container: HTMLElement) {
  return [...container.querySelector('.transcript')!.children].map(child => {
    if (child.matches('section')) return `turn:${child.getAttribute('aria-label')}`;
    const inner = child.firstElementChild!;
    if (inner.matches('.run-reference')) return `run:${inner.getAttribute('aria-label')}`;
    if (inner.matches('.activity-row.legacy')) return 'legacy';
    return `entry:${inner.getAttribute('aria-label') ?? inner.textContent}`;
  });
}

describe('transcript (main scope)', () => {
  it('opens a historical submission’s own outputs rather than the latest worker run', () => {
    const onOpenOutputs = vi.fn(); const submission = structuredMessages.find(item => item.kind === 'submission')!;
    const record = feedMessage({ ...submission, turn_id: null, run_id: 'historical-run' });
    view({ feed: applyFeed(emptyFeed, feedResponse({ messages: [record] })), onOpenOutputs });
    fireEvent.click(screen.getByRole('button', { name: '查看运行成果' })); expect(onOpenOutputs).toHaveBeenCalledWith(record.task_id, 'historical-run');
  });
  it('orders top-level entries by first-observed order and anchors the Run card after its dispatch', () => {
    const summary = vi.fn((report: SummaryReport) => <p>正式汇总：{report.summary}</p>);
    const { container } = view({ reports: [summaryOnlyReport], renderSummary: summary });
    expect(outline(container)).toEqual([
      'legacy', 'entry:你的消息', 'turn:分析实例的轮次', 'run:执行者运行：复核检索实验的失败用例',
      'turn:分析实例的自动汇总轮次', 'entry:你的消息', 'turn:分析实例的轮次',
    ]);
    expect(summary).toHaveBeenCalledWith(summaryOnlyReport); expect(screen.getByText('正式汇总：已核对执行者提交，采用数据集 A。')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
  });
  it('interleaves prose and tool traces of a turn by `order`, summarising folded process stretches', () => {
    view({ onOpenTask: vi.fn() });
    const turn = screen.getAllByRole('region', { name: '分析实例的轮次' })[0];
    expect(within(turn).getByText('已读取 2 个文件，搜索 1 次，运行 2 条命令')).toBeVisible();
    const body = turn.cloneNode(true) as HTMLElement;
    body.querySelectorAll('.turn-process-summary').forEach(summary => summary.remove());
    const text = body.textContent!;
    const positions = [
      '我先看一下项目结构', 'projects.rs', 'store.rs', 'fn tick', 'cargo fmt --check', 'cargo test -p prismlab-web',
      '测试失败在', '编辑2 个文件', 'github · search_issues', '提出派工', '已派发任务（修订 1）', 'npm run lint', '已派发执行者复核',
    ].map(part => text.indexOf(part));
    expect(positions.every(position => position >= 0)).toBe(true);
    expect([...positions].sort((left, right) => left - right)).toEqual(positions);
    // The routed dispatch projection keeps its own renderer (MessageView, plain text) and task link.
    expect(within(turn).getByRole('button', { name: '查看任务 · 复核检索实验的失败用例' })).toBeVisible();
  });
  it('shows legacy kind:"tool" records through LegacyToolRow without Markdown', () => {
    view(); const legacy = screen.getByText('旧格式记录').closest('.activity-row')!;
    expect(within(legacy as HTMLElement).getByText('工具结束：读取文件')).toBeVisible();
    fireEvent.click(within(legacy as HTMLElement).getByRole('button'));
    expect(legacy.querySelector('pre')).toHaveTextContent('输出：# PrismLab');
    expect(legacy.querySelector('h1')).toBeNull();
  });
  it('never renders a SummaryOnly turn’s streamed text, with or without a formal report', () => {
    const { unmount } = view({ reports: [summaryOnlyReport], renderSummary: report => <p>{report.summary}</p> });
    expect(screen.queryByText(/streamed-summary-text/)).not.toBeInTheDocument(); unmount();
    view();
    expect(screen.queryByText(/streamed-summary-text/)).not.toBeInTheDocument();
    expect(within(screen.getByRole('region', { name: '分析实例的自动汇总轮次' })).getByText('自动汇总 · 已完成')).toBeVisible();
  });
  it('keeps streaming tool process collapsed by default, and says "正在运行" / "运行中" only while the turn is running', () => {
    const { rerender } = view();
    const live = () => screen.getAllByRole('region', { name: '分析实例的轮次' })[1];
    const process = live().querySelector('details.turn-process')!;
    expect(process).not.toHaveAttribute('open');
    expect(within(live()).getByText('正在运行')).toBeVisible();
    expect(within(process.querySelector('summary')!).getByText(/运行中/)).toBeVisible();
    fireEvent.click(process.querySelector('summary')!);
    expect(process).toHaveAttribute('open');
    expect(within(live()).getByText('运行中')).toBeVisible();
    for (const state of ['writing', 'accepted'] as const) {
      rerender(<Transcript feed={withTurnState(state)} scope="main" instances={feedInstances} workers={[feedWorker]}/>);
      expect(within(live()).queryByText('正在运行')).not.toBeInTheDocument(); expect(within(live()).queryByText('运行中')).not.toBeInTheDocument();
      expect(within(live()).getByText(state === 'writing' ? '正在投递原生输入' : '已送达，等待原生开始')).toBeVisible(); expect(within(live()).getByText('已发出，等待原生结果')).toBeVisible();
    }
    rerender(<Transcript feed={withTurnState('completed')} scope="main" instances={feedInstances} workers={[feedWorker]}/>);
    expect(within(live()).queryByText('正在运行')).not.toBeInTheDocument();
    expect(within(live()).queryByText('运行中')).not.toBeInTheDocument();
    expect(live().querySelector('.turn-status')).toHaveAttribute('aria-label', '已完成');
  });
  it('shows a streaming cursor only on the running turn’s trailing prose', () => {
    const trailing = applyFeed(main, feedResponse({ rev: '2001', messages: [{ ...streamingText, sequence: '1105', rev: '2001' }] }));
    const { container, rerender } = view({ feed: trailing });
    expect(container.querySelectorAll('.assistant-text.streaming')).toHaveLength(1);
    expect(container.querySelector('.assistant-text.streaming')).toHaveTextContent('正在检查差异');
    rerender(<Transcript feed={applyFeed(trailing, feedResponse({ rev: '2002', turns: [{ ...runningTurn, rev: '2002', state: 'completed' }] }))} scope="main" instances={feedInstances}/>);
    expect(container.querySelector('.assistant-text.streaming')).toBeNull();
  });
  it('announces only the latest turn’s state politely', () => {
    const { container } = view();
    const regions = container.querySelectorAll('[aria-live]');
    expect(regions).toHaveLength(1); expect(regions[0]).toHaveAttribute('aria-live', 'polite'); expect(regions[0]).toHaveTextContent('正在运行');
  });
  it('keeps an expanded row open across polling updates', () => {
    const { rerender } = view();
    const live = screen.getAllByRole('region', { name: '分析实例的轮次' })[1];
    fireEvent.click(live.querySelector('details.turn-process > summary')!);
    const button = screen.getByRole('button', { name: /运行\s*cargo build -p prismlab-web/ });
    fireEvent.click(button); expect(button).toHaveAttribute('aria-expanded', 'true');
    const grown = applyFeed(main, feedResponse({ rev: '2003', activities: [{ ...liveCommand, rev: '2003', output_preview: { text: 'Compiling prismlab-web v0.1.0\n    Finished', total_bytes: 40, truncated: false } }] }));
    rerender(<Transcript feed={grown} scope="main" instances={feedInstances} workers={[feedWorker]}/>);
    expect(screen.getByRole('button', { name: /运行\s*cargo build -p prismlab-web/ })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getAllByLabelText('工具输出').some(element => element.textContent!.includes('Finished'))).toBe(true);
  });
  it('keeps running details attached to their own turn across feed and instance updates', () => {
    const { rerender } = render(<InspectableTranscript feed={main}/>);
    const [finished, running] = screen.getAllByRole('region', { name: '分析实例的轮次' });
    const toggle = within(finished).getByRole('button', { name: '本轮详情' }); toggle.focus(); fireEvent.click(toggle);
    const card = () => screen.getByRole('complementary', { name: '本轮详情' });
    expect(within(card()).getByTitle('该轮模型未记录')).toHaveTextContent('未记录');
    expect(within(card()).getByText('12,000 入 / 900 出')).toBeVisible();
    expect(within(card()).getByText('本轮合计 · 不含缓存读取')).toHaveAttribute('title', expect.stringMatching(/本轮合计 · 输入 12,000/));
    expect(within(running).getByRole('button', { name: '本轮详情' })).toHaveAttribute('aria-expanded', 'false');
    rerender(<InspectableTranscript feed={withTurnState('completed')} instances={feedInstances.map(instance => ({ ...instance, model: 'vendor/current-model', reasoning_effort: 'ultra' }))}/>);
    expect(toggle).toHaveFocus(); expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(within(card()).getByTitle('该轮模型未记录')).toHaveTextContent('未记录');
    expect(within(card()).getByTitle('思考深度未记录')).toHaveTextContent('未记录');
    expect(finished).not.toHaveTextContent('current-model'); expect(finished).not.toHaveTextContent('ultra');
    expect(card()).not.toHaveTextContent('current-model'); expect(card()).not.toHaveTextContent('ultra');
    expect(within(running).getByRole('button', { name: '本轮详情' })).toHaveAttribute('aria-expanded', 'false');
  });
  it('exposes stable record anchors for history reading, including prose and grouped tool children', () => {
    const { container, rerender } = view();
    const prose = container.querySelector('.assistant-text')!; const key = prose.getAttribute('data-transcript-anchor');
    expect(key).toMatch(/^message:/);
    const process = container.querySelector('details.turn-process')!;
    expect(process).toHaveAttribute('open');
    expect(process.querySelectorAll('.activity-sequence [data-transcript-anchor]').length).toBe(5);
    const anchors = [...container.querySelectorAll('[data-transcript-anchor]')].map(element => element.getAttribute('data-transcript-anchor'));
    expect(new Set(anchors).size).toBe(anchors.length);
    rerender(<Transcript feed={withTurnState('completed')} scope="main" instances={feedInstances} workers={[feedWorker]}/>);
    expect(container.querySelector('.assistant-text')).toHaveAttribute('data-transcript-anchor', key);
  });
  it('anchors the same prose body before and after its owning turn is loaded', () => {
    const orphaned = applyFeed(emptyFeed, feedResponse({ rev: '2000', messages: [streamingText] }));
    const { container, rerender } = view({ feed: orphaned });
    const before = container.querySelector('[data-transcript-anchor]')!;
    expect(before).toHaveClass('message-content'); expect(before).not.toHaveTextContent('分析实例');
    const key = before.getAttribute('data-transcript-anchor');
    rerender(<Transcript feed={applyFeed(orphaned, feedResponse({ rev: '2001', turns: [runningTurn] }))} scope="main" instances={feedInstances}/>);
    const after = [...container.querySelectorAll('[data-transcript-anchor]')].find(element => element.getAttribute('data-transcript-anchor') === key)!;
    expect(after).toHaveClass('assistant-text', 'message-content'); expect(after).not.toHaveTextContent('分析实例');
  });
  it('keeps summary prose and decision anchors when a detached report gains its native turn', () => {
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '2000' }));
    const { container, rerender } = view({ feed, reports: [summaryOnlyReport] });
    const before = [...container.querySelectorAll('[data-transcript-anchor]')].map(element => element.getAttribute('data-transcript-anchor'));
    expect(before).toEqual([`summary:${summaryOnlyReport.turn_id}`, `summary-details:${summaryOnlyReport.turn_id}`]);
    rerender(<Transcript feed={applyFeed(feed, feedResponse({ rev: '2001', turns: [turnView({ id: summaryOnlyReport.turn_id, summary_only: true })] }))} scope="main" instances={feedInstances} reports={[summaryOnlyReport]}/>);
    const after = [...container.querySelectorAll('[data-transcript-anchor]')].map(element => element.getAttribute('data-transcript-anchor'));
    expect(after).toEqual([`turn:${summaryOnlyReport.turn_id}`, ...before]);
  });
  it('renders the executor Run as one compact card that opens the run view', () => {
    const openRun = vi.fn();
    view({ feed: applyFeed(main, runFeed), onOpenRun: openRun, describeWorker: () => ({ label: '执行中', tone: 'teal' }) });
    expect(screen.queryByRole('region', { name: '审查实例的轮次' })).not.toBeInTheDocument();
    expect(screen.queryByText('开始复核检索实验。')).not.toBeInTheDocument(); expect(screen.queryByText('执行者已开始运行（修订 1）')).not.toBeInTheDocument();
    const card = screen.getByRole('article', { name: '执行者运行：复核检索实验的失败用例' });
    expect(within(card).getByText('执行中')).toHaveClass('status-badge', 'teal');
    expect(within(card).getByText('pytest tests/test_retrieval.py -k recall')).toBeVisible();
    fireEvent.click(within(card).getByRole('button', { name: '查看运行过程：复核检索实验的失败用例' })); expect(openRun).toHaveBeenCalledWith('task-one', 'run-one');
  });
  it('defaults routed records to TaskLine/MessageView and offers "代答" only for an open question', () => {
    const question = feedMessage({ id: 'question-one', sequence: '5', rev: '5', author: 'executor', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', kind: 'question', text: '{}', display_text: '采用哪个数据集？', turn_id: null });
    const answered = { ...question, id: 'question-two', sequence: '6', rev: '6', display_text: '是否保留旧结果？' };
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '6', messages: [question, answered] }));
    const openQuestion = vi.fn(); const openTask = vi.fn();
    view({ feed, onOpenQuestion: openQuestion, onOpenTask: openTask, questions: [{ id: 'question-one', task_id: 'task-one', question: '采用哪个数据集？', answer: null }, { id: 'question-two', task_id: 'task-one', question: '是否保留旧结果？', answer: '保留' }] });
    const buttons = screen.getAllByRole('button', { name: '代答' }); expect(buttons).toHaveLength(1);
    fireEvent.click(buttons[0]); expect(openQuestion).toHaveBeenCalledWith('question-one');
    fireEvent.click(screen.getByRole('button', { name: '审查实例的提问：采用哪个数据集？' })); expect(openTask).toHaveBeenCalledWith('task-one', 'run-one');
  });
  it('uses an injected message renderer and shows the empty slot when nothing is loaded', () => {
    const render = vi.fn(() => <p>自定义记录</p>);
    const { unmount } = view({ feed: applyFeed(emptyFeed, feedResponse({ messages: [feedMessage({ turn_id: null })] })), renderMessage: render });
    expect(screen.getByText('自定义记录')).toBeVisible(); expect(render).toHaveBeenCalledTimes(1); unmount();
    view({ feed: emptyFeed, empty: <p>还没有对话</p> }); expect(screen.getByText('还没有对话')).toBeVisible();
  });
  it('hides legacy Lab recovery noise messages and falls back to empty when nothing else remains', () => {
    const noiseTop = feedMessage({
      id: 'legacy-noise-top',
      sequence: '10',
      rev: '10',
      author: 'lab',
      kind: 'status',
      text: '原生恢复进程在投递新输入前退出。',
      turn_id: null,
    });
    const noiseTurn = feedMessage({
      id: 'legacy-noise-turn',
      sequence: '1200',
      rev: '1200',
      author: 'lab',
      kind: 'status',
      text: 'Lab 重开时，本次恢复尚未确认就绪，新输入没有投递；',
      turn_id: runningTurn.id,
    });
    const onlyNoise = applyFeed(emptyFeed, feedResponse({ rev: '10', messages: [noiseTop] }));
    const { rerender, container } = view({ feed: onlyNoise, empty: <p>已清空噪点</p> });
    expect(screen.getByText('已清空噪点')).toBeVisible();
    expect(screen.queryByText(/原生恢复进程/)).not.toBeInTheDocument();

    const mixed = applyFeed(main, feedResponse({ rev: '1200', messages: [noiseTop, noiseTurn] }));
    rerender(<Transcript feed={mixed} scope="main" instances={feedInstances} workers={[feedWorker]}/>);
    expect(screen.queryByText(/原生恢复进程/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Lab 重开时，本次恢复尚未确认就绪/)).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders mid-conversation model and coordinator switch notices as hairline dividers', () => {
    const modelSwitch = feedMessage({
      id: 'msg-1-model-switch',
      sequence: '20',
      rev: '20',
      author: 'lab',
      kind: 'status',
      text: '已将模型切换为 gpt-5.4',
      turn_id: null,
    });
    const coordSwitch = feedMessage({
      id: 'msg-2-coordinator-switch',
      sequence: '21',
      rev: '21',
      author: 'lab',
      kind: 'status',
      instance_id: 'codex-one',
      text: '已将主控切换为 分析实例',
      turn_id: null,
    });
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '21', messages: [modelSwitch, coordSwitch] }));
    const { container } = view({ feed });
    expect(container.querySelectorAll('.model-switch-divider')).toHaveLength(2);
    expect(container.querySelector('.chat-event')).toBeNull();
    expect(screen.getByText('已将模型切换为 gpt-5.4')).toBeVisible();
    expect(screen.getByText('已将主控切换为 分析实例')).toBeVisible();
  });

  it('keeps terminal turn status quiet without dumping raw usage text when details inspection is not wired', () => {
    const noUsage = turnView({ id: 'turn-no-usage', rev: '30', order: '30', state: 'completed', usage: null });
    const withUsage = turnView({
      id: 'turn-with-usage',
      rev: '31',
      order: '31',
      state: 'completed',
      usage: { source: 'upstream', scope: 'turn_total', input_includes_cache: false, input_tokens: 4200, output_tokens: 300, cost_usd: null },
    });
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '31', turns: [noUsage, withUsage] }));
    view({ feed });
    const [first, second] = screen.getAllByRole('region', { name: '分析实例的轮次' });
    expect(within(first).queryByText('用量未知')).not.toBeInTheDocument();
    expect(within(first).queryByRole('button', { name: '用量' })).not.toBeInTheDocument();
    expect(within(second).queryByText(/输入 4,200/)).not.toBeInTheDocument();
    const toggle = within(second).getByRole('button', { name: '用量' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(within(second).getByText(/输入 4,200/)).toBeVisible();
  });

  it('shows an activity whose turn is outside the window as a standalone row without claiming it runs', () => {
    view({ feed: applyFeed(emptyFeed, feedResponse({ activities: [activity({ id: 'orphan', turn_id: 'missing', status: 'started', kind: 'command', summary: 'make' })] })) });
    expect(screen.getByRole('button', { name: /运行\s*make/ })).toBeVisible(); expect(screen.getByText('已发出，等待原生结果')).toBeVisible();
  });
});

describe('transcript (run scope)', () => {
  const both: FeedResponse = { ...runFeed, rev: '3000', messages: [...mainFeed.messages, ...runFeed.messages], activities: [...mainFeed.activities, ...runFeed.activities], turns: [...mainFeed.turns, ...runFeed.turns], runs: [runActivity] };
  it('shows only that Task/Run: executor prose, plan, tool rows and Lab status, no Run card', () => {
    const { container } = view({ feed: applyFeed(emptyFeed, both), scope: { task: 'task-one', run: 'run-one' } });
    expect(container.querySelector('.transcript')).toHaveAttribute('data-scope', 'run');
    const turn = screen.getByRole('region', { name: '审查实例的轮次' });
    expect(turn.querySelector('header strong')).toHaveAttribute('title', '执行者 · Claude Code'); expect(within(turn).getByText('r1')).toBeVisible();
    expect(within(turn).getByText('开始复核检索实验。')).toBeVisible();
    const process = turn.querySelector('details.turn-process')!;
    expect(process).not.toHaveAttribute('open');
    expect(within(turn).getByText('正在运行')).toBeVisible(); expect(within(process.querySelector('summary')!).getByText(/运行中/)).toBeVisible();
    fireEvent.click(process.querySelector('summary')!);
    expect(within(turn).getByRole('button', { name: /更新计划\s*1\/3 项完成/ })).toBeVisible();
    expect(within(turn).getByText('运行中')).toBeVisible();
    expect(screen.getByText('执行者已开始运行（修订 1）')).toBeVisible();
    expect(screen.queryByRole('region', { name: '分析实例的轮次' })).not.toBeInTheDocument();
    expect(screen.queryByText('请检查 web 测试为什么失败，并安排一个协作助手复核检索实验。')).not.toBeInTheDocument();
    expect(container.querySelector('.run-reference')).toBeNull();
  });
  it('ignores coordinator summary reports in a run view', () => {
    const renderSummary = vi.fn(() => <p>正式汇总</p>);
    view({ feed: applyFeed(emptyFeed, runFeed), scope: { task: 'task-one', run: 'run-one' }, reports: [summaryOnlyReport], renderSummary });
    expect(renderSummary).not.toHaveBeenCalled(); expect(screen.queryByText('正式汇总')).not.toBeInTheDocument();
  });
  it('treats the executor turn exactly like a coordinator turn for "运行中"', () => {
    const accepted = applyFeed(emptyFeed, { ...runFeed, turns: [{ ...executorTurn, state: 'accepted' }] });
    view({ feed: accepted, scope: { task: 'task-one', run: 'run-one' } });
    expect(screen.queryByText('运行中')).not.toBeInTheDocument(); expect(screen.getByText('已送达，等待原生开始')).toBeVisible();
  });
  it('accepts a fresh scope object on every render without regrouping differently', () => {
    const feed = applyFeed(emptyFeed, runFeed);
    const { rerender, container } = view({ feed, scope: { task: 'task-one', run: 'run-one' } });
    const before = container.innerHTML;
    rerender(<Transcript feed={feed} scope={{ task: 'task-one', run: 'run-one' }} instances={feedInstances}/>);
    expect(container.innerHTML).toBe(before);
    rerender(<Transcript feed={applyFeed(emptyFeed, feedResponse({ turns: [turnView({ id: 'other', role: 'executor', task_id: 'task-one', run_id: 'run-two' })] }))} scope={{ task: 'task-one', run: 'run-one' }} instances={feedInstances}/>);
    expect(container.querySelector('.transcript')).toBeNull();
  });
});
