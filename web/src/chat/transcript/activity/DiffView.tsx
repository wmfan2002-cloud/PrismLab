import { Fragment, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowDown, ArrowUp, Columns2, MessageSquarePlus, Rows2, UnfoldVertical } from 'lucide-react';
import { Button, IconButton, Modal } from '../../../ui';
import { diffNoteKey, EMPTY_DIFF_NOTE, type DiffNoteChannel } from './DiffNoteContext';
import { DiffNoteEditor, DiffNoteMarker, useDiffNotes, type PlacedNote } from './DiffNoteRows';
import { describeLocation, formatDiffNote, locate, noteable } from './diffNotes';

export type DiffLine = { kind: 'add' | 'del' | 'context' | 'hunk' | 'meta'; text: string; oldLine: number | null; newLine: number | null };
export type WordDiffSpan = { text: string; changed: boolean };

const MAX_WORD_DIFF_LINE_CHARS = 500;
const MAX_WORD_DIFF_TOKENS = 120;

function tokenizeWords(text: string): string[] {
  return text.match(/[A-Za-z0-9_]+|\s+|[^\sA-Za-z0-9_]+/g) ?? [];
}

/**
 * Computes compact word-level diff spans between a paired deleted and added line.
 * Uses bounded prefix/suffix trimming + small LCS so worst-case cost stays tiny.
 */
export function computeWordDiff(delText: string, addText: string): { delSpans: WordDiffSpan[]; addSpans: WordDiffSpan[] } | null {
  if (!delText || !addText || delText === addText) return null;
  if (delText.length > MAX_WORD_DIFF_LINE_CHARS || addText.length > MAX_WORD_DIFF_LINE_CHARS) return null;

  const a = tokenizeWords(delText);
  const b = tokenizeWords(addText);
  if (a.length === 0 || b.length === 0 || a.length > MAX_WORD_DIFF_TOKENS || b.length > MAX_WORD_DIFF_TOKENS) return null;

  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) prefix++;
  let suffix = 0;
  while (
    suffix < a.length - prefix
    && suffix < b.length - prefix
    && a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix++;
  }

  const aMid = a.slice(prefix, a.length - suffix);
  const bMid = b.slice(prefix, b.length - suffix);
  const m = aMid.length;
  const n = bMid.length;

  const delChanged = new Array<boolean>(a.length).fill(false);
  const addChanged = new Array<boolean>(b.length).fill(false);

  if (m === 0 || n === 0) {
    for (let i = prefix; i < a.length - suffix; i++) delChanged[i] = true;
    for (let j = prefix; j < b.length - suffix; j++) addChanged[j] = true;
  } else {
    const dp = Array.from({ length: m + 1 }, () => new Uint16Array(n + 1));
    for (let i = m - 1; i >= 0; i--) {
      for (let j = n - 1; j >= 0; j--) {
        dp[i][j] = aMid[i] === bMid[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
      }
    }
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (aMid[i] === bMid[j]) {
        i++;
        j++;
      } else if (dp[i + 1][j] >= dp[i][j + 1]) {
        delChanged[prefix + i] = true;
        i++;
      } else {
        addChanged[prefix + j] = true;
        j++;
      }
    }
    while (i < m) { delChanged[prefix + i] = true; i++; }
    while (j < n) { addChanged[prefix + j] = true; j++; }
  }

  const collapse = (tokens: string[], flags: boolean[]): WordDiffSpan[] => {
    const spans: WordDiffSpan[] = [];
    for (let idx = 0; idx < tokens.length; idx++) {
      const prev = spans[spans.length - 1];
      if (prev && prev.changed === flags[idx]) {
        prev.text += tokens[idx];
      } else {
        spans.push({ text: tokens[idx], changed: flags[idx] });
      }
    }
    return spans;
  };

  const delSpans = collapse(a, delChanged);
  const addSpans = collapse(b, addChanged);
  // Skip highlighting if the two lines share almost nothing (avoids noisy solid-mark blocks).
  const unchangedChars = delSpans.filter(span => !span.changed).reduce((sum, span) => sum + span.text.trim().length, 0);
  const minLen = Math.min(delText.trim().length, addText.trim().length);
  if (minLen > 0 && unchangedChars / minLen < 0.2) return null;
  return { delSpans, addSpans };
}

