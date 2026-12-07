import { Fragment, memo, useMemo, useState, type ComponentPropsWithoutRef } from 'react';
import type { ExtraProps } from 'react-markdown';
import type { Code, Nodes, Root } from 'mdast';
import { ChevronDown, ChevronUp, WrapText } from 'lucide-react';
import { Hint } from '../ui/Hint';
import MessageActions from './MessageActions';
import MermaidDiagram from './MermaidDiagram';
import { highlightCode, normalizeLanguage, tokenClassName, type HighlightLine, type SupportedLanguage } from './syntaxHighlight';

const COLLAPSE_LINE_THRESHOLD = 40;
const MAX_HIGHLIGHT_CACHE_ENTRIES = 200;
const MAX_HIGHLIGHT_CACHE_ENTRY_CHARS = 24_000;
const MAX_HIGHLIGHT_CACHE_TOTAL_CHARS = 500_000;

const highlightCache = new Map<string, { lines: HighlightLine[]; chars: number }>();
let highlightCacheChars = 0;

function getCachedHighlight(text: string, language: string | undefined, supportedLanguage: SupportedLanguage): HighlightLine[] {
  if (text.length > MAX_HIGHLIGHT_CACHE_ENTRY_CHARS) {
    return highlightCode(text, language);
  }
  const cacheKey = `${supportedLanguage}\0${text}`;
  const cached = highlightCache.get(cacheKey);
  if (cached) {
    highlightCache.delete(cacheKey);
    highlightCache.set(cacheKey, cached);
    return cached.lines;
  }
  const lines = highlightCode(text, language);
  const entryChars = text.length;
  while (
    highlightCache.size >= MAX_HIGHLIGHT_CACHE_ENTRIES
    || (highlightCache.size > 0 && highlightCacheChars + entryChars > MAX_HIGHLIGHT_CACHE_TOTAL_CHARS)
  ) {
    const oldestKey = highlightCache.keys().next().value;
    if (oldestKey === undefined) break;
    const oldest = highlightCache.get(oldestKey);
    highlightCache.delete(oldestKey);
    if (oldest) highlightCacheChars -= oldest.chars;
  }
  highlightCache.set(cacheKey, { lines, chars: entryChars });
  highlightCacheChars += entryChars;
  return lines;
}

type ExtractedCodeMeta =
  | { isCode: false }
  | { isCode: true; text: string; classNames: string[]; codeClassName: string | undefined; language: string | undefined; pureText: boolean };

function extractCodeMeta(node: ExtraProps['node']): ExtractedCodeMeta {
  const code = node?.children.find(child => child.type === 'element' && child.tagName === 'code');
  if (code?.type !== 'element') return { isCode: false };
  const pureText = code.children.every(child => child.type === 'text');
  const text = code.children.map(child => (child.type === 'text' ? child.value : '')).join('');
  const rawClassName = code.properties?.className;
  const classNames: string[] = Array.isArray(rawClassName) ? rawClassName.map(String) : [];
  const language = classNames.find(name => name.startsWith('language-'))?.slice(9);
  const codeClassName = classNames.length ? classNames.join(' ') : undefined;
  return { isCode: true, text, classNames, codeClassName, language, pureText };
}

/** Markdown removes container indentation; retain the code's real final line ending instead of inventing one. */
function fencedText(node: Code, source: string, quotes: number) {
  const start = node.position?.start.offset; const end = node.position?.end.offset;
  if (start === undefined || end === undefined) return null;
  const raw = source.slice(start, end);
  const opening = /^(`{3,}|~{3,})[^\r\n]*(?:\r\n|\r|\n)/.exec(raw);
  if (!opening) return /^(`{3,}|~{3,})/.test(raw) ? node.value : null;
  const body = raw.slice(opening[0].length);
  const lastLine = /[^\r\n]*$/.exec(body)![0];
  let closing = lastLine;
  for (let index = 0; index < quotes; index++) closing = closing.replace(/^[\t ]*>[\t ]?/, '');
  const closed = new RegExp(`^[\\t ]*${opening[1][0]}{${opening[1].length},}[\\t ]*$`).test(closing);
  const content = closed ? body.slice(0, body.length - lastLine.length) : body;
  const ending = /(\r\n|\r|\n)$/.exec(content)?.[0]
    ?? (!closed ? /^(\r\n|\r|\n)/.exec(source.slice(end))?.[0] : undefined);
  return node.value + (ending ?? '');
}

/** Keep parser-recognized code text exact, including CRLF and incomplete streamed fences. Inline code is untouched. */
export function remarkCodeSource() {
  return (tree: Root, file: { value: unknown }) => {
    const source = String(file.value);
    function visit(node: Nodes, quotes = 0) {
      if (node.type === 'code') {
        const text = fencedText(node, source, quotes);
        if (text !== null) node.data = { ...node.data, hChildren: [{ type: 'text', value: text }] };
      } else if ('children' in node) {
        for (const child of node.children) visit(child, quotes + (node.type === 'blockquote' ? 1 : 0));
      }
    }
    visit(tree);
  };
}

function countLogicalLines(text: string): number {
  if (!text) return 0;
  const withoutFinalBreak = text.endsWith('\r\n')
    ? text.slice(0, -2)
    : text.endsWith('\n') || text.endsWith('\r')
      ? text.slice(0, -1)
      : text;
  if (!withoutFinalBreak) return 1;
  return withoutFinalBreak.split('\n').length;
}

