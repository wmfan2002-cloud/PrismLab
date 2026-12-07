import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { feedInstances, feedMessage, feedResponse } from '../../test/feedFixtures';
import type { QuestionRecord } from '../types';
import { applyFeed, emptyFeed } from '../feed/feedStore';
import Transcript from './Transcript';

const answer = '保留旧结果，用 held-out 数据集复核。\n不要覆盖 results.csv。';
const verbatim = { normalizer: (text: string) => text };
const question: QuestionRecord = {
  id: 'question-opaque-id', task_id: 'task-one', run_id: 'run-one', instance_id: 'claude-one', revision: 2,
  question: '是否保留旧结果？', dependent_work: '对照评估', answer, answered_by: 'user',
  answers: [{ command_id: 'answer-command', text: answer, answered_by: 'user', answered_at_ms: 1792500000000, effective: true }],
};
// Identity and metadata emitted by answer_question and answer_native_question; prose is not an identity source.
const reply = feedMessage({ id: 'answer-command', author: 'user', instance_id: null, task_id: 'task-one', run_id: 'run-one', turn_id: null, text: `问题答复：${answer}`, recipient: 'claude-one', delivery: 'queued', delivery_applicable: true });
const sync = feedMessage({ ...reply, id: 'answer-command-coordinator', sequence: '2', rev: '2', recipient: 'codex-one', text: `用户已代答问题 ${question.id}，这是生效答案；执行者答复单独投递。\n问题：${question.question}\n答复：${answer}` });

describe('question answers in the shared transcript', () => {
  it('shows the original answer once and folds its separate coordinator delivery into an accurate receipt', () => {
    const open = vi.fn(); const feed = applyFeed(emptyFeed, feedResponse({ messages: [reply, sync] }));
    render(<Transcript feed={feed} scope="main" instances={feedInstances} questionHistory={[question]} onOpenQuestion={open}/>);
    expect(screen.getByText(answer, verbatim)).toBeVisible();
    const receipt = screen.getByRole('group', { name: '答复同步记录' });
    expect(within(receipt).getByText('已保存 · 待投递')).toBeVisible();
    expect(within(receipt).getByText('发往 分析实例')).toBeVisible();
    expect(screen.queryByText(sync.text)).not.toBeInTheDocument();
    expect(screen.queryByText(question.id)).not.toBeInTheDocument();
    fireEvent.click(within(receipt).getByText('答复同步'));
    expect(within(receipt).getByText(answer, verbatim)).toBeVisible();
    fireEvent.click(within(receipt).getByRole('button', { name: '查看问题与答复' }));
    expect(open).toHaveBeenCalledWith(question.id);
    expect(sync.text).toContain(question.id);
  });
  it('updates delivery independently and retains the expanded receipt during polling', () => {
    const feed = (delivery: typeof sync.delivery) => applyFeed(emptyFeed, feedResponse({ messages: [{ ...sync, delivery }] }));
    const { rerender } = render(<Transcript feed={feed('queued')} scope="main" instances={feedInstances} questionHistory={[question]}/>);
    fireEvent.click(screen.getByText('答复同步'));
    rerender(<Transcript feed={feed('reconcile')} scope="main" instances={feedInstances} questionHistory={[question]}/>);
    expect(screen.getByText('投递待核对')).toBeVisible(); expect(screen.getByText(answer, verbatim)).toBeVisible();
    expect(screen.queryByText('已送达')).not.toBeInTheDocument();
  });
  it('leaves unlinked user text intact and never reads an ID out of prose', () => {
    const unrelated = { ...sync, id: 'ordinary-command' };
    render(<Transcript feed={applyFeed(emptyFeed, feedResponse({ messages: [unrelated] }))} scope="main" instances={feedInstances} questionHistory={[question]}/>);
    expect(screen.getByText(unrelated.text, verbatim)).toBeVisible();
    expect(screen.queryByText('答复同步')).not.toBeInTheDocument();
  });
  it('reveals the exact source on demand and opens the original Task/Run, not an ID in the answer', () => {
    const open = vi.fn(); render(<Transcript feed={applyFeed(emptyFeed, feedResponse({ messages: [reply] }))} scope="main" instances={feedInstances} questionHistory={[question]} onOpenTask={open}/>);
    fireEvent.click(screen.getByRole('button', { name: '查看相关任务' })); expect(open).toHaveBeenCalledWith('task-one', 'run-one');
    expect(screen.queryByText(question.id)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '原始记录' }));
    expect(screen.getByText(question.id)).toBeVisible(); expect(screen.getByText(reply.text, verbatim)).toBeVisible();
    expect(screen.getByRole('button', { name: '复制原始记录' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '原始记录' })); expect(screen.queryByText(question.id)).not.toBeInTheDocument();
  });
  it('does not manufacture delivery for a native cancellation audit', () => {
    const native = { ...question, answer: '', answers: [{ ...question.answers[0], text: '' }], native: { input: { kind: 'input' as const, placeholder: null }, response_delivery: 'queued' as const, cancelled: true } };
    render(<Transcript feed={applyFeed(emptyFeed, feedResponse({ messages: [{ ...reply, recipient: null, delivery_applicable: false }] }))} scope={{ task: 'task-one', run: 'run-one' }} instances={feedInstances} questionHistory={[native]}/>);
    expect(screen.getByText('已选择不回答并继续。')).toBeVisible(); expect(screen.queryByText('对应轮次已结束')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '复制答复' })).not.toBeInTheDocument();
  });
  it('labels a late coordinator answer as ineffective and keeps an empty native answer distinct from cancellation', () => {
    const late = { ...question.answers[0], command_id: 'late', text: '采用另一个数据集。', answered_by: 'coordinator:codex-one', effective: false };
    const record = { ...reply, id: 'late', author: 'coordinator' as const, instance_id: 'codex-one', kind: 'status' as const, recipient: null, delivery_applicable: false };
    const { rerender } = render(<Transcript feed={applyFeed(emptyFeed, feedResponse({ messages: [record] }))} scope="main" instances={[]} questionHistory={[{ ...question, answers: [late] }]}/>);
    expect(screen.getByRole('article', { name: '主控的答复' })).toBeVisible(); expect(screen.getByText('答复未生效')).toBeVisible(); expect(screen.getByText(late.text)).toBeVisible();
    rerender(<Transcript feed={applyFeed(emptyFeed, feedResponse({ messages: [{ ...reply, recipient: null, delivery_applicable: false }] }))} scope="main" instances={feedInstances} questionHistory={[{ ...question, answers: [{ ...question.answers[0], text: '' }], native: { input: { kind: 'input', placeholder: null }, response_delivery: 'saved', cancelled: false } }]}/>);
    expect(screen.getByText('（空答复）')).toBeVisible(); expect(screen.queryByText('已选择不回答并继续。')).not.toBeInTheDocument();
  });
  it('keeps raw text until answer history arrives and gives an unknown receiver a readable role fallback', () => {
    const feed = applyFeed(emptyFeed, feedResponse({ messages: [sync] }));
    const { rerender } = render(<Transcript feed={feed} scope="main" instances={[]}/>);
    expect(screen.getByText(sync.text, verbatim)).toBeVisible();
    rerender(<Transcript feed={feed} scope="main" instances={[]} questionHistory={[question]}/>);
    expect(screen.getByText('发往主控')).toBeVisible(); expect(screen.queryByText(sync.text, verbatim)).not.toBeInTheDocument();
  });
});