function buildLineWordDiffs(lines: readonly DiffLine[]): Map<number, WordDiffSpan[]> {
  const result = new Map<number, WordDiffSpan[]>();
  let i = 0;
  while (i < lines.length) {
    if (lines[i].kind !== 'del') { i++; continue; }
    const delStart = i;
    while (i < lines.length && lines[i].kind === 'del') i++;
    const addStart = i;
    while (i < lines.length && lines[i].kind === 'add') i++;
    const delCount = addStart - delStart;
    const addCount = i - addStart;
    const pairCount = Math.min(delCount, addCount);
    for (let k = 0; k < pairCount; k++) {
      const delIdx = delStart + k;
      const addIdx = addStart + k;
      const diff = computeWordDiff(lines[delIdx].text, lines[addIdx].text);
      if (diff) {
        result.set(delIdx, diff.delSpans);
        result.set(addIdx, diff.addSpans);
      }
    }
  }
  return result;
}

function renderDiffLineText(line: DiffLine, spans: WordDiffSpan[] | undefined) {
  if (!spans) return line.text;
  const markClass = line.kind === 'add' ? 'wd-add' : 'wd-del';
  return spans.map((span, idx) => (
    span.changed
      ? <mark key={idx} className={markClass}>{span.text}</mark>
      : <Fragment key={idx}>{span.text}</Fragment>
  ));
}

type DisplayEntry = { kind: 'line'; index: number } | { kind: 'fold'; start: number; count: number };
type SplitEntry =
  | { kind: 'fold'; start: number; count: number }
  | { kind: 'full'; index: number }
  | { kind: 'pair'; key: string; left: number | null; right: number | null };

/** Classify unified-diff lines by prefix and number them from the hunk headers. No diff library, no inline styles. */
export function parseUnifiedDiff(text: string): DiffLine[] {
  const lines: DiffLine[] = []; let oldLine = 0; let newLine = 0; let inHunk = false;
  const raw = text.split('\n'); if (raw.at(-1) === '') raw.pop();
  for (const line of raw) {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (hunk) { oldLine = Number(hunk[1]); newLine = Number(hunk[2]); inHunk = true; lines.push({ kind: 'hunk', text: line, oldLine: null, newLine: null }); continue; }
    if (line.startsWith('diff ') || line.startsWith('index ')) { inHunk = false; lines.push({ kind: 'meta', text: line, oldLine: null, newLine: null }); continue; }
    if (!inHunk && (line.startsWith('--- ') || line.startsWith('+++ '))) { lines.push({ kind: 'meta', text: line, oldLine: null, newLine: null }); continue; }
    if (line.startsWith('\\')) { lines.push({ kind: 'meta', text: line, oldLine: null, newLine: null }); continue; }
    if (line.startsWith('+')) { lines.push({ kind: 'add', text: line.slice(1), oldLine: null, newLine: inHunk ? newLine++ : null }); continue; }
    if (line.startsWith('-')) { lines.push({ kind: 'del', text: line.slice(1), oldLine: inHunk ? oldLine++ : null, newLine: null }); continue; }
    lines.push({ kind: 'context', text: line.startsWith(' ') ? line.slice(1) : line, oldLine: inHunk ? oldLine++ : null, newLine: inHunk ? newLine++ : null });
  }
  return lines;
}

const SIGN: Record<DiffLine['kind'], string> = { add: '+', del: '-', context: ' ', hunk: '', meta: '' };
const NARROW = '(max-width: 760px)';
const FOLD_THRESHOLD = 6;
const FOLD_CONTEXT_EDGE = 2;

