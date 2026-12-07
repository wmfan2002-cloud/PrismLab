import { describe, expect, it } from 'vitest';
import { feedDiff } from '../../../test/feedFixtures';
import { parseUnifiedDiff, type DiffLine } from './DiffView';
import { covers, describeLocation, formatDiffNote, locate, MESSAGE_MAX_BYTES, noteable, parseDiffNote, utf8Bytes } from './diffNotes';

const lines = parseUnifiedDiff(feedDiff.text);
const base = { path: 'crates/prismlab-web/src/feed.rs', runId: 'run-one', activityId: 'act:turn-c1:patch-1' };

describe('diff-line note messages', () => {
  it('describes only the sides a selection touches and covers the same lines back', () => {
    expect(lines.map(noteable)).toEqual([false, false, false, true, true, true, true, true, false]);
    const mixed = locate(lines.slice(4, 7)); expect(mixed).toEqual({ newRange: [11, 12], oldRange: [11, 11] });
    expect(describeLocation(mixed)).toBe('新文件第 11–12 行 · 旧文件第 11 行（删除行）');
    expect(describeLocation(locate([lines[7]]))).toBe('新文件第 13 行'); expect(describeLocation(locate([lines[4]]))).toBe('旧文件第 11 行（删除行）');
    expect(lines.flatMap((line, index) => covers(mixed, line) ? [index] : [])).toEqual([4, 5, 6]);
  });
  it('formats a readable message with file, lines, Run, diff record and quoted code, and parses it back', () => {
    const text = formatDiffNote({ ...base, note: '  请保留上限 1000。\n第二行  ', selected: lines.slice(4, 7) });
    expect(text).toBe(['差异行意见：`crates/prismlab-web/src/feed.rs` 新文件第 11–12 行 · 旧文件第 11 行（删除行）', '',
      '关联运行 run-one · 差异记录 act:turn-c1:patch-1 · 意见消息，不改变任务要求', '', '```diff', '-    if limit > 1000 {',
      '+    if limit == 0 || limit > 500 {', '+        return Err(invalid_input("limit"));', '```', '', '意见：', '请保留上限 1000。\n第二行'].join('\n'));
    expect(parseDiffNote(text)).toEqual({ ...base, newRange: [11, 12], oldRange: [11, 11], note: '请保留上限 1000。\n第二行' });
  });
  it('keeps odd paths and fenced code intact', () => {
    const code: DiffLine = { kind: 'add', text: '```js', oldLine: null, newLine: 3 };
    const text = formatDiffNote({ ...base, path: 'docs/a`b.md', note: '示例围栏', selected: [code] });
    expect(text.split('\n')[4]).toBe('````diff'); expect(parseDiffNote(text)).toMatchObject({ path: 'docs/a`b.md', newRange: [3, 3], oldRange: null, note: '示例围栏' });
  });
  it('cuts long selections inside the message limit with a visible count', () => {
    const many = Array.from({ length: 400 }, (_, index): DiffLine => ({ kind: 'add', text: '长'.repeat(300), oldLine: null, newLine: index + 1 }));
    const text = formatDiffNote({ ...base, note: '意'.repeat(2000), selected: many });
    expect(utf8Bytes(text)).toBeLessThanOrEqual(MESSAGE_MAX_BYTES); expect(text).toMatch(/… 另有 \d+ 行未引用/); expect(text).toContain(`${'长'.repeat(240)}…`);
    expect(parseDiffNote(text)).toMatchObject({ newRange: [1, 400] });
  });
  it('reads nothing from other messages, including the coordinator copy', () => {
    const text = formatDiffNote({ ...base, note: '意见', selected: [lines[5]] }); const deleted = formatDiffNote({ ...base, note: '意见', selected: [lines[4]] });
    expect(parseDiffNote(deleted)).toMatchObject({ newRange: null, oldRange: [11, 11] });
    for (const other of ['普通补充信息', `用户给执行者的补充信息（不改变任务要求）\n原消息：user-worker-x\n接收运行：run-one\n${text}`, deleted.replace('（删除行）', ''), text.replace('新文件第 11 行', '旧文件第 11 行'), text.replace('\n意见：\n', '\n')])
      expect(parseDiffNote(other)).toBeNull();
  });
});
