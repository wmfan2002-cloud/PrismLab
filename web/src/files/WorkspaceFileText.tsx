import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import {
  ArrowDown,
  ArrowUp,
  CaseSensitive,
  Check,
  ChevronLeft,
  ChevronRight,
  Code2,
  Columns2,
  Copy,
  Eye,
  Link2,
  Search,
  Table2,
  WrapText,
  X,
} from 'lucide-react';
import { Button, IconButton, Notice, publishToast } from '../ui';
import AssistantText from '../chat/transcript/AssistantText';
import type { MessageDraftAction } from '../chat/messageDraft';
import { composingKey } from '../chat/ComposerSelectors';
import {
  highlightCode,
  MAX_HIGHLIGHT_CHARS,
  MAX_HIGHLIGHT_LINES,
  normalizeLanguage,
  tokenClassName,
  type HighlightLine,
  type HighlightToken,
} from '../chat/syntaxHighlight';
import { parseResultTable, TEXT_PREVIEW_BYTES } from '../materials/presentation';
import { useReadingScroll } from '../materials/reading';
import FileQuoteAction from './FileQuoteAction';
import type { WorkspaceFileReading, WorkspaceFileSnapshot, WorkspaceFileTarget } from './types';
import StaticSvg from './StaticSvg';
import StaticNotebook from './StaticNotebook';

const WINDOW_LINES = 200;
const WORD_WRAP_KEY = 'prismlab:file-reader-word-wrap';
const SPLIT_MIN_WIDTH_PX = 540;
const MAX_FIND_MATCHES = 5000;

export type LineEndingKind = 'LF' | 'CRLF' | 'CR' | '混合';
export type FileTextMode = 'preview' | 'source' | 'split';

type LineWindow = {
  rows: { number: number; text: string }[];
  total: number;
  start: number;
  end: number;
  clipped: boolean;
};

export type WorkspaceFileTextInfo = {
  total: number;
  start: number;
  end: number;
  mode: FileTextMode;
  lineEnding: LineEndingKind;
};

type FindMatch = {
  line: number;
  start: number;
  end: number;
};

function readWordWrapPreference(): boolean {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return false;
    return window.localStorage.getItem(WORD_WRAP_KEY) === '1';
  } catch {
    return false;
  }
}

function saveWordWrapPreference(enabled: boolean): void {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return;
    window.localStorage.setItem(WORD_WRAP_KEY, enabled ? '1' : '0');
  } catch {
    /* ignore storage errors */
  }
}

export function detectLineEnding(text: string): LineEndingKind {
  let hasCrlf = false;
  let hasLf = false;
  let hasCr = false;
  const limit = Math.min(text.length, 250_000);
  for (let i = 0; i < limit; i += 1) {
    const ch = text.charCodeAt(i);
    if (ch === 13) {
      if (i + 1 < limit && text.charCodeAt(i + 1) === 10) {
        hasCrlf = true;
        i += 1;
      } else {
        hasCr = true;
      }
    } else if (ch === 10) {
      hasLf = true;
    }
    if ((hasCrlf && hasLf) || (hasCrlf && hasCr) || (hasLf && hasCr)) {
      return '混合';
    }
  }
  if (hasCrlf) return 'CRLF';
  if (hasCr) return 'CR';
  return 'LF';
}

function detectLanguage(fileName: string, mediaType: string): string | undefined {
  const lower = fileName.toLowerCase();
  if (lower === 'dockerfile' || lower.startsWith('dockerfile.') || lower === 'makefile') {
    return 'shell';
  }
  const dot = lower.lastIndexOf('.');
  const ext = dot > 0 ? lower.slice(dot + 1) : '';
  if (ext && normalizeLanguage(ext)) return ext;
  if (mediaType === 'application/json') return 'json';
  if (mediaType === 'text/markdown') return 'markdown';
  if (mediaType === 'text/css') return 'css';
  if (mediaType === 'text/html' || mediaType === 'image/svg+xml' || mediaType === 'application/xml' || mediaType === 'text/xml') {
    return 'html';
  }
  return undefined;
}