/** Lets a Run's diff take line notes. Without it the diff renders exactly as a plain diff. */
export type DiffNotes = { channel: DiffNoteChannel; activityId: string; path: string };
const boundary = (line: DiffLine) => line.kind === 'hunk' || (line.kind === 'meta' && !line.text.startsWith('\\'));

function buildDisplayEntries(
  lines: readonly DiffLine[],
  changesOnly: boolean,
  noted: ReadonlySet<number>,
  selection: { start: number; end: number } | null | undefined,
  expandedFolds: ReadonlySet<number>,
): DisplayEntry[] {
  if (changesOnly) {
    return lines.flatMap((line, index) => (line.kind === 'context' ? [] : [{ kind: 'line' as const, index }]));
  }
  const pinned = (index: number) => noted.has(index) || (!!selection && index >= selection.start && index <= selection.end);
  const entries: DisplayEntry[] = [];
  let cursor = 0;
  while (cursor < lines.length) {
    if (lines[cursor].kind !== 'context' || pinned(cursor)) {
      entries.push({ kind: 'line', index: cursor });
      cursor++;
      continue;
    }
    const runStart = cursor;
    while (cursor < lines.length && lines[cursor].kind === 'context' && !pinned(cursor)) cursor++;
    const runLength = cursor - runStart;
    if (runLength > FOLD_THRESHOLD) {
      const foldStart = runStart + FOLD_CONTEXT_EDGE;
      const foldEnd = cursor - FOLD_CONTEXT_EDGE;
      if (!expandedFolds.has(foldStart) && foldEnd > foldStart) {
        for (let i = runStart; i < foldStart; i++) entries.push({ kind: 'line', index: i });
        entries.push({ kind: 'fold', start: foldStart, count: foldEnd - foldStart });
        for (let i = foldEnd; i < cursor; i++) entries.push({ kind: 'line', index: i });
        continue;
      }
    }
    for (let i = runStart; i < cursor; i++) entries.push({ kind: 'line', index: i });
  }
  return entries;
}

function buildSplitEntries(entries: readonly DisplayEntry[], lines: readonly DiffLine[]): SplitEntry[] {
  const rows: SplitEntry[] = [];
  let i = 0;
  while (i < entries.length) {
    const entry = entries[i];
    if (entry.kind === 'fold') {
      rows.push(entry);
      i++;
      continue;
    }
    const line = lines[entry.index];
    if (line.kind === 'hunk' || line.kind === 'meta') {
      rows.push({ kind: 'full', index: entry.index });
      i++;
      continue;
    }
    if (line.kind === 'context') {
      rows.push({ kind: 'pair', key: `ctx:${entry.index}`, left: entry.index, right: entry.index });
      i++;
      continue;
    }
    const dels: number[] = [];
    const adds: number[] = [];
    while (i < entries.length && entries[i].kind === 'line' && lines[(entries[i] as { kind: 'line'; index: number }).index].kind === 'del') {
      dels.push((entries[i] as { kind: 'line'; index: number }).index);
      i++;
    }
    while (i < entries.length && entries[i].kind === 'line' && lines[(entries[i] as { kind: 'line'; index: number }).index].kind === 'add') {
      adds.push((entries[i] as { kind: 'line'; index: number }).index);
      i++;
    }
    const count = Math.max(dels.length, adds.length);
    for (let k = 0; k < count; k++) {
      const left = k < dels.length ? dels[k] : null;
      const right = k < adds.length ? adds[k] : null;
      rows.push({ kind: 'pair', key: `chg:${left ?? 'x'}:${right ?? 'x'}`, left, right });
    }
  }
  return rows;
}

