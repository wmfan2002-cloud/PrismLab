import type { DiffLine } from './DiffView';

/** Line ranges a note points at: new-file numbers for added/context lines, old-file numbers for deleted lines. */
export type NoteRange = [number, number];
export type NoteLocation = { newRange: NoteRange | null; oldRange: NoteRange | null };
/** A diff-line note as carried by its task message: the diff record, file, lines, Run and the user's text. */
export type DiffNote = NoteLocation & { path: string; runId: string; activityId: string; note: string };

export const NOTE_MAX_CHARS = 2000;
export const MESSAGE_MAX_BYTES = 16 * 1024;
const SNIPPET_BYTES = 6 * 1024; const LINE_CHARS = 240;
const SIGN: Record<string, string> = { add: '+', del: '-', context: ' ' };
const HEAD = /^差异行意见：(`+) ?(.+?) ?\1 (.+)$/;
const META = /^关联运行 (\S+) · 差异记录 (\S+) · /;
const PART = /^(新|旧)文件第 (\d+)(?:–(\d+))? 行(（删除行）)?$/;

export const utf8Bytes = (value: string) => new TextEncoder().encode(value).length;
const span = (numbers: number[]): NoteRange | null => numbers.length ? [Math.min(...numbers), Math.max(...numbers)] : null;
const lines = (range: NoteRange) => range[0] === range[1] ? `第 ${range[0]} 行` : `第 ${range[0]}–${range[1]} 行`;
const longestRun = (value: string) => Math.max(0, ...(value.match(/`+/g) ?? []).map(run => run.length));

/** Content lines carry a number on at least one side; hunk headers and file metadata cannot take a note. */
export function noteable(line: DiffLine) { return line.kind in SIGN && (line.newLine ?? line.oldLine) !== null; }

export function locate(selected: DiffLine[]): NoteLocation {
  return { newRange: span(selected.flatMap(line => line.kind !== 'del' && line.newLine !== null ? [line.newLine] : [])),
    oldRange: span(selected.flatMap(line => line.kind === 'del' && line.oldLine !== null ? [line.oldLine] : [])) };
}

/** "新文件第 11–12 行 · 旧文件第 11 行（删除行）": only the sides the selection touches. */
export function describeLocation({ newRange, oldRange }: NoteLocation) {
  return [newRange && `新文件${lines(newRange)}`, oldRange && `旧文件${lines(oldRange)}（删除行）`].filter(Boolean).join(' · ');
}

/** Whether a parsed diff line falls inside a note's location (the same side numbering as {@link locate}). */
export function covers({ newRange, oldRange }: NoteLocation, line: DiffLine) {
  const inside = (range: NoteRange | null, value: number | null) => !!range && value !== null && value >= range[0] && value <= range[1];
  return line.kind === 'del' ? inside(oldRange, line.oldLine) : line.kind in SIGN && inside(newRange, line.newLine);
}

/** Quoted lines keep their +/-/space sign; long lines and long selections are cut with a visible count. */
function quote(selected: DiffLine[]) {
  const quoted: string[] = []; let used = 0;
  for (const line of selected) {
    const text = `${SIGN[line.kind] ?? ' '}${line.text.length > LINE_CHARS ? `${line.text.slice(0, LINE_CHARS)}…` : line.text}`;
    if (used + utf8Bytes(text) > SNIPPET_BYTES) { quoted.push(`… 另有 ${selected.length - quoted.length} 行未引用`); break; }
    quoted.push(text); used += utf8Bytes(text) + 1;
  }
  return quoted.join('\n');
}

/**
 * The task-message text for one note. The fixed head (file and lines, then Run and diff record) is what
 * {@link parseDiffNote} reads back; the quoted code and the user's words follow, so an agent reads it as plain text.
 */
export function formatDiffNote({ path, runId, activityId, note, selected }: { path: string; runId: string; activityId: string; note: string; selected: DiffLine[] }) {
  const tick = '`'.repeat(longestRun(path) + 1); const pad = path.startsWith('`') || path.endsWith('`') ? ' ' : '';
  const snippet = quote(selected); const fence = '`'.repeat(Math.max(3, longestRun(snippet) + 1));
  return [`差异行意见：${tick}${pad}${path}${pad}${tick} ${describeLocation(locate(selected))}`, '',
    `关联运行 ${runId} · 差异记录 ${activityId} · 意见消息，不改变任务要求`, '', `${fence}diff`, snippet, fence, '', '意见：', note.trim()].join('\n');
}

/** Reads a note back from its message text; any other text (including the coordinator copy) yields `null`. */
export function parseDiffNote(text: string): DiffNote | null {
  const rows = text.split('\n'); const head = HEAD.exec(rows[0] ?? ''); const meta = META.exec(rows[2] ?? '');
  const marker = rows.indexOf('意见：', 4);
  if (!head || !meta || rows[1] !== '' || marker < 0) return null;
  const location: NoteLocation = { newRange: null, oldRange: null };
  for (const part of head[3].split(' · ')) {
    const match = PART.exec(part);
    if (!match || (match[1] === '旧') !== !!match[4]) return null;
    location[match[1] === '新' ? 'newRange' : 'oldRange'] = [Number(match[2]), Number(match[3] ?? match[2])];
  }
  return location.newRange || location.oldRange ? { ...location, path: head[2], runId: meta[1], activityId: meta[2], note: rows.slice(marker + 1).join('\n') } : null;
}