type MarkdownCodeBlockProps = ComponentPropsWithoutRef<'pre'> & ExtraProps;

function areCodeBlockPropsEqual(prev: MarkdownCodeBlockProps, next: MarkdownCodeBlockProps): boolean {
  const prevMeta = extractCodeMeta(prev.node);
  const nextMeta = extractCodeMeta(next.node);
  if (!prevMeta.isCode || !nextMeta.isCode) {
    if (prev.children !== next.children || prev.node !== next.node) return false;
  } else {
    if (
      prevMeta.text !== nextMeta.text
      || prevMeta.codeClassName !== nextMeta.codeClassName
      || (!prevMeta.pureText && prev.children !== next.children)
      || (!nextMeta.pureText && prev.children !== next.children)
    ) {
      return false;
    }
  }
  const prevKeys = Object.keys(prev) as (keyof MarkdownCodeBlockProps)[];
  const nextKeys = Object.keys(next) as (keyof MarkdownCodeBlockProps)[];
  let prevExtraCount = 0;
  for (const key of prevKeys) {
    if (key === 'children' || key === 'node') continue;
    prevExtraCount += 1;
    if (!Object.is(prev[key], next[key])) return false;
  }
  let nextExtraCount = 0;
  for (const key of nextKeys) {
    if (key === 'children' || key === 'node') continue;
    nextExtraCount += 1;
  }
  return prevExtraCount === nextExtraCount;
}

/** A block's copy control reads its parsed text only; Markdown fences and toolbar content never enter the clipboard. */
function MarkdownCodeBlockInner({ children, node, ...props }: MarkdownCodeBlockProps) {
  const [wrapped, setWrapped] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const meta = extractCodeMeta(node);
  const text = meta.isCode ? meta.text : '';
  const language = meta.isCode ? meta.language : undefined;
  const supportedLanguage = useMemo(() => normalizeLanguage(language), [language]);
  const highlightedLines = useMemo(
    () => (supportedLanguage && text ? getCachedHighlight(text, language, supportedLanguage) : null),
    [supportedLanguage, text, language],
  );
  const lineCount = useMemo(() => countLogicalLines(text), [text]);

  if (!meta.isCode) return <pre {...props}>{children}</pre>;
  if (language?.toLowerCase() === 'mermaid') return <MermaidDiagram source={text}/>;

  const collapsible = lineCount > COLLAPSE_LINE_THRESHOLD;
  const isCollapsed = collapsible && !expanded;
  const wrapLabel = wrapped ? '取消自动换行' : '自动换行';
  const collapseLabel = expanded ? '收起长代码块' : `展开全部 ${lineCount} 行`;
  const codeClassName = meta.codeClassName;

  return <div
    className="message-code-block"
    data-wrap={wrapped ? 'true' : 'false'}
    data-collapsed={isCollapsed ? 'true' : 'false'}
  >
    <div className="message-code-header message-code-toolbar" data-has-lang={language ? 'true' : 'false'}>
      {language && <span className="message-code-lang">{language}</span>}
      {lineCount > 0 && <span className="message-code-lines" aria-label={`共 ${lineCount} 行`}>{lineCount} 行</span>}
      <div className="message-code-actions">
        {collapsible && (
          <Hint label={collapseLabel} side="top">
            <button
              type="button"
              className="message-code-collapse"
              aria-label={collapseLabel}
              aria-expanded={expanded}
              onClick={() => setExpanded(value => !value)}
            >
              {expanded ? <ChevronUp size={16} aria-hidden/> : <ChevronDown size={16} aria-hidden/>}
            </button>
          </Hint>
        )}
        <Hint label={wrapLabel} side="top">
          <button
            type="button"
            className="message-code-wrap"
            aria-label={wrapLabel}
            aria-pressed={wrapped}
            onClick={() => setWrapped(value => !value)}
          >
            <WrapText size={16} aria-hidden/>
          </button>
        </Hint>
        <MessageActions text={text} label="复制代码" allowEmpty plainCopy={false}/>
      </div>
    </div>
    <pre {...props} tabIndex={0} aria-label={language ? `${language} 代码` : '代码块'}>
      {highlightedLines ? (
        <code className={codeClassName}>
          {highlightedLines.map((line, lineIndex) => (
            <Fragment key={lineIndex}>
              {lineIndex > 0 && '\n'}
              {line.map((token, tokenIndex) => {
                const cls = tokenClassName(token.kind);
                return cls
                  ? <span key={tokenIndex} className={cls}>{token.text}</span>
                  : <Fragment key={tokenIndex}>{token.text}</Fragment>;
              })}
            </Fragment>
          ))}
        </code>
      ) : children}
    </pre>
    {collapsible && (
      <button
        type="button"
        className="message-code-expand-footer"
        aria-expanded={expanded}
        onClick={() => setExpanded(value => !value)}
      >
        {expanded ? <ChevronUp size={12} aria-hidden/> : <ChevronDown size={12} aria-hidden/>}
        <span>{expanded ? '收起代码' : `展开全部 ${lineCount} 行`}</span>
      </button>
    )}
  </div>;
}

const MarkdownCodeBlock = memo(MarkdownCodeBlockInner, areCodeBlockPropsEqual);
export default MarkdownCodeBlock;