/** Additions and deletions carry a +/- sign column as well as colour; narrow screens start with changed lines only. */
export default function DiffView({ text, truncated = false, label, notes, focusDraft = false }: { text: string; truncated?: boolean; label: string; notes?: DiffNotes; focusDraft?: boolean }) {
  const [changesOnly, setChangesOnly] = useState(() => window.matchMedia(NARROW).matches);
  const [layout, setLayout] = useState<'unified' | 'split'>('unified');
  const [expandedFolds, setExpandedFolds] = useState<Set<number>>(() => new Set());
  const [activeNoteIdx, setActiveNoteIdx] = useState(0);
  const [highlightedNoteKey, setHighlightedNoteKey] = useState<string | null>(null);
  const [focusRequested, setFocusRequested] = useState(false); const [latestOpen, setLatestOpen] = useState(false);
  const noteElements = useRef(new Map<string, HTMLElement>());
  const draftKey = notes ? diffNoteKey(notes.channel, notes.activityId, notes.path) : '';
  const { selection, text: draft, source } = notes?.channel.drafts[draftKey] ?? EMPTY_DIFF_NOTE;
  const locked = notes?.channel.command.locked ?? false;
  const shownText = source?.text ?? text;
  useEffect(() => { setExpandedFolds(new Set()); }, [shownText]);
  const lines = useMemo(() => parseUnifiedDiff(shownText), [shownText]);
  const wordDiffs = useMemo(() => buildLineWordDiffs(lines), [lines]);
  const counts = useMemo(() => {
    let additions = 0; let deletions = 0;
    for (const line of lines) {
      if (line.kind === 'add') additions++;
      else if (line.kind === 'del') deletions++;
    }
    return { additions, deletions };
  }, [lines]);
  const placed = useDiffNotes(notes?.channel ?? null, notes?.activityId ?? '', notes?.path ?? '', lines);
  const noted = useMemo(() => new Set(placed.flatMap(item => item.lines)), [placed]);
  const entries = useMemo(() => buildDisplayEntries(lines, changesOnly, noted, selection, expandedFolds), [lines, changesOnly, noted, selection, expandedFolds]);
  const visible = useMemo(() => entries.flatMap(entry => entry.kind === 'line' ? [entry.index] : []), [entries]);
  const splitRows = useMemo(() => layout === 'split' ? buildSplitEntries(entries, lines) : [], [layout, entries, lines]);
  const hasContext = lines.some(line => line.kind === 'context');
  // Notes and the editor sit after the last visible row at or before their last line, so hiding context never drops them.
  const rowFor = (last: number) => visible.filter(index => index <= last).at(-1) ?? visible[0];
  const after = new Map<number, PlacedNote[]>();
  const orderedNotes: PlacedNote[] = [];
  for (const item of placed) {
    const row = rowFor(Math.max(-1, ...item.lines));
    if (row !== undefined) {
      after.set(row, [...(after.get(row) ?? []), item]);
      orderedNotes.push(item);
    }
  }
  const safeNoteIdx = orderedNotes.length ? Math.min(activeNoteIdx, orderedNotes.length - 1) : 0;
  const selected = selection ? lines.slice(selection.start, selection.end + 1).filter(noteable) : [];
  const editorRow = selection ? rowFor(selection.end) : undefined;
  function pick(index: number, extend: boolean) {
    if (locked || !notes) return;
    setFocusRequested(true);
    notes.channel.updateDraft(draftKey, draft => {
      const current = draft.selection;
      const source = draft.source ?? { text, truncated, path: notes.path, activityId: notes.activityId };
      if (!extend || !current) return { ...draft, source, selection: { anchor: index, start: index, end: index } };
      const start = Math.min(current.anchor, index); const end = Math.max(current.anchor, index);
      return { ...draft, source, selection: lines.slice(start, end + 1).some(boundary) ? { anchor: index, start: index, end: index } : { anchor: current.anchor, start, end } };
    });
  }
  function close() { if (!locked) notes?.channel.clearDraft(draftKey); }
  function expandFold(start: number) {
    setExpandedFolds(current => new Set(current).add(start));
  }
  function jumpNote(delta: number) {
    if (!orderedNotes.length) return;
    const nextIndex = (safeNoteIdx + delta + orderedNotes.length) % orderedNotes.length;
    const target = orderedNotes[nextIndex];
    setActiveNoteIdx(nextIndex);
    setHighlightedNoteKey(target.key);
    noteElements.current.get(target.key)?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
  }
  const span = notes ? 5 : 4;
  return <div className="diff-view" data-diff-layout={layout}>
    <div className="diff-toolbar">
      {(counts.additions > 0 || counts.deletions > 0) && (
        <span className="diff-toolbar-stats" aria-label={`新增 ${counts.additions} 行，删除 ${counts.deletions} 行`}>
          <span className="diff-stat-add">+{counts.additions}</span>
          <span className="diff-stat-del">−{counts.deletions}</span>
        </span>
      )}
      {hasContext && <button type="button" className="text-button" aria-pressed={changesOnly} onClick={() => setChangesOnly(value => !value)}>{changesOnly ? '显示上下文' : '仅看变更行'}</button>}
      {lines.length > 0 && <div className="diff-layout-switch" role="group" aria-label="差异视图模式">
        <button type="button" aria-pressed={layout === 'unified'} onClick={() => setLayout('unified')}><Rows2 size={12} aria-hidden/>单栏</button>
        <button type="button" aria-pressed={layout === 'split'} onClick={() => setLayout('split')}><Columns2 size={12} aria-hidden/>分栏</button>
      </div>}
      {orderedNotes.length > 0 && <div className="diff-note-jumper" role="group" aria-label="批注导航">
        <span>批注 {safeNoteIdx + 1}/{orderedNotes.length}</span>
        <button type="button" className="diff-note-jump" aria-label="上一条批注" title="上一条批注" onClick={() => jumpNote(-1)}><ArrowUp size={12} aria-hidden/></button>
        <button type="button" className="diff-note-jump" aria-label="下一条批注" title="下一条批注" onClick={() => jumpNote(1)}><ArrowDown size={12} aria-hidden/></button>
      </div>}
      {(source?.truncated ?? truncated) && <span className="diff-truncated">差异超过展示上限，已截断</span>}
      {source && source.text !== text && <span className="diff-draft-source">显示写意见时的差异 <button type="button" className="text-button" onClick={() => setLatestOpen(true)}>查看最新差异</button></span>}
    </div>
    {notes && <TouchNotePicker lines={lines} locked={locked}
      onPick={(start, end) => { pick(start, false); if (end !== start) pick(end, true); }}/>}
    {lines.length === 0 ? <p className="activity-note">差异为空</p> : <div className="diff-scroll" role="region" aria-label={`${label} 的差异`} tabIndex={0}>
      {layout === 'unified' ? (
        <table className={`diff-table${notes ? ' with-notes' : ''}`}><tbody>{entries.map(entry => {
          if (entry.kind === 'fold') {
            return <tr key={`fold:${entry.start}`} className="diff-fold-row">
              <td colSpan={span}>
                <button type="button" className="diff-fold-trigger" onClick={() => expandFold(entry.start)}>
                  <UnfoldVertical size={13} aria-hidden/><span>展开 {entry.count} 行上下文</span>
                </button>
              </td>
            </tr>;
          }
          const index = entry.index;
          const line = lines[index];
          return <Fragment key={index}>
            <tr className={`diff-line ${line.kind}${noted.has(index) ? ' noted' : ''}${selection && index >= selection.start && index <= selection.end ? ' selected' : ''}`}>
              {notes && <td className="diff-note-gutter">{noteable(line) && <IconButton className="diff-note-add" label={`为${describeLocation(locate([line]))}添加意见`} title="添加意见（Shift+点击连选多行）" icon={<MessageSquarePlus size={14}/>} disabled={locked} onClick={event => pick(index, event.shiftKey)}/>}</td>}
              <td className="diff-number">{line.oldLine ?? ''}</td><td className="diff-number">{line.newLine ?? ''}</td>
              <td className="diff-sign">{SIGN[line.kind]}</td><td className="diff-text">{renderDiffLineText(line, wordDiffs.get(index))}</td>
            </tr>
            {notes && editorRow === index && <tr className="diff-note-row"><td colSpan={span}><DiffNoteEditor channel={notes.channel} draftKey={draftKey} location={describeLocation(locate(selected))} draft={draft} autoFocus={focusDraft || focusRequested || !notes.channel.draftStorage} onDraft={text => notes.channel.updateDraft(draftKey, item => ({ ...item, text }))} onClose={close}
              compose={note => formatDiffNote({ path: notes.path, runId: notes.channel.runId, activityId: notes.activityId, note, selected })}/></td></tr>}
            {after.get(index)?.map(item => <tr key={item.key} className={`diff-note-row${highlightedNoteKey === item.key ? ' is-active-note' : ''}`} ref={el => { if (el) noteElements.current.set(item.key, el); else noteElements.current.delete(item.key); }}><td colSpan={span}><DiffNoteMarker placed={item}/></td></tr>)}
          </Fragment>;
        })}</tbody></table>
      ) : (
        <div className={`diff-split-grid${notes ? ' with-notes' : ''}`}>
          {splitRows.map(row => {
            if (row.kind === 'fold') {
              return <div key={`fold:${row.start}`} className="diff-split-full diff-fold-row">
                <button type="button" className="diff-fold-trigger" onClick={() => expandFold(row.start)}>
                  <UnfoldVertical size={13} aria-hidden/><span>展开 {row.count} 行上下文</span>
                </button>
              </div>;
            }
            if (row.kind === 'full') {
              const line = lines[row.index];
              const rowNotes = after.get(row.index) ?? [];
              return <Fragment key={`full:${row.index}`}>
                <div className={`diff-split-full diff-line ${line.kind}`}>{line.text}</div>
                {notes && editorRow === row.index && <div className="diff-split-full diff-note-row"><DiffNoteEditor channel={notes.channel} draftKey={draftKey} location={describeLocation(locate(selected))} draft={draft} autoFocus={focusDraft || focusRequested || !notes.channel.draftStorage} onDraft={text => notes.channel.updateDraft(draftKey, item => ({ ...item, text }))} onClose={close}
                  compose={note => formatDiffNote({ path: notes.path, runId: notes.channel.runId, activityId: notes.activityId, note, selected })}/></div>}
                {rowNotes.map(item => <div key={item.key} className={`diff-split-full diff-note-row${highlightedNoteKey === item.key ? ' is-active-note' : ''}`} ref={el => { if (el) noteElements.current.set(item.key, el); else noteElements.current.delete(item.key); }}><DiffNoteMarker placed={item}/></div>)}
              </Fragment>;
            }
            const leftLine = row.left !== null ? lines[row.left] : null;
            const rightLine = row.right !== null ? lines[row.right] : null;
            const showEditor = notes && editorRow !== undefined && (editorRow === row.left || editorRow === row.right);
            const rowNotes: PlacedNote[] = [];
            if (row.left !== null) rowNotes.push(...(after.get(row.left) ?? []));
            if (row.right !== null && row.right !== row.left) rowNotes.push(...(after.get(row.right) ?? []));
            return <Fragment key={row.key}>
              <SplitCell side="left" index={row.left} line={leftLine} wordSpans={row.left !== null ? wordDiffs.get(row.left) : undefined} notes={notes} locked={locked} noted={noted} selection={selection} onPick={pick}/>
              <SplitCell side="right" index={row.right} line={rightLine} wordSpans={row.right !== null ? wordDiffs.get(row.right) : undefined} notes={notes} locked={locked} noted={noted} selection={selection} onPick={pick}/>
              {showEditor && <div className="diff-split-full diff-note-row"><DiffNoteEditor channel={notes.channel} draftKey={draftKey} location={describeLocation(locate(selected))} draft={draft} autoFocus={focusDraft || focusRequested || !notes.channel.draftStorage} onDraft={text => notes.channel.updateDraft(draftKey, item => ({ ...item, text }))} onClose={close}
                compose={note => formatDiffNote({ path: notes.path, runId: notes.channel.runId, activityId: notes.activityId, note, selected })}/></div>}
              {rowNotes.map(item => <div key={item.key} className={`diff-split-full diff-note-row${highlightedNoteKey === item.key ? ' is-active-note' : ''}`} ref={el => { if (el) noteElements.current.set(item.key, el); else noteElements.current.delete(item.key); }}><DiffNoteMarker placed={item}/></div>)}
            </Fragment>;
          })}
        </div>
      )}
    </div>}
    {latestOpen && <Modal title={`最新差异 · ${label}`} wide onClose={() => setLatestOpen(false)}><div className="modal-body"><DiffView text={text} truncated={truncated} label={label}/></div></Modal>}
  </div>;
}

