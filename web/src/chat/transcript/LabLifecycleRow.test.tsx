import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { feedInstances, feedMessage, feedResponse, T0 } from '../../test/feedFixtures';
import { applyFeed, emptyFeed } from '../feed/feedStore';
import type { FeedMessage } from '../feed/types';
import { parseRoutineLabLifecycle } from './LabLifecycleRow';
import Transcript from './Transcript';

const TASK_ID = 'task-lifecycle';
const RUN_ID = 'run-lifecycle';

function factMessage(
  id: string,
  sequence: string,
  kind: unknown,
  displayText: string,
  overrides: Partial<FeedMessage> = {},
): FeedMessage {
  return feedMessage({
    id,
    sequence,
    rev: sequence,
    observed_at_ms: T0 + Number(sequence) * 1000,
    author: 'lab',
    instance_id: 'claude-one',
    task_id: TASK_ID,
    run_id: RUN_ID,
    kind: 'status',
    text: JSON.stringify({
      RecordFact: {
        run_id: RUN_ID,
        revision: 1,
        instance_id: 'claude-one',
        kind,
      },
    }),
    display_text: displayText,
    delivery: 'processed',
    delivery_applicable: true,
    recipient: 'codex-one',
    turn_id: null,
    ...overrides,
  });
}

describe('LabLifecycleRow and routine Lab RecordFact folding', () => {
  it('collapses routine RecordFact milestones into one strip with PrismLab mark, deduplicates repeated steps, expands details, and preserves all anchors', () => {
    const messages: FeedMessage[] = [
      factMessage('fact-delivery', '1', 'Delivery', '执行者已确认收到任务输入'),
      factMessage('fact-started', '2', 'Started', '执行者已开始运行（修订 1）'),
      factMessage('fact-adoption-1', '3', { Adoption: { authorization: 'grant-a' } }, '执行者已声明采用修订 1'),
      factMessage('fact-adoption-2', '4', { Adoption: { authorization: 'grant-b' } }, '执行者已声明采用修订 1'),
      factMessage('fact-submitted', '5', { Submitted: { id: 'sub-1', summary: '核查完成', artifacts: [], checks: [], remaining_work: [] } }, '执行者已正式提交：核查完成'),
      factMessage('fact-exited', '6', { Exited: 'Succeeded' }, '原生进程已退出：成功', { delivery: 'queued', observed_at_ms: null }),
    ];
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '6', messages }));
    const { container } = render(
      <Transcript feed={feed} scope={{ task: TASK_ID, run: RUN_ID }} instances={feedInstances} />,
    );

    const rows = container.querySelectorAll('.lab-lifecycle-row');
    expect(rows).toHaveLength(1);
    expect(container.querySelectorAll('.chat-event')).toHaveLength(0);
    expect(container.querySelector('.lab-lifecycle-row .prism.activity-icon-prism')).not.toBeNull();
    expect(screen.queryByText(/已保存 · 待投递/)).not.toBeInTheDocument();

    // All 6 underlying message IDs preserve their transcript anchor (including duplicate Adoption).
    const anchors = [...container.querySelectorAll('[data-transcript-anchor]')].map(el => el.getAttribute('data-transcript-anchor'));
    expect(anchors).toEqual([
      'message:fact-delivery',
      'message:fact-started',
      'message:fact-adoption-1',
      'message:fact-adoption-2',
      'message:fact-submitted',
      'message:fact-exited',
    ]);

    // Deduplicated short labels in the collapsed strip (5 unique milestones, not 6).
    const trigger = screen.getByRole('button', { name: /已送达.*已开始.*采用 r1.*已提交.*正常退出/ });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelectorAll('.lab-lifecycle-step')).toHaveLength(5);
    expect(within(trigger).getAllByText('采用 r1')).toHaveLength(1);
    expect(container.querySelector('.lab-lifecycle-panel')).toBeNull();

    // Expand to inspect full descriptions, actor labels, and observed timestamps (never fabricated when null).
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    const panel = container.querySelector('.lab-lifecycle-panel') as HTMLElement;
    expect(panel).not.toBeNull();
    expect(document.getElementById(trigger.getAttribute('aria-controls')!)).toBe(panel);
    const items = within(panel).getAllByRole('listitem');
    expect(items).toHaveLength(5);
    expect(within(panel).getByText('执行者已确认收到任务输入')).toBeVisible();
    expect(within(panel).getByText('执行者已开始运行（修订 1）')).toBeVisible();
    expect(within(panel).getAllByText('执行者已声明采用修订 1')).toHaveLength(1);
    expect(within(panel).getByText('执行者已正式提交：核查完成')).toBeVisible();
    expect(within(panel).getByText('原生进程已退出：成功')).toBeVisible();
    expect(within(panel).getAllByText('Lab · 审查实例')).toHaveLength(5);

    const expectedFirstTime = new Date(T0 + 1000).toLocaleTimeString('zh-CN', { hour12: false });
    expect(items[0].querySelector('time')).toHaveTextContent(expectedFirstTime);
    expect(items[4].querySelector('time')).toBeNull();

    // Strict CSP: zero inline styles.
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('folds even a standalone trailing routine Exited:Succeeded record into a sleek LabLifecycleRow', () => {
    const exited = factMessage('fact-exited-alone', '10', { Exited: 'Succeeded' }, '原生进程已退出：成功', { delivery: 'queued' });
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '10', messages: [exited] }));
    const { container } = render(
      <Transcript feed={feed} scope={{ task: TASK_ID, run: RUN_ID }} instances={feedInstances} />,
    );
    expect(container.querySelectorAll('.lab-lifecycle-row')).toHaveLength(1);
    expect(container.querySelectorAll('.chat-event')).toHaveLength(0);
    expect(screen.getByText('正常退出')).toBeVisible();
    expect(screen.queryByText(/已保存 · 待投递/)).not.toBeInTheDocument();
  });

  it('never folds failure/interrupted exits, observations, unknown RecordFact kinds, or failed/reconcile deliveries', () => {
    const messages: FeedMessage[] = [
      factMessage('fail-exit', '1', { Exited: 'Failed' }, '原生进程已退出：失败'),
      factMessage('int-exit', '2', { Exited: 'Interrupted' }, '原生进程已退出：中断'),
      factMessage('obs-fact', '3', { Observation: { category: 'stderr', detail: '警告详情' } }, '原生观察：stderr\n警告详情'),
      factMessage('future-fact', '4', 'UnknownFutureFact', '未来事件'),
      factMessage('delivery-failed', '5', 'Delivery', '执行者已确认收到任务输入', { delivery: 'failed' }),
      factMessage('delivery-reconcile', '6', 'Started', '执行者已开始运行（修订 1）', { delivery: 'reconcile' }),
    ];
    for (const msg of messages) {
      expect(parseRoutineLabLifecycle(msg)).toBeNull();
    }
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '6', messages }));
    const { container } = render(
      <Transcript feed={feed} scope={{ task: TASK_ID, run: RUN_ID }} instances={feedInstances} />,
    );
    expect(container.querySelectorAll('.lab-lifecycle-row')).toHaveLength(0);
    const events = container.querySelectorAll('.chat-event');
    expect(events).toHaveLength(6);
    for (const event of events) {
      expect(event.querySelector('.event-marker-prism .prism.activity-icon-prism')).not.toBeNull();
    }
    expect(screen.getByText('原生进程已退出：失败')).toBeVisible();
    expect(screen.getByText('原生进程已退出：中断')).toBeVisible();
    expect(screen.getByText(/原生观察：stderr/)).toBeVisible();
    expect(screen.getByText('未来事件')).toBeVisible();
    expect(screen.getByText('投递失败 · 发往 分析实例')).toBeVisible();
    expect(screen.getByText('投递待核对 · 发往 分析实例')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('enforces run_id and instance_id safety guards before recognizing a RecordFact', () => {
    const mismatchedRun = factMessage('bad-run', '1', 'Delivery', '执行者已确认收到任务输入', { run_id: 'other-run' });
    const mismatchedInstance = factMessage('bad-inst', '2', 'Delivery', '执行者已确认收到任务输入', { instance_id: 'codex-one' });
    const nonLabAuthor = factMessage('bad-author', '3', 'Delivery', '执行者已确认收到任务输入', { author: 'executor' });
    expect(parseRoutineLabLifecycle(mismatchedRun)).toBeNull();
    expect(parseRoutineLabLifecycle(mismatchedInstance)).toBeNull();
    expect(parseRoutineLabLifecycle(nonLabAuthor)).toBeNull();
  });
});
