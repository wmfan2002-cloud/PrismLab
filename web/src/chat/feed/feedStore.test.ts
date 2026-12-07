import { describe, expect, it } from 'vitest';
import { activity, executorLatest, executorTurn, feedMessage, feedResponse, legacyToolMessage, mainFeed, runActivity, runFeed, summaryOnlyReport, summaryTurn, turnView } from '../../test/feedFixtures';
import { summaryReport } from '../../test/summaryFixtures';
import { applyFeed, applyHistory, buildTranscript, compactFeedState, compareDecimal, emptyFeed, feedIsActive, groupTurnItems, latestTurn, MAX_SETTLED_ACTIVITY_OUTPUT_CHARS, runKey, scopeFeed, type TranscriptEntry, type TurnItem } from './feedStore';

const kinds = (entries: TranscriptEntry[]) => entries.map(entry => entry.kind === 'turn' ? `turn:${entry.turn.id}` : entry.kind === 'run' ? `run:${entry.run.run_id}` : `${entry.kind}:${entry.kind === 'summary' ? entry.report.turn_id : entry.kind === 'activity' ? entry.activity.id : entry.message.id}`);
const itemIds = (items: TurnItem[]) => items.map(item => `${item.kind}:${item.kind === 'activity' ? item.activity.id : item.message.id}`);