function SplitCell({ side, index, line, wordSpans, notes, locked, noted, selection, onPick }: {
  side: 'left' | 'right';
  index: number | null;
  line: DiffLine | null;
  wordSpans?: WordDiffSpan[];
  notes?: DiffNotes;
  locked: boolean;
  noted: ReadonlySet<number>;
  selection: { start: number; end: number } | null | undefined;
  onPick: (index: number, extend: boolean) => void;
}) {
  if (index === null || !line) {
    return <div className={`diff-split-cell empty side-${side}`} aria-hidden="true"/>;
  }
  const lineNumber = side === 'left' ? line.oldLine : line.newLine;
  const isNoted = noted.has(index);
  const isSelected = !!selection && index >= selection.start && index <= selection.end;
  return <div className={`diff-split-cell diff-line side-${side} ${line.kind}${isNoted ? ' noted' : ''}${isSelected ? ' selected' : ''}`}>
    {notes && <span className="diff-note-gutter">{noteable(line) && <IconButton className="diff-note-add" label={`为${describeLocation(locate([line]))}添加意见`} title="添加意见（Shift+点击连选多行）" icon={<MessageSquarePlus size={13}/>} disabled={locked} onClick={event => onPick(index, event.shiftKey)}/>}</span>}
    <span className="diff-number">{lineNumber ?? ''}</span>
    <span className="diff-sign">{SIGN[line.kind]}</span>
    <span className="diff-text">{renderDiffLineText(line, wordSpans)}</span>
  </div>;
}

