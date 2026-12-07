import { describe, expect, it } from 'vitest';
import { feedMessage } from '../test/feedFixtures';
import type { Message, QuestionRecord } from './types';
import { questionMessage, questionMessageIndex } from './questionMessages';

const answer = { command_id: 'answer-1', text: '保留原文，包括问题 ID 和 Markdown。', answered_by: 'user', answered_at_ms: 1, effective: true };
const question: QuestionRecord = { id: 'q-1', task_id: 't-1', run_id: 'r-1', instance_id: 'worker', revision: 1, dependent_work: null, question: '保留吗？', answer: answer.text, answered_by: 'user', answers: [answer] };
const message = feedMessage({ id: answer.command_id, author: 'user', instance_id: null, task_id: question.task_id, run_id: question.run_id, recipient: question.instance_id, delivery_applicable: true, turn_id: null });

describe('source-bound question message projection', () => {
  it('joins exact command identities, preserving question, answer and message objects', () => {
    const index = questionMessageIndex([question]); const source = questionMessage(message, index)!;
    expect(source).toEqual({ kind: 'answer', question, answer }); expect(source.question).toBe(question); expect(source.answer).toBe(answer);
    const sync = questionMessage({ ...message, id: `${answer.command_id}-coordinator`, recipient: 'original-coordinator' }, index);
    expect(sync?.kind).toBe('sync'); expect(sync?.answer.text).toBe(answer.text);
    expect(message.text).toBe('主控正文');
  });
  it.each<Partial<Message>>([
    { id: 'unrelated' }, { task_id: 'other-task' }, { run_id: 'other-run' }, { author: 'executor' },
    { instance_id: 'other' }, { kind: 'question' }, { recipient: 'other' }, { delivery_applicable: false },
  ])('does not reinterpret a mismatched record: %j', override => {
    expect(questionMessage({ ...message, ...override }, questionMessageIndex([question]))).toBeUndefined();
  });
  it('does not infer a synchronization from a suffix without an effective user answer and routed recipient', () => {
    const sync = { ...message, id: 'answer-1-coordinator', recipient: null, delivery_applicable: false };
    expect(questionMessage(sync, questionMessageIndex([question]))).toBeUndefined();
    expect(questionMessageIndex([{ ...question, answers: [] }]).size).toBe(0);
    expect(questionMessageIndex([{ ...question, task_id: null }]).has(sync.id)).toBe(false);
    expect(questionMessageIndex([{ ...question, answers: [{ ...answer, effective: false }] }]).has(sync.id)).toBe(false);
    expect(questionMessage(message, questionMessageIndex([{ ...question, answers: [{ ...answer, answered_by: 'unknown' }] }]))).toBeUndefined();
  });
  it('preserves coordinator authorship and a late answer without replacing the winning text', () => {
    const late = { ...answer, command_id: 'late', answered_by: 'coordinator:main', effective: false, text: '新答案' };
    const index = questionMessageIndex([{ ...question, answers: [answer, late] }]);
    const source = questionMessage({ ...message, id: 'late', author: 'coordinator', instance_id: 'main', kind: 'status', recipient: null, delivery_applicable: false }, index);
    expect(source?.answer).toBe(late); expect(source?.question.answer).toBe(answer.text); expect(index.has('late-coordinator')).toBe(false);
  });
  it('recognizes native answer audits with no text-delivery claim and handles same-title questions by exact identity', () => {
    const native = { input: { kind: 'input' as const, placeholder: null }, response_delivery: 'not_queued' as const, cancelled: false };
    const other = { ...question, id: 'q-2', task_id: 't-2', answers: [{ ...answer, command_id: 'answer-2' }] };
    const index = questionMessageIndex([{ ...question, native }, other]);
    expect(questionMessage({ ...message, recipient: null, delivery_applicable: false }, index)?.question.native).toBe(native);
    expect(questionMessage(message, index)).toBeUndefined();
    expect(questionMessage({ ...message, id: 'answer-2', task_id: 't-2' }, index)?.question.id).toBe('q-2');
  });
});
