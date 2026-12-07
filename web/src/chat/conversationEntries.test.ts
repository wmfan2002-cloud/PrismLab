import { describe, expect, it } from 'vitest';
import { conversationEntries } from './conversationEntries';
import type { Message, SummaryReport } from './types';

const message = (id: string, sequence: string, overrides: Partial<Message> = {}): Message => ({ id, sequence, author: 'coordinator', instance_id: 'main', task_id: null, run_id: null, kind: 'text', text: '{}', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: 'turn-one', ...overrides });
const report = (overrides: Partial<SummaryReport> = {}): SummaryReport => ({ turn_id: 'turn-one', sequence: '1', coordinator_id: 'main', status: 'applied', summary: '已核对本轮材料。', detail: null, decisions: [], ...overrides });

describe('summary-aware conversation timeline', () => {
  it('leaves ordinary and Automatic messages intact when no reports are present', () => {
    const messages = [message('one', '1'), message('two', '2', { text: '{"protocol":"prismlab.summary.v1"}' })];
    expect(conversationEntries(messages)).toEqual(messages.map(item => ({ kind: 'message', message: item })));
  });
  it('replaces only the exact coordinator turn projections with one authoritative report at the earliest projection', () => {
    const messages = [message('later', '12'), message('earlier', '10', { kind: 'status' }), message('input', '2', { author: 'user', instance_id: null }), message('diagnostic', '11', { author: 'lab', kind: 'status' })];
    const summary = report();
    expect(conversationEntries(messages, [summary])).toEqual([
      { kind: 'message', message: messages[2] }, { kind: 'summary', report: summary }, { kind: 'message', message: messages[3] },
    ]);
  });
  it('does not hide other instances, other turns, or independently observed tool records', () => {
    const messages = [message('other-instance', '2', { instance_id: 'former-main' }), message('other-turn', '3', { turn_id: 'other-turn' }), message('tool', '4', { kind: 'tool' }), message('no-turn', '5', { turn_id: null }), message('executor', '6', { author: 'executor' })];
    const summary = report();
    expect(conversationEntries(messages, [summary])).toEqual([{ kind: 'summary', report: summary }, ...messages.map(item => ({ kind: 'message', message: item }))]);
  });
  it('inserts reports without messages after their trigger and keeps each turn separate', () => {
    const messages = [message('trigger', '9', { author: 'executor' }), message('between', '10', { turn_id: null })];
    const first = report({ sequence: '9', status: 'awaiting_result' }); const next = report({ turn_id: 'turn-two', sequence: '11', coordinator_id: 'former-main', status: 'failed' });
    expect(conversationEntries(messages, [first, next])).toEqual([{ kind: 'message', message: messages[0] }, { kind: 'summary', report: first }, { kind: 'message', message: messages[1] }, { kind: 'summary', report: next }]);
  });
  it('sorts global sequence numbers without losing integer precision and retains equal-sequence order', () => {
    const earlier = message('earlier', '9007199254740992', { turn_id: null }); const later = message('later', '9007199254740993', { turn_id: null });
    expect(conversationEntries([later, earlier])).toEqual([{ kind: 'message', message: earlier }, { kind: 'message', message: later }]);
    expect(conversationEntries([earlier, { ...later, sequence: earlier.sequence }])).toEqual([{ kind: 'message', message: earlier }, { kind: 'message', message: { ...later, sequence: earlier.sequence } }]);
  });
});