/** Separate touch controls keep 44px targets without turning every code line into a large button. */
function TouchNotePicker({ lines, locked, onPick }: { lines: DiffLine[]; locked: boolean; onPick: (start: number, end: number) => void }) {
  const choices = lines.flatMap((line, index) => noteable(line) ? [{ line, index }] : []);
  const [start, setStart] = useState<number | null>(null); const [end, setEnd] = useState<number | null>(null);
  const from = choices.some(item => item.index === start) ? start! : choices[0]?.index;
  const ends = choices.filter(item => from !== undefined && item.index >= from && !lines.slice(from, item.index + 1).some(boundary));
  const to = ends.some(item => item.index === end) ? end! : from;
  if (from === undefined || to === undefined) return null;
  return <div className="diff-note-touch-controls">
    <label>起始行<select aria-label="意见起始行" value={from} disabled={locked} onChange={event => { setStart(Number(event.target.value)); setEnd(null); }}>{choices.map(({ line, index }) => <option key={index} value={index}>{describeLocation(locate([line]))}</option>)}</select></label>
    <label>结束行<select aria-label="意见结束行" value={to} disabled={locked} onChange={event => setEnd(Number(event.target.value))}>{ends.map(({ line, index }) => <option key={index} value={index}>{describeLocation(locate([line]))}</option>)}</select></label>
    <Button size="sm" icon={<MessageSquarePlus size={16}/>} disabled={locked} onClick={() => onPick(from, to)}>写行意见</Button>
  </div>;
}