describe('feed reducer', () => {
  it('compares decimal counters numerically beyond the double range and treats malformed values as oldest', () => {
    expect(compareDecimal('9007199254740993', '9007199254740992')).toBe(1);
    expect(compareDecimal('10', '9')).toBe(1); expect(compareDecimal('7', '7')).toBe(0); expect(compareDecimal('not-a-number', '0')).toBe(-1);
  });
  it('upserts by id and accepts only a strictly higher rev, regardless of arrival order', () => {
    const newer = feedMessage({ id: 'm', rev: '5', text: '完整的回答' }); const older = feedMessage({ id: 'm', rev: '3', text: '完整' });
    const state = applyFeed(applyFeed(emptyFeed, feedResponse({ rev: '5', messages: [newer] })), feedResponse({ rev: '6', messages: [older] }));
    expect(state.messages.m.text).toBe('完整的回答'); expect(state.rev).toBe('6');
    const grown = applyFeed(state, feedResponse({ rev: '7', messages: [feedMessage({ id: 'm', rev: '7', text: '完整的回答，并补充一行' })] }));
    expect(grown.messages.m.text).toBe('完整的回答，并补充一行');
  });
  it('ignores duplicates and returns the same state object when nothing changes', () => {
    const response = feedResponse({ rev: '4', messages: [feedMessage()], activities: [activity()], turns: [turnView()], runs: [runActivity] });
    const once = applyFeed(emptyFeed, response); const twice = applyFeed(once, response);
    expect(twice).toBe(once); expect(applyFeed(once, feedResponse({ rev: '4' }))).toBe(once);
  });
  it('keeps a terminal activity when a stale started copy arrives later', () => {
    const done = activity({ id: 'a', rev: '10', status: 'completed' }); const stale = activity({ id: 'a', rev: '8', status: 'started' });
    const state = applyFeed(applyFeed(emptyFeed, feedResponse({ rev: '10', activities: [done] })), feedResponse({ rev: '11', activities: [stale] }));
    expect(state.activities.a.status).toBe('completed');
    const late = applyFeed(state, feedResponse({ rev: '12', activities: [activity({ id: 'a', rev: '12', status: 'failed' })] }));
    expect(late.activities.a.status).toBe('failed');
  });
  it('merges `more` pages and never moves the cursor backwards', () => {
    const first = applyFeed(emptyFeed, feedResponse({ rev: '100', more: true, messages: [feedMessage({ id: 'a', rev: '90' })] }));
    const second = applyFeed(first, feedResponse({ rev: '150', messages: [feedMessage({ id: 'b', rev: '140' })], turns: [turnView({ rev: '120' })] }));
    expect(Object.keys(second.messages)).toEqual(['a', 'b']); expect(second.turns['turn-c1']).toBeDefined(); expect(second.rev).toBe('150');
    expect(applyFeed(second, feedResponse({ rev: '120' })).rev).toBe('150');
  });
  it('orders RunActivity copies by the response rev because the record has none', () => {
    const live = applyFeed(emptyFeed, feedResponse({ rev: '20', runs: [runActivity] }));
    expect(live.runs[runKey('task-one', 'run-one')]).toMatchObject({ turn_state: 'running', seen_rev: '20' });
    const ended = applyFeed(live, feedResponse({ rev: '30', runs: [{ ...runActivity, turn_state: 'completed' }] }));
    expect(ended.runs[runKey('task-one', 'run-one')].turn_state).toBe('completed');
    expect(applyFeed(ended, feedResponse({ rev: '25', runs: [runActivity] })).runs[runKey('task-one', 'run-one')].turn_state).toBe('completed');
  });
  it('detects active turns (writing/accepted/running, including executor runs) for the fast cadence', () => {
    expect(feedIsActive(emptyFeed)).toBe(false);
    for (const state of ['writing', 'accepted', 'running'] as const) expect(feedIsActive(applyFeed(emptyFeed, feedResponse({ turns: [turnView({ state })] })))).toBe(true);
    for (const state of ['planned', 'completed', 'failed', 'reconcile'] as const) expect(feedIsActive(applyFeed(emptyFeed, feedResponse({ turns: [turnView({ state })] })))).toBe(false);
    expect(feedIsActive(applyFeed(emptyFeed, feedResponse({ runs: [runActivity] })))).toBe(true);
  });
  it('finds the latest turn by first-observed order with an optional filter', () => {
    const state = applyFeed(emptyFeed, mainFeed);
    expect(latestTurn(state)?.id).toBe('turn-c2'); expect(latestTurn(state, turn => turn.state === 'completed' && !turn.summary_only)?.id).toBe('turn-c1');
    expect(latestTurn(emptyFeed)).toBeNull();
  });
  it('defers settled-activity compaction when requested and compacts cleanly via compactFeedState', () => {
    const huge = 'x'.repeat(MAX_SETTLED_ACTIVITY_OUTPUT_CHARS + 500);
    const settled = activity({
      id: 'act:huge',
      rev: '10',
      order: '10',
      status: 'completed',
      output_preview: { text: huge, total_bytes: huge.length, truncated: false },
    });
    const deferred = applyFeed(
      emptyFeed,
      feedResponse({ rev: '10', turns: [turnView({ rev: '10', state: 'completed' })], activities: [settled] }),
      { deferCompaction: true },
    );
    expect(deferred.activities['act:huge'].output_preview?.text.length).toBe(huge.length);
    const compacted = compactFeedState(deferred);
    expect(compacted).not.toBe(deferred);
    expect(compacted.activities['act:huge'].output_preview?.truncated).toBe(true);
    expect(compacted.activities['act:huge'].output_preview?.text.length).toBe(MAX_SETTLED_ACTIVITY_OUTPUT_CHARS);
    expect(compactFeedState(compacted)).toBe(compacted);
  });
});