/** Scan without creating an array for every line of a large file; only the visible window becomes DOM. */
function lineWindow(text: string, first: number): LineWindow {
  const rows: LineWindow['rows'] = [];
  let total = 0;
  let offset = 0;
  let used = 0;
  let clipped = false;
  const endings = /\r\n|\r|\n/g;
  function add(end: number) {
    total++;
    if (total < first || rows.length >= WINDOW_LINES || used >= TEXT_PREVIEW_BYTES) return;
    const available = TEXT_PREVIEW_BYTES - used;
    const complete = text.slice(offset, end);
    let part = complete.slice(0, available);
    if (part.length < complete.length && /[\uD800-\uDBFF]$/.test(part)) part = part.slice(0, -1);
    clipped ||= part.length !== complete.length;
    rows.push({ number: total, text: part });
    used += part.length + 1;
  }
  let match: RegExpExecArray | null;
  while ((match = endings.exec(text))) {
    add(match.index);
    offset = match.index + match[0].length;
  }
  if (offset < text.length || !text.length) add(text.length);
  return { rows, total, start: rows[0]?.number ?? first, end: rows.at(-1)?.number ?? first, clipped };
}

function findMatchesInText(text: string, query: string, caseSensitive: boolean): FindMatch[] {
  if (!query) return [];
  const needle = caseSensitive ? query : query.toLowerCase();
  if (!needle) return [];
  const matches: FindMatch[] = [];
  let line = 1;
  let offset = 0;
  const endings = /\r\n|\r|\n/g;

  const scanLine = (lineText: string, lineNumber: number) => {
    const haystack = caseSensitive ? lineText : lineText.toLowerCase();
    let idx = haystack.indexOf(needle);
    while (idx >= 0 && matches.length < MAX_FIND_MATCHES) {
      matches.push({ line: lineNumber, start: idx, end: idx + needle.length });
      idx = haystack.indexOf(needle, idx + Math.max(1, needle.length));
    }
  };

  let m: RegExpExecArray | null;
  while ((m = endings.exec(text)) && matches.length < MAX_FIND_MATCHES) {
    scanLine(text.slice(offset, m.index), line);
    offset = m.index + m[0].length;
    line += 1;
  }
  if (matches.length < MAX_FIND_MATCHES && (offset < text.length || !text.length)) {
    scanLine(text.slice(offset), line);
  }
  return matches;
}

function renderLineWithHighlights(
  lineText: string,
  tokens: readonly HighlightToken[] | undefined,
  lineMatches: readonly { start: number; end: number; isCurrent: boolean }[] | undefined,
  currentMarkRef: (el: HTMLElement | null) => void,
): ReactNode {
  const effectiveTokens: readonly HighlightToken[] =
    tokens && tokens.length > 0 ? tokens : lineText.length > 0 ? [{ text: lineText }] : [];

  if (!lineMatches || lineMatches.length === 0) {
    if (effectiveTokens.length === 0) return ' ';
    return effectiveTokens.map((token, idx) => {
      const cls = tokenClassName(token.kind);
      return cls ? (
        <span key={idx} className={cls}>
          {token.text}
        </span>
      ) : (
        <span key={idx}>{token.text}</span>
      );
    });
  }

  // Interleave syntax tokens and search match marks cleanly without innerHTML.
  const nodes: ReactNode[] = [];
  let tokenStart = 0;
  let keySeq = 0;

  for (const token of effectiveTokens) {
    const tokenEnd = tokenStart + token.text.length;
    const cls = tokenClassName(token.kind);
    let cursor = tokenStart;

    for (const match of lineMatches) {
      if (match.end <= cursor) continue;
      if (match.start >= tokenEnd) break;
      const overlapStart = Math.max(cursor, match.start);
      const overlapEnd = Math.min(tokenEnd, match.end);
      if (overlapStart > cursor) {
        const before = token.text.slice(cursor - tokenStart, overlapStart - tokenStart);
        nodes.push(cls ? <span key={keySeq++} className={cls}>{before}</span> : <span key={keySeq++}>{before}</span>);
      }
      const hit = token.text.slice(overlapStart - tokenStart, overlapEnd - tokenStart);
      const markCls = `wft-find-mark${match.isCurrent ? ' is-current' : ''}${cls ? ` ${cls}` : ''}`;
      const isAnchor = match.isCurrent && overlapStart === match.start;
      nodes.push(
        <mark key={keySeq++} className={markCls} ref={isAnchor ? currentMarkRef : undefined}>
          {hit}
        </mark>,
      );
      cursor = overlapEnd;
    }

    if (cursor < tokenEnd) {
      const tail = token.text.slice(cursor - tokenStart);
      nodes.push(cls ? <span key={keySeq++} className={cls}>{tail}</span> : <span key={keySeq++}>{tail}</span>);
    }

    tokenStart = tokenEnd;
  }

  return nodes.length > 0 ? nodes : ' ';
}

