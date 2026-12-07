import type { WorkspaceFileTarget } from '../files/types';

/** External navigation keeps the original no-credentials HTTP(S) contract. */
export function safeExternalUrl(value: string) {
  try { const url = new URL(value); return (url.protocol === 'https:' || url.protocol === 'http:') && !url.username && !url.password ? url.href : ''; }
  catch { return ''; }
}

function location(value: string): { path: string; suffix: string; at: Omit<WorkspaceFileTarget, 'path'> } {
  const hash = /#L(\d+)(?:C(\d+))?(?:-L?(\d+)(?:C\d+)?)?$/i.exec(value);
  if (hash) return { path: value.slice(0, hash.index), suffix: hash[0], at: { line: Number(hash[1]), ...(hash[2] ? { column: Number(hash[2]) } : {}), ...(hash[3] ? { endLine: Number(hash[3]) } : {}) } };
  const page = /#page=(\d+)$/i.exec(value);
  if (page) return { path: value.slice(0, page.index), suffix: page[0], at: { page: Number(page[1]) } };
  const line = /:(\d+)(?::(\d+))?$/.exec(value);
  if (line) return { path: value.slice(0, line.index), suffix: line[0], at: { line: Number(line[1]), ...(line[2] ? { column: Number(line[2]) } : {}) } };
  return { path: value, suffix: '', at: {} };
}

/** Local links supply an explicit reader target, never an arbitrary browser URL. Decode once after separating line/page fragments. */
export function workspaceFileReference(value: string): { target: WorkspaceFileTarget; display: string } | null {
  if (!value || /^[#?]/.test(value)) return null;
  let raw = value; let fileHost = ''; let file = false;
  if (/^file:/i.test(raw)) {
    try {
      const url = new URL(raw);
      if (url.username || url.password || url.search) return null;
      raw = url.pathname + url.hash; fileHost = url.hostname; file = true;
    } catch { return null; }
  }
  const parsed = location(raw);
  let path: string;
  try { path = decodeURIComponent(parsed.path); } catch { return null; }
  if (!path || path !== path.trim() || /[\u0000-\u001f\u007f]/.test(path)) return null;
  if (file) {
    if (fileHost && fileHost !== 'localhost') path = `//${fileHost}${path}`;
    else if (/^\/[a-z]:\//i.test(path)) path = path.slice(1);
  } else if ((!/^[a-z]:[\\/]/i.test(path) && /^[a-z][a-z\d+.-]*:/i.test(path)) || path.startsWith('//')) return null;
  return { target: { path, ...parsed.at }, display: path + parsed.suffix };
}

export function localFilePath(value: string): string | null { return workspaceFileReference(value)?.display ?? null; }

/** Markdown inside a read file resolves beside that file; ownership is still checked by the local API. */
export function besideWorkspaceFile(target: WorkspaceFileTarget, sourcePath: string): WorkspaceFileTarget {
  if (/^(?:[a-z]:[\\/]|[\\/]|~(?:[\\/]|$))/i.test(target.path)) return target;
  const parts = sourcePath.replace(/\\/g, '/').split('/').slice(0, -1);
  for (const part of target.path.replace(/\\/g, '/').split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') {
      if (!parts.length || parts.at(-1) === '..') parts.push('..'); else parts.pop();
    } else parts.push(part);
  }
  return { ...target, path: parts.join('/') };
}

export function markdownUrl(value: string) { return safeExternalUrl(value) || (localFilePath(value) ? value : ''); }