describe('history window (before / history_before)', () => {
  it('takes the history cursor only from the latest window, not from `since` pages', () => {
    const window = applyFeed(emptyFeed, feedResponse({ rev: '50', history_before: '1001', messages: [feedMessage({ id: 'a', rev: '50' })] }), { window: true });
    expect(window.history).toBe('1001'); expect(window.rev).toBe('50');
    const since = applyFeed(window, feedResponse({ rev: '51', history_before: null, messages: [feedMessage({ id: 'b', rev: '51' })] }));
    expect(since.history).toBe('1001'); expect(since.rev).toBe('51');
    expect(applyFeed(emptyFeed, feedResponse({ rev: '3' }), { window: true }).history).toBeNull();
    expect(applyFeed(emptyFeed, feedResponse({ rev: '3', history_before: undefined }), { window: true }).history).toBeNull();
  });
  it('merges an older page without moving the `since` cursor and advances the history cursor', () => {
    const window = applyFeed(emptyFeed, feedResponse({ rev: '50', history_before: '1001', messages: [feedMessage({ id: 'new', sequence: '1010', rev: '50' })] }), { window: true });
    const older = applyHistory(window, feedResponse({ rev: '90', history_before: '700', messages: [feedMessage({ id: 'old', sequence: '800', rev: '12' })], turns: [turnView({ id: 'turn-old', order: '790', rev: '13' })] }));
    expect(older.rev).toBe('50'); expect(older.history).toBe('700');
    expect(Object.keys(older.messages).sort()).toEqual(['new', 'old']); expect(older.turns['turn-old']).toBeDefined();
    const start = applyHistory(older, feedResponse({ rev: '91', history_before: null, messages: [feedMessage({ id: 'first', sequence: '10', rev: '2' })] }));
    expect(start.history).toBeNull(); expect(start.rev).toBe('50'); expect(start.messages.first).toBeDefined();
  });
  it('keeps the newer copy when a history page repeats a record and accepts a newer one from it', () => {
    const window = applyFeed(emptyFeed, feedResponse({ rev: '60', history_before: '500', messages: [feedMessage({ id: 'm', rev: '60', text: '最新' })], activities: [activity({ id: 'a', rev: '20', status: 'unresolved' })] }), { window: true });
    const page = applyHistory(window, feedResponse({ rev: '61', history_before: '400', messages: [feedMessage({ id: 'm', rev: '40', text: '旧副本' })], activities: [activity({ id: 'a', rev: '61', status: 'completed' })] }));
    expect(page.messages.m.text).toBe('最新'); expect(page.activities.a.status).toBe('completed'); expect(page.rev).toBe('60');
  });
  it('retains the existing history cursor for retry when a history page does not move back', () => {
    const window = applyFeed(emptyFeed, feedResponse({ rev: '5', history_before: '100' }), { window: true });
    expect(applyHistory(window, feedResponse({ rev: '5', history_before: '100' })).history).toBe('100');
    expect(applyHistory(window, feedResponse({ rev: '5', history_before: '120' })).history).toBe('100');
    const unchanged = applyHistory(applyFeed(emptyFeed, feedResponse({ rev: '5' }), { window: true }), feedResponse({ rev: '5' }));
    expect(unchanged.history).toBeNull();
  });
});