export default function WorkspaceFileText({
  snapshot,
  text,
  displayText,
  truncated,
  target,
  locateTarget = true,
  reading,
  visible,
  onQuote,
  disabled,
  hideLineTools = false,
  jumpRequest = null,
  findRequest = 0,
  onSourceInfo,
}: {
  snapshot: WorkspaceFileSnapshot;
  text: string;
  displayText: string;
  truncated: boolean;
  target: WorkspaceFileTarget;
  locateTarget?: boolean;
  reading: WorkspaceFileReading;
  visible: boolean;
  onQuote?: MessageDraftAction;
  disabled?: boolean;
  hideLineTools?: boolean;
  jumpRequest?: { line: number; seq: number } | null;
  findRequest?: number;
  onSourceInfo?: (info: WorkspaceFileTextInfo) => void;
}) {
  const media = snapshot.media_type.toLowerCase().split(';', 1)[0];
  const markdown = media === 'text/markdown' || /\.(?:md|mdx)$/i.test(snapshot.file_name);
  const csv = media === 'text/csv' || media === 'text/tab-separated-values';
  const svg = media === 'image/svg+xml' || /\.svg$/i.test(snapshot.file_name);
  const notebook = media === 'application/x-ipynb+json' || /\.ipynb$/i.test(snapshot.file_name);
  const formatted = markdown || csv || svg || notebook;
  const validLine = target.line !== undefined && Number.isSafeInteger(target.line) && target.line > 0;

  const [mode, setMode] = useState<FileTextMode>(() =>
    !formatted || (locateTarget && target.line !== undefined)
      ? 'source'
      : reading.mode ?? (target.line !== undefined ? 'source' : 'preview'),
  );
  const [first, setFirst] = useState(() =>
    locateTarget && validLine
      ? Math.max(1, target.line! - 5)
      : reading.sourceLine ?? (validLine ? Math.max(1, target.line! - 5) : 1),
  );
  const [jump, setJump] = useState('');
  const [jumpError, setJumpError] = useState('');
  const [jumpedLine, setJumpedLine] = useState<number | null>(null);
  const [wordWrap, setWordWrap] = useState<boolean>(readWordWrapPreference);
  const [canSplit, setCanSplit] = useState(false);

  // In-file find state
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [findCaseSensitive, setFindCaseSensitive] = useState(false);
  const [activeMatchIndex, setActiveMatchIndex] = useState(0);

  // Copy feedback state
  const [copiedContent, setCopiedContent] = useState(false);
  const [copiedPath, setCopiedPath] = useState(false);

  const rootRef = useRef<HTMLElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const source = useRef<HTMLPreElement>(null);
  const splitPreviewRef = useRef<HTMLDivElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const marked = useRef<HTMLSpanElement>(null);
  const activeMarkElRef = useRef<HTMLElement | null>(null);
  const located = useRef(false);
  const lastJumpSeq = useRef<number | null>(null);
  const lastFindReqRef = useRef(findRequest);
  const scrollSyncLock = useRef<'source' | 'preview' | null>(null);

  const lineEnding = useMemo(() => detectLineEnding(text), [text]);
  const language = useMemo(() => detectLanguage(snapshot.file_name, media), [snapshot.file_name, media]);
  const windowData = useMemo(() => lineWindow(text, first), [text, first]);
  const showSource = mode === 'source' || (mode === 'split' && markdown);

  const scroll = useReadingScroll({
    viewport: source,
    content: source,
    state: reading,
    scope: `${reading.key}:source:${first}`,
    visible: visible && showSource,
  });

  // Observe width to enable Markdown split mode when pane is wide enough.
  useEffect(() => {
    if (!markdown) return;
    const el = rootRef.current;
    if (!el) return;
    const measure = (width: number) => {
      if (width > 0) setCanSplit(width >= SPLIT_MIN_WIDTH_PX);
    };
    measure(el.getBoundingClientRect().width);
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(entries => {
      for (const entry of entries) measure(entry.contentRect.width);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [markdown]);

  // Persist reading mode & source line into reading state.
  useEffect(() => {
    reading.mode = mode;
    reading.sourceLine = first;
  }, [reading, mode, first]);

  // Report status bar metadata up to WorkspaceFileDock.
  useEffect(() => {
    onSourceInfo?.({
      total: windowData.total,
      start: windowData.start,
      end: windowData.end,
      mode,
      lineEnding,
    });
  }, [onSourceInfo, windowData.total, windowData.start, windowData.end, mode, lineEnding]);

  // Respond to target line navigation.
  useEffect(() => {
    if (locateTarget && target.line !== undefined) {
      located.current = false;
      setJumpedLine(null);
      setMode('source');
      setFirst(Number.isSafeInteger(target.line) && target.line > 0 ? Math.max(1, target.line - 5) : 1);
    }
  }, [target.line, target.endLine, locateTarget]);

  // Respond to footer jump-to-line form.
  useEffect(() => {
    if (!jumpRequest || jumpRequest.seq === lastJumpSeq.current) return;
    lastJumpSeq.current = jumpRequest.seq;
    const clamped = Math.max(1, Math.min(jumpRequest.line, windowData.total));
    located.current = false;
    setMode(current => (current === 'split' && markdown ? 'split' : 'source'));
    setFirst(Math.max(1, clamped - 5));
    setJumpedLine(clamped);
    setJumpError('');
  }, [jumpRequest, windowData.total, markdown]);

  // Respond to Ctrl+F request from WorkspaceFileDock.
  useEffect(() => {
    if (findRequest === lastFindReqRef.current) return;
    lastFindReqRef.current = findRequest;
    setFindOpen(true);
    window.requestAnimationFrame(() => {
      findInputRef.current?.focus();
      findInputRef.current?.select();
    });
  }, [findRequest]);

  useEffect(() => {
    if (!copiedContent) return;
    const timer = window.setTimeout(() => setCopiedContent(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedContent]);

  useEffect(() => {
    if (!copiedPath) return;
    const timer = window.setTimeout(() => setCopiedPath(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedPath]);

  // Full-file search matches when Find bar is open
  const findMatches = useMemo(
    () => (findOpen && findQuery ? findMatchesInText(text, findQuery, findCaseSensitive) : []),
    [findOpen, findQuery, findCaseSensitive, text],
  );

  // Clamp activeMatchIndex when matches change
  useEffect(() => {
    setActiveMatchIndex(0);
  }, [findQuery, findCaseSensitive]);

  const safeMatchIndex = findMatches.length > 0 ? activeMatchIndex % findMatches.length : -1;
  const activeMatch = safeMatchIndex >= 0 ? findMatches[safeMatchIndex] : null;

  // Ensure active search match is visible in source window & scroll into view
  useEffect(() => {
    if (!activeMatch || !findOpen) return;
    if (mode === 'preview') {
      setMode(markdown && canSplit ? 'split' : 'source');
    }
    if (activeMatch.line < windowData.start || activeMatch.line > windowData.end) {
      setFirst(Math.max(1, activeMatch.line - 5));
    }
  }, [activeMatch, findOpen, mode, markdown, canSplit, windowData.start, windowData.end]);

  useEffect(() => {
    if (!activeMatch || !findOpen || !showSource) return;
    const frame = window.requestAnimationFrame(() => {
      activeMarkElRef.current?.scrollIntoView?.({ block: 'center', inline: 'nearest' });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [activeMatch, findOpen, showSource, first]);

  // Group find matches by line number for O(1) rendering lookup in current window
  const matchesByLine = useMemo(() => {
    const map = new Map<number, { start: number; end: number; isCurrent: boolean }[]>();
    if (!findOpen || findMatches.length === 0) return map;
    for (let i = 0; i < findMatches.length; i += 1) {
      const m = findMatches[i];
      if (m.line < windowData.start || m.line > windowData.end) continue;
      const list = map.get(m.line) ?? [];
      list.push({ start: m.start, end: m.end, isCurrent: i === safeMatchIndex });
      map.set(m.line, list);
    }
    return map;
  }, [findOpen, findMatches, windowData.start, windowData.end, safeMatchIndex]);

  // Syntax highlight: full-file when within caps (accurate multiline), else visible window slice.
  const fullHighlightLines = useMemo<HighlightLine[] | null>(() => {
    if (!language || !showSource) return null;
    if (text.length > MAX_HIGHLIGHT_CHARS || windowData.total > MAX_HIGHLIGHT_LINES) {
      return null;
    }
    return highlightCode(text.replace(/\r\n?/g, '\n'), language);
  }, [language, showSource, text, windowData.total]);

  const windowHighlightLines = useMemo<HighlightLine[] | null>(() => {
    if (!language || !showSource || fullHighlightLines !== null) return null;
    const chunk = windowData.rows.map(r => r.text).join('\n');
    return highlightCode(chunk, language);
  }, [language, showSource, fullHighlightLines, windowData.rows]);

  const highlightStart = jumpedLine ?? (validLine && !locateTarget ? undefined : validLine ? target.line : undefined);
  const highlightEnd = jumpedLine ?? (validLine ? (target.endLine ?? target.line) : undefined);

  useEffect(() => {
    if (visible && showSource && (jumpedLine !== null || (validLine && locateTarget)) && !located.current && marked.current) {
      marked.current.scrollIntoView?.({ block: 'center' });
      located.current = true;
    }
  }, [visible, showSource, target.line, target.endLine, locateTarget, jumpedLine, first]);

  const toggleWordWrap = useCallback(() => {
    setWordWrap(prev => {
      const next = !prev;
      saveWordWrapPreference(next);
      return next;
    });
  }, []);

  const openFindBar = useCallback(() => {
    setFindOpen(true);
    window.requestAnimationFrame(() => {
      findInputRef.current?.focus();
      findInputRef.current?.select();
    });
  }, []);

  const stepMatch = useCallback(
    (delta: number) => {
      if (findMatches.length === 0) return;
      setActiveMatchIndex(prev => (prev + delta + findMatches.length) % findMatches.length);
    },
    [findMatches.length],
  );

  const handleCopyAll = useCallback(async () => {
    try {
      if (!navigator.clipboard?.writeText) throw new Error('clipboard_unavailable');
      await navigator.clipboard.writeText(text);
      setCopiedContent(true);
      publishToast({ message: '已复制内容', tone: 'success', durationMs: 2000 });
    } catch {
      publishToast({ message: '复制内容失败，请检查剪贴板权限。', tone: 'error', durationMs: 3200 });
    }
  }, [text]);

  const handleCopyRelativePath = useCallback(async () => {
    try {
      if (!navigator.clipboard?.writeText) throw new Error('clipboard_unavailable');
      await navigator.clipboard.writeText(snapshot.path);
      setCopiedPath(true);
      publishToast({ message: '已复制路径', tone: 'success', durationMs: 2000 });
    } catch {
      publishToast({ message: '复制路径失败，请检查剪贴板权限。', tone: 'error', durationMs: 3200 });
    }
  }, [snapshot.path]);

  // Synchronized proportional scroll for Markdown Split view.
  const handleSourceSplitScroll = useCallback(() => {
    if (mode !== 'split') return;
    if (scrollSyncLock.current === 'preview') return;
    const srcEl = source.current;
    const prevEl = splitPreviewRef.current;
    if (!srcEl || !prevEl) return;
    const srcMax = srcEl.scrollHeight - srcEl.clientHeight;
    const prevMax = prevEl.scrollHeight - prevEl.clientHeight;
    if (srcMax <= 0 || prevMax <= 0) return;
    scrollSyncLock.current = 'source';
    prevEl.scrollTop = (srcEl.scrollTop / srcMax) * prevMax;
    window.requestAnimationFrame(() => {
      if (scrollSyncLock.current === 'source') scrollSyncLock.current = null;
    });
  }, [mode]);

  const handlePreviewSplitScroll = useCallback(() => {
    if (mode !== 'split') return;
    if (scrollSyncLock.current === 'source') return;
    const srcEl = source.current;
    const prevEl = splitPreviewRef.current;
    if (!srcEl || !prevEl) return;
    const srcMax = srcEl.scrollHeight - srcEl.clientHeight;
    const prevMax = prevEl.scrollHeight - prevEl.clientHeight;
    if (srcMax <= 0 || prevMax <= 0) return;
    scrollSyncLock.current = 'preview';
    srcEl.scrollTop = (prevEl.scrollTop / prevMax) * srcMax;
    window.requestAnimationFrame(() => {
      if (scrollSyncLock.current === 'preview') scrollSyncLock.current = null;
    });
  }, [mode]);

  // Local keyboard shortcuts: Ctrl+F (in-file find) & Alt+Z (word wrap).
  const handleSectionKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>) => {
      if (event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey && event.key.toLowerCase() === 'z') {
        event.preventDefault();
        toggleWordWrap();
        return;
      }
      if ((event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === 'f') {
        event.preventDefault();
        event.stopPropagation();
        openFindBar();
      }
    },
    [toggleWordWrap, openFindBar],
  );

  const lineError =
    target.line !== undefined &&
    (!validLine ||
      target.line > windowData.total ||
      (target.endLine !== undefined &&
        (!Number.isSafeInteger(target.endLine) || target.endLine < target.line || target.endLine > windowData.total)));
  const selectedRows =
    validLine && !lineError
      ? windowData.rows.filter(row => row.number >= target.line! && row.number <= (target.endLine ?? target.line!))
      : [];
  const completeTarget =
    selectedRows.length > 0 && selectedRows.at(-1)!.number === (target.endLine ?? target.line) && !windowData.clipped;
  const quoteRows = completeTarget ? selectedRows : windowData.rows;
  const sourceQuote = quoteRows.map(row => row.text).join('\n');
  const sourcePlace = `第 ${quoteRows[0]?.number ?? first}–${quoteRows.at(-1)?.number ?? first} 行${windowData.clipped ? '已显示部分' : ''}`;

  const table = useMemo(
    () => (csv ? parseResultTable(displayText, snapshot.media_type, truncated) : null),
    [csv, displayText, snapshot.media_type, truncated],
  );
  const columns = table ? Math.min(table.columnCount, 60) : 0;
  const tableText = table
    ? [table.header.slice(0, columns), ...table.rows.map(row => row.slice(0, columns))]
        .map(row => row.join('\t'))
        .join('\n')
    : '';
  const previewPlace = csv
    ? `表格已显示的 ${table?.rows.length ?? 0} 条记录`
    : svg
      ? 'SVG 源文本'
      : notebook
        ? 'Notebook 源文本'
        : truncated
          ? '已显示的 Markdown 正文'
          : 'Markdown 正文';

  function navigate(line: number) {
    setJumpedLine(line);
    located.current = false;
    setFirst(Math.max(1, line));
    setJumpError('');
  }

  const setActiveMarkEl = useCallback((el: HTMLElement | null) => {
    activeMarkElRef.current = el;
  }, []);

  const renderSourceBlock = () => (
    <>
      {!hideLineTools && (
        <form
          className="workspace-file-line-tools"
          onSubmit={event => {
            event.preventDefault();
            const line = Number(jump);
            if (!Number.isSafeInteger(line) || line < 1 || line > windowData.total) {
              setJumpError(`请输入 1–${windowData.total} 之间的行号。`);
              return;
            }
            navigate(line);
          }}
        >
          <span>
            {windowData.rows.length ? `第 ${windowData.start}–${windowData.end} 行` : '此处没有内容'} / {windowData.total} 行
          </span>
          <label>
            <span>跳到</span>
            <input
              type="number"
              aria-label="跳到行"
              min="1"
              max={windowData.total}
              value={jump}
              placeholder="行号"
              onChange={event => setJump(event.target.value)}
              onKeyDown={event => {
                composingKey(event, false);
              }}
            />
          </label>
          <Button type="submit" size="sm" variant="quiet">
            定位
          </Button>
        </form>
      )}
      {jumpError && (
        <Notice compact tone="error" role="alert">
          {jumpError}
        </Notice>
      )}
      <pre
        className="workspace-file-source"
        data-wrap={wordWrap ? 'true' : 'false'}
        ref={source}
        tabIndex={0}
        aria-label={`${snapshot.file_name} 源码，第 ${windowData.start}–${windowData.end} 行`}
        {...scroll.events}
        onScroll={() => {
          scroll.events.onScroll?.();
          handleSourceSplitScroll();
        }}
      >
        <code>
          {windowData.rows.map((row, index) => {
            const isTargeted =
              jumpedLine !== null
                ? row.number === jumpedLine
                : validLine && !lineError && row.number >= target.line! && row.number <= (target.endLine ?? target.line!);
            const isAnchor =
              (jumpedLine !== null && row.number === jumpedLine) ||
              (jumpedLine === null && highlightStart !== undefined && row.number === highlightStart && highlightEnd !== undefined);
            const tokens =
              fullHighlightLines !== null
                ? fullHighlightLines[row.number - 1]
                : windowHighlightLines?.[index];
            const lineMatches = matchesByLine.get(row.number);

            return (
              <span
                className={`workspace-source-line${isTargeted ? ' targeted' : ''}`}
                data-file-line={row.number}
                key={row.number}
                ref={isAnchor ? marked : undefined}
              >
                <span className="workspace-source-gutter" data-file-quote-ignore="true" aria-hidden="true">
                  {row.number}
                </span>
                <span className="workspace-source-code">
                  {renderLineWithHighlights(row.text, tokens, lineMatches, setActiveMarkEl)}
                  {index < windowData.rows.length - 1 ? '\n' : ''}
                </span>
              </span>
            );
          })}
        </code>
      </pre>
      {windowData.clipped && (
        <Notice compact tone="info">
          长行只显示了开头部分。
        </Notice>
      )}
      {(windowData.start > 1 || windowData.end < windowData.total) && (
        <div className="workspace-file-pages">
          <Button
            size="sm"
            variant="quiet"
            icon={<ChevronLeft size={14} strokeWidth={1.75} />}
            disabled={windowData.start <= 1}
            onClick={() => navigate(Math.max(1, windowData.start - WINDOW_LINES))}
          >
            上一段
          </Button>
          <Button
            size="sm"
            variant="quiet"
            icon={<ChevronRight size={14} strokeWidth={1.75} />}
            disabled={windowData.end >= windowData.total}
            onClick={() => navigate(windowData.end + 1)}
          >
            下一段
          </Button>
        </div>
      )}
    </>
  );

  const effectiveMode: FileTextMode = mode === 'split' && !markdown ? 'source' : mode;

  return (
    <section ref={rootRef} className="workspace-file-text" onKeyDown={handleSectionKeyDown}>
      <div className="workspace-file-text-tools">
        <div className="wft-tools-left">
          {formatted && (
            <div className="material-preview-mode" role="group" aria-label="文件显示方式">
              <button
                type="button"
                className="wft-mode-btn"
                aria-pressed={effectiveMode === 'preview'}
                onClick={() => setMode('preview')}
              >
                <Eye size={14} strokeWidth={1.75} aria-hidden />
                <span>预览</span>
              </button>
              <button
                type="button"
                className="wft-mode-btn"
                aria-pressed={effectiveMode === 'source'}
                onClick={() => setMode('source')}
              >
                <Code2 size={14} strokeWidth={1.75} aria-hidden />
                <span>源码</span>
              </button>
              {markdown && (canSplit || effectiveMode === 'split') && (
                <button
                  type="button"
                  className="wft-mode-btn"
                  aria-pressed={effectiveMode === 'split'}
                  onClick={() => setMode('split')}
                >
                  <Columns2 size={14} strokeWidth={1.75} aria-hidden />
                  <span>分栏</span>
                </button>
              )}
            </div>
          )}

          <div className="wft-quick-tools" role="group" aria-label="阅读器工具">
            <IconButton
              size="sm"
              label="查找"
              title="查找（Ctrl+F）"
              aria-pressed={findOpen}
              icon={<Search size={16} strokeWidth={1.75} />}
              onClick={() => {
                if (findOpen) setFindOpen(false);
                else openFindBar();
              }}
            />
            {showSource && (
              <IconButton
                size="sm"
                label="自动换行"
                title="自动换行（Alt+Z）"
                aria-pressed={wordWrap}
                icon={<WrapText size={16} strokeWidth={1.75} />}
                onClick={toggleWordWrap}
              />
            )}
            <IconButton
              size="sm"
              label={copiedContent ? '已复制内容' : '复制内容'}
              icon={copiedContent ? <Check size={16} strokeWidth={1.75} /> : <Copy size={16} strokeWidth={1.75} />}
              onClick={() => void handleCopyAll()}
            />
            <IconButton
              size="sm"
              label={copiedPath ? '已复制路径' : '复制路径'}
              icon={copiedPath ? <Check size={16} strokeWidth={1.75} /> : <Link2 size={16} strokeWidth={1.75} />}
              onClick={() => void handleCopyRelativePath()}
            />
          </div>
        </div>

        <FileQuoteAction
          snapshot={snapshot}
          body={showSource || svg || notebook ? source : body}
          text={showSource ? sourceQuote : csv ? tableText : svg || notebook ? sourceQuote : displayText}
          place={
            showSource
              ? sourcePlace
              : svg || notebook
                ? `${previewPlace} · ${sourcePlace}`
                : previewPlace
          }
          onQuote={onQuote}
          disabled={disabled}
        />
      </div>

      {findOpen && (
        <div className="wft-find-bar" role="search" aria-label="文件内查找">
          <div className="wft-find-input-wrap">
            <Search size={14} strokeWidth={1.75} className="wft-find-icon" aria-hidden />
            <input
              ref={findInputRef}
              type="text"
              className="wft-find-input"
              aria-label="查找"
              placeholder="查找…"
              value={findQuery}
              onChange={event => setFindQuery(event.target.value)}
              onKeyDown={event => {
                if (composingKey(event, false)) return;
                if (event.key === 'Escape') {
                  event.preventDefault();
                  event.stopPropagation();
                  setFindOpen(false);
                  source.current?.focus();
                } else if (event.key === 'Enter') {
                  event.preventDefault();
                  stepMatch(event.shiftKey ? -1 : 1);
                } else if (event.key === 'ArrowDown') {
                  event.preventDefault();
                  stepMatch(1);
                } else if (event.key === 'ArrowUp') {
                  event.preventDefault();
                  stepMatch(-1);
                }
              }}
            />
          </div>
          <button
            type="button"
            className="wft-find-btn"
            aria-label="区分大小写"
            title="区分大小写"
            aria-pressed={findCaseSensitive}
            onClick={() => setFindCaseSensitive(v => !v)}
          >
            <CaseSensitive size={16} strokeWidth={1.75} aria-hidden />
          </button>
          <span className="wft-find-count tabular-nums" role="status" aria-live="polite">
            {findQuery
              ? findMatches.length > 0
                ? `${safeMatchIndex + 1}/${findMatches.length}${findMatches.length >= MAX_FIND_MATCHES ? '+' : ''}`
                : '0/0'
              : ''}
          </span>
          <button
            type="button"
            className="wft-find-btn"
            aria-label="上一个匹配"
            title="上一个匹配（Shift+Enter）"
            disabled={findMatches.length === 0}
            onClick={() => stepMatch(-1)}
          >
            <ArrowUp size={16} strokeWidth={1.75} aria-hidden />
          </button>
          <button
            type="button"
            className="wft-find-btn"
            aria-label="下一个匹配"
            title="下一个匹配（Enter）"
            disabled={findMatches.length === 0}
            onClick={() => stepMatch(1)}
          >
            <ArrowDown size={16} strokeWidth={1.75} aria-hidden />
          </button>
          <button
            type="button"
            className="wft-find-btn"
            aria-label="关闭查找"
            title="关闭查找（Esc）"
            onClick={() => {
              setFindOpen(false);
              source.current?.focus();
            }}
          >
            <X size={16} strokeWidth={1.75} aria-hidden />
          </button>
        </div>
      )}

      {lineError && (
        <Notice
          compact
          tone="warning"
          action={
            <Button size="sm" variant="quiet" onClick={() => navigate(1)}>
              从头阅读
            </Button>
          }
        >
          指定的行号超出文件范围（共 {windowData.total} 行）。
        </Notice>
      )}

      {effectiveMode === 'split' && markdown ? (
        <div className="workspace-md-split">
          <div className="workspace-md-split-source">{renderSourceBlock()}</div>
          <div
            ref={splitPreviewRef}
            className="workspace-md-split-preview material-markdown"
            tabIndex={0}
            aria-label={`${snapshot.file_name} Markdown 预览`}
            onScroll={handlePreviewSplitScroll}
          >
            {truncated && (
              <Notice compact tone="info">
                只显示了文件开头部分。
              </Notice>
            )}
            <AssistantText text={displayText} actions={false} />
          </div>
        </div>
      ) : effectiveMode === 'source' ? (
        renderSourceBlock()
      ) : (
        <>
          {truncated && !svg && !notebook && (
            <Notice compact tone="info">
              只显示了文件开头部分。
            </Notice>
          )}
          {svg ? (
            <StaticSvg source={text} title={snapshot.file_name} />
          ) : notebook ? (
            <StaticNotebook text={text} title={snapshot.file_name} />
          ) : csv && table ? (
            <div className="material-result-table">
              <div className="material-table-summary">
                <Table2 size={14} strokeWidth={1.75} />
                <span>
                  {table.rows.length} 条记录 · {table.columnCount} 列
                  {table.more ? ' · 后续记录见源码' : ''}
                  {columns < table.columnCount ? ' · 仅显示前 60 列' : ''}
                </span>
              </div>
              {table.error && (
                <Notice compact tone="warning">
                  {table.error}
                </Notice>
              )}
              <div
                ref={body}
                className="material-table-scroll"
                tabIndex={0}
                role="region"
                aria-label={`${snapshot.file_name} 数据表`}
              >
                <table>
                  <thead>
                    <tr>
                      {Array.from({ length: columns }, (_, index) => (
                        <th key={index} scope="col">
                          {table.header[index] || `列 ${index + 1}`}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {table.rows.map((row, rowIndex) => (
                      <tr key={rowIndex}>
                        {Array.from({ length: columns }, (_, index) => (
                          <td key={index}>{row[index] ?? ''}</td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          ) : (
            <div ref={body} className="material-markdown">
              <AssistantText text={displayText} actions={false} />
            </div>
          )}
        </>
      )}
    </section>
  );
}
