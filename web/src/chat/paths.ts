import { displayPath } from './labels';

type Parsed = { root: string; segments: string[]; separator: string };

/** Splits off the part that identifies the volume (`D:\`, `/`, `\\server\share\`) so it is never elided. */
function parse(path: string): Parsed {
  const value = displayPath(path);
  const separator = value.includes('\\') || /^[A-Za-z]:/.test(value) ? '\\' : '/';
  const unc = /^(\\\\[^\\/]+[\\/][^\\/]+)[\\/]?/.exec(value);
  const drive = /^([A-Za-z]:)[\\/]?/.exec(value);
  const posix = /^\/+/.exec(value);
  const match = unc ?? drive ?? posix;
  const root = unc ? `${unc[1]}${separator}` : drive ? `${drive[1]}${separator}` : posix ? '/' : '';
  const rest = match ? value.slice(match[0].length) : value;
  return { root, segments: rest.split(/[\\/]+/).filter(Boolean), separator };
}

/** Clips the middle of one name: `workflows-ui-20261102-very-long` → `workflows…long`. */
function clipName(name: string, max: number) {
  if (name.length <= max) return name;
  if (max <= 1) return '…';
  const head = Math.ceil((max - 1) / 2); const tail = max - 1 - head;
  return `${name.slice(0, head)}…${tail ? name.slice(-tail) : ''}`;
}

/**
 * A long directory shown by its distinguishing ends: drive and first folder, then the last one or two folders,
 * e.g. `D:\project\…\fixture-wf\workflows-ui-20261102`. Paths within `max` characters are returned unchanged (apart
 * from the Windows extended-length prefix, see `displayPath`). The full path belongs in a title or hint.
 */
export function shortenPath(path: string, max = 48): string {
  const value = displayPath(path);
  if (value.length <= max) return value;
  const { root, segments, separator } = parse(value);
  const last = segments.length - 1;
  const join = (head: string[], tail: string[]) => `${root}${[...head, '…', ...tail].join(separator)}`;
  // Prefer keeping the first folder (where the user keeps projects) and the last two (what tells projects apart).
  const candidates: [number, number][] = [[1, 2], [1, 1], [0, 2], [0, 1]];
  for (const [head, tail] of candidates) {
    if (head + tail >= segments.length) continue;
    const text = join(segments.slice(0, head), segments.slice(segments.length - tail));
    if (text.length <= max) return text;
  }
  // Even `root…\leaf` is too long: keep the leaf and clip its middle.
  const prefix = segments.length > 1 ? `${root}…${separator}` : root;
  return `${prefix}${clipName(segments[last] ?? value, Math.max(4, max - prefix.length))}`;
}

/**
 * The same path as a clippable head and a kept tail (`D:\project\…\` + `workflows-ui-20261102`), for layouts that let
 * CSS ellipsise the head at whatever width is available while the last folder stays readable.
 */
export function splitPathTail(path: string): { head: string; tail: string } {
  const value = displayPath(path);
  const end = value.replace(/[\\/]+$/, '');
  const index = Math.max(end.lastIndexOf('\\'), end.lastIndexOf('/'));
  if (index < 0) return { head: '', tail: value };
  return { head: value.slice(0, index + 1), tail: value.slice(index + 1) };
}