describe('transcript grouping', () => {
  it('nests a turn’s own prose and tool traces, keeps user input standalone, and anchors the Run card after its dispatch', () => {
    const entries = buildTranscript(applyFeed(emptyFeed, mainFeed), [summaryOnlyReport]);
    expect(kinds(entries)).toEqual(['legacy_tool:legacy-tool', 'message:user-1', 'turn:turn-c1', 'run:run-one', 'turn:turn-summary', 'message:user-2', 'turn:turn-c2']);
    const turn = entries[2] as Extract<TranscriptEntry, { kind: 'turn' }>;
    expect(itemIds(turn.items)).toEqual(['text:c1-text-1', 'activity:act:turn-c1:read-1', 'activity:act:turn-c1:read-2', 'activity:act:turn-c1:search-1', 'activity:act:turn-c1:cmd-fmt', 'activity:act:turn-c1:cmd-test', 'text:c1-text-2', 'activity:act:turn-c1:patch-1', 'activity:act:turn-c1:mcp-1', 'activity:act:turn-c1:lab-1', 'message:dispatch-1', 'activity:act:turn-c1:cmd-lint', 'text:c1-text-3']);
  });
  it('drops streamed text of a SummaryOnly turn and attaches its formal report', () => {
    const entries = buildTranscript(applyFeed(emptyFeed, mainFeed), [summaryOnlyReport]);
    const summary = entries.find(entry => entry.kind === 'turn' && entry.turn.id === 'turn-summary') as Extract<TranscriptEntry, { kind: 'turn' }>;
    expect(summary.items).toEqual([]); expect(summary.report).toBe(summaryOnlyReport);
    const withoutReport = buildTranscript(applyFeed(emptyFeed, mainFeed));
    expect((withoutReport.find(entry => entry.kind === 'turn' && entry.turn.id === 'turn-summary') as Extract<TranscriptEntry, { kind: 'turn' }>).items).toEqual([]);
  });
  it('places a report whose turn is outside the window at its first suppressed coordinator record', () => {
    const report = summaryReport({ turn_id: 'old-turn', sequence: '50', coordinator_id: 'codex-one' });
    const state = applyFeed(emptyFeed, feedResponse({ messages: [feedMessage({ id: 'u', sequence: '5', author: 'user', instance_id: null, turn_id: null }), feedMessage({ id: 'leak', sequence: '10', turn_id: 'old-turn' }), feedMessage({ id: 'later', sequence: '20', turn_id: null })] }));
    expect(kinds(buildTranscript(state, [report]))).toEqual(['message:u', 'summary:old-turn', 'message:later']);
    expect(kinds(buildTranscript(applyFeed(emptyFeed, feedResponse()), [report]))).toEqual(['summary:old-turn']);
  });
  it('shows legacy kind:"tool" records inside their own turn when known, otherwise standalone', () => {
    const inTurn = { ...legacyToolMessage, id: 'legacy-in-turn', turn_id: 'turn-c1', sequence: '1001' };
    const state = applyFeed(emptyFeed, feedResponse({ messages: [legacyToolMessage, inTurn], turns: [turnView({ order: '1000' })] }));
    const entries = buildTranscript(state);
    expect(kinds(entries)).toEqual(['legacy_tool:legacy-tool', 'turn:turn-c1']);
    expect(itemIds((entries[1] as Extract<TranscriptEntry, { kind: 'turn' }>).items)).toEqual(['legacy_tool:legacy-in-turn']);
  });
  it('keeps another author’s record outside a turn even when it carries that turn id', () => {
    const state = applyFeed(emptyFeed, feedResponse({ messages: [feedMessage({ id: 'other', author: 'coordinator', instance_id: 'claude-one', sequence: '5' })], turns: [turnView({ order: '2' })] }));
    expect(kinds(buildTranscript(state))).toEqual(['turn:turn-c1', 'message:other']);
  });
  it('keeps an activity whose turn is not loaded as a standalone row', () => {
    const state = applyFeed(emptyFeed, feedResponse({ activities: [activity({ id: 'orphan', turn_id: 'missing', order: '3' })], messages: [feedMessage({ id: 'm', turn_id: null, sequence: '4' })] }));
    expect(kinds(buildTranscript(state))).toEqual(['activity:orphan', 'message:m']);
  });
  it('appends an unanchored Run only while its turn is active', () => {
    const active = applyFeed(emptyFeed, feedResponse({ messages: [feedMessage({ id: 'm', turn_id: null })], runs: [runActivity, { ...runActivity, run_id: 'run-two', turn_state: 'completed' }] }));
    expect(kinds(buildTranscript(active))).toEqual(['message:m', 'run:run-one']);
  });
  it('groups adjacent read/search rows only, never an approval-waiting one', () => {
    const read = (id: string, overrides = {}) => ({ kind: 'activity' as const, activity: activity({ id, ...overrides }) });
    const text = { kind: 'text' as const, message: feedMessage() };
    const grouped = groupTurnItems([read('a'), read('b', { kind: 'search' }), text, read('c'), read('d', { status: 'awaiting_approval' }), read('e', { kind: 'command' })]);
    expect(grouped.map(item => item.kind === 'group' ? `group:${item.activities.map(entry => entry.id).join(',')}` : item.kind === 'activity' ? item.activity.id : item.kind)).toEqual(['group:a,b', 'text', 'c', 'd', 'e']);
  });
  it('guards each scope: main never shows executor turns or traces, a run view only its own records', () => {
    const mixed = applyFeed(applyFeed(emptyFeed, mainFeed), runFeed);
    const main = buildTranscript(scopeFeed(mixed, 'main'));
    expect(main.some(entry => entry.kind === 'turn' && entry.turn.id === executorTurn.id)).toBe(false);
    expect(main.some(entry => entry.kind === 'activity' && entry.activity.id === executorLatest.id)).toBe(false);
    const run = scopeFeed(applyFeed(emptyFeed, { ...runFeed, runs: [runActivity], messages: [...runFeed.messages, feedMessage({ id: 'other-run', task_id: 'task-one', run_id: 'run-two', turn_id: null })] }), { task: 'task-one', run: 'run-one' });
    expect(Object.keys(run.messages)).not.toContain('other-run'); expect(run.runs).toEqual({});
    const clean = applyFeed(emptyFeed, runFeed); expect(scopeFeed(clean, { task: 'task-one', run: 'run-one' })).toBe(clean);
  });
  it('keeps routed executor records in main but drops an executor’s own native-turn lines and Run-bound Lab status', () => {
    const routed = feedMessage({ id: 'question', author: 'executor', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', kind: 'question', turn_id: null });
    const copy = feedMessage({ id: 'copy', author: 'executor', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', turn_id: null });
    const leaked = ['text', 'tool', 'status'].map(kind => feedMessage({ id: `leak-${kind}`, author: 'executor', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', kind: kind as 'text', turn_id: 'turn-e1' }));
    const runStatus = feedMessage({ id: 'run-status', author: 'lab', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', kind: 'status', turn_id: null });
    const labStatus = feedMessage({ id: 'lab-status', author: 'lab', instance_id: null, task_id: 'task-one', run_id: null, kind: 'status', turn_id: null });
    // A routed executor copy that picked up a turn id once delivered stays; Run-bound Lab feedback stays out even
    // though it was delivered to the coordinator.
    const delivered = feedMessage({ id: 'delivered-copy', author: 'executor', instance_id: 'claude-one', task_id: 'task-one', run_id: 'run-one', turn_id: 'turn-e1', recipient: 'main' });
    const feedback = feedMessage({ id: 'run-feedback', author: 'lab', instance_id: null, task_id: 'task-one', run_id: 'run-one', kind: 'status', turn_id: null, recipient: 'main' });
    const main = scopeFeed(applyFeed(emptyFeed, feedResponse({ messages: [routed, copy, runStatus, labStatus, delivered, feedback, ...leaked] })), 'main');
    expect(Object.keys(main.messages).sort()).toEqual(['copy', 'delivered-copy', 'lab-status', 'question']);
    const clean = applyFeed(emptyFeed, mainFeed); expect(scopeFeed(clean, 'main')).toBe(clean);
  });
  it('limits a run view to records of exactly that Task/Run, keeping task-level messages of the task', () => {
    const state = applyFeed(applyFeed(emptyFeed, mainFeed), { ...runFeed, rev: '3000', messages: [...runFeed.messages, feedMessage({ id: 'task-level', task_id: 'task-one', run_id: null, turn_id: null }), feedMessage({ id: 'other-task', task_id: 'task-two', run_id: null, turn_id: null })] });
    const run = scopeFeed(state, { task: 'task-one', run: 'run-one' });
    expect(Object.keys(run.turns)).toEqual(['turn-e1']); expect(Object.values(run.activities).every(item => item.run_id === 'run-one')).toBe(true);
    // The dispatch projection is bound to this Run, so it stays; the coordinator's own turn and prose do not.
    expect(Object.keys(run.messages).sort()).toEqual(['dispatch-1', 'e1-text-1', 'run-started', 'task-level']);
  });
  it('drops reasoning of a SummaryOnly turn but keeps it in a normal turn', () => {
    const reasoning = (id: string, turn_id: string) => activity({ id, turn_id, kind: 'reasoning', order: '1060' });
    const state = applyFeed(emptyFeed, feedResponse({ turns: [summaryTurn, turnView({ id: 'turn-x', order: '1070' })], activities: [reasoning('hidden', 'turn-summary'), reasoning('shown', 'turn-x'), activity({ id: 'trace', turn_id: 'turn-summary', order: '1061' })] }));
    const turns = buildTranscript(state).filter((entry): entry is Extract<TranscriptEntry, { kind: 'turn' }> => entry.kind === 'turn');
    expect(itemIds(turns[0].items)).toEqual(['activity:trace']); expect(itemIds(turns[1].items)).toEqual(['activity:shown']);
    const reported = buildTranscript(applyFeed(emptyFeed, feedResponse({ turns: [turnView({ id: 'turn-x' })], activities: [reasoning('r', 'turn-x')] })), [summaryReport({ turn_id: 'turn-x' })]);
    expect((reported[0] as Extract<TranscriptEntry, { kind: 'turn' }>).items).toEqual([]);
  });
});
