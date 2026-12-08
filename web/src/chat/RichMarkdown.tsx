import { Fragment, memo, useMemo, type ComponentProps, type ReactNode } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import type { Nodes, Root } from 'mdast';
import remarkGfm from 'remark-gfm';
import remarkMath from 'remark-math';
import rehypeKatex from 'rehype-katex';
import remarkLatexMath from './remarkLatexMath';
import { markdownUrl } from './markdownLinks';
import MarkdownLink from './MarkdownLink';
import MarkdownCodeBlock, { remarkCodeSource } from './MarkdownCodeBlock';
import MarkdownTableBlock from './MarkdownTableBlock';
import ConversationRefChip from './ConversationRefChip';
import LabContractChip from './LabContractChip';
import {
  normalizeConversationId,
  parseConversationUri,
  splitTextWithConversationIds,
} from './conversationRefs';
import {
  buildLabContractUri,
  classifyLabContractToken,
  mayContainLabContract,
  parseLabContractUri,
  splitTextWithLabContracts,
  statusMeta,
} from './labContractRefs';

const SKIP_MD_NODES = new Set([
  'code',
  'math',
  'inlineMath',
  'html',
  'link',
  'linkReference',
  'definition',
  'image',
  'imageReference',
]);

/**
 * Upgrades standalone PrismLab conversation IDs in prose and single-ID inline code spans
 * into `prismlab://conversation/<id>` links without touching fenced code blocks, math, or URLs.
 */
function remarkConversationRefs() {
  return (tree: Root) => {
    function visit(node: Nodes) {
      if (SKIP_MD_NODES.has(node.type) || !('children' in node) || !Array.isArray(node.children)) {
        return;
      }
      let mutated = false;
      const nextChildren: Nodes[] = [];

      for (const child of node.children) {
        if (child.type === 'inlineCode') {
          const normalized = normalizeConversationId(child.value);
          if (normalized) {
            mutated = true;
            nextChildren.push({
              type: 'link',
              url: `prismlab://conversation/${normalized}`,
              children: [{ type: 'text', value: child.value.trim() }],
            });
            continue;
          }
          nextChildren.push(child);
          continue;
        }
        if (child.type === 'text') {
          const lower = child.value.toLowerCase();
          if (lower.includes('pl-c-') || lower.includes('conversation-')) {
            const segments = splitTextWithConversationIds(child.value);
            if (segments.some(segment => segment.kind === 'conversation_id')) {
              mutated = true;
              for (const segment of segments) {
                if (segment.kind === 'text') {
                  nextChildren.push({ type: 'text', value: segment.value });
                } else {
                  nextChildren.push({
                    type: 'link',
                    url: `prismlab://conversation/${segment.id}`,
                    children: [{ type: 'text', value: segment.raw }],
                  });
                }
              }
              continue;
            }
          }
          nextChildren.push(child);
          continue;
        }
        visit(child);
        nextChildren.push(child);
      }

      if (mutated) {
        (node as { children: Nodes[] }).children = nextChildren;
      }
    }
    visit(tree);
  };
}

/**
 * Upgrades standalone PrismLab contract IDs (`task-*`, `run-*`, `auto-<runtime>`,
 * `instance-*`, `approval-*`, `question-*`, `sub-*`, `mat-*`, `call-turn-*`) and
 * labelled contract statuses in prose or single-token inline code into
 * `prismlab://contract/<kind>/<id>` links without touching fenced code, math, or URLs.
 */
function remarkLabContractRefs() {
  return (tree: Root) => {
    function visit(node: Nodes) {
      if (SKIP_MD_NODES.has(node.type) || !('children' in node) || !Array.isArray(node.children)) {
        return;
      }
      let mutated = false;
      const nextChildren: Nodes[] = [];
      let prevEndedWithStatusLabel = false;

      for (const child of node.children) {
        if (child.type === 'inlineCode') {
          const rawCode = child.value.trim();
          const ref = classifyLabContractToken(rawCode)
            ?? (prevEndedWithStatusLabel && statusMeta(rawCode)
              ? { kind: 'status' as const, id: rawCode.toLowerCase() }
              : null);
          prevEndedWithStatusLabel = false;
          if (ref) {
            mutated = true;
            nextChildren.push({
              type: 'link',
              url: buildLabContractUri(ref),
              children: [{ type: 'text', value: rawCode }],
            });
            continue;
          }
          nextChildren.push(child);
          continue;
        }
        if (child.type === 'text') {
          prevEndedWithStatusLabel = /(?:状态|当前状态|任务状态|运行状态|status)\s*[:：]\s*$/i.test(child.value);
          if (mayContainLabContract(child.value)) {
            const segments = splitTextWithLabContracts(child.value);
            if (segments.some(segment => segment.kind === 'contract')) {
              mutated = true;
              for (const segment of segments) {
                if (segment.kind === 'text') {
                  nextChildren.push({ type: 'text', value: segment.value });
                } else {
                  nextChildren.push({
                    type: 'link',
                    url: buildLabContractUri(segment.ref),
                    children: [{ type: 'text', value: segment.raw }],
                  });
                }
              }
              continue;
            }
          }
          nextChildren.push(child);
          continue;
        }
        prevEndedWithStatusLabel = false;
        visit(child);
        nextChildren.push(child);
      }

      if (mutated) {
        (node as { children: Nodes[] }).children = nextChildren;
      }
    }
    visit(tree);
  };
}

function richMarkdownUrl(value: string) {
  const conversationId = parseConversationUri(value);
  if (conversationId) return `prismlab://conversation/${conversationId}`;
  const contract = parseLabContractUri(value);
  if (contract) return buildLabContractUri(contract);
  return markdownUrl(value);
}

function RichMarkdownLink({ href, children }: { href?: string; children?: ReactNode }) {
  const conversationId = href ? parseConversationUri(href) : null;
  if (conversationId) {
    return <ConversationRefChip conversationId={conversationId} inline />;
  }
  const contract = href ? parseLabContractUri(href) : null;
  if (contract) {
    return <LabContractChip kind={contract.kind} id={contract.id} />;
  }
  return <MarkdownLink href={href}>{children}</MarkdownLink>;
}

const COMPONENTS: Components = {
  a: RichMarkdownLink,
  img: ({ alt }) => <span className="message-image-reference">[图片{alt ? `：${alt}` : ''}]</span>,
  pre: MarkdownCodeBlock,
  table: MarkdownTableBlock,
};
const MATH_OPTIONS = { trust: false, output: 'mathml' as const, strict: 'ignore' as const, throwOnError: false, maxExpand: 1000, maxSize: 20 };
const REMARK_PLUGINS: ComponentProps<typeof ReactMarkdown>['remarkPlugins'] = [
  remarkGfm,
  remarkMath,
  remarkLatexMath,
  remarkCodeSource,
  remarkConversationRefs,
  remarkLabContractRefs,
];
const REHYPE_PLUGINS: ComponentProps<typeof ReactMarkdown>['rehypePlugins'] = [
  [rehypeKatex, MATH_OPTIONS],
];

const BLOCK_SPLIT_MIN_CHARS = 384;
const FOOTNOTE_RE = /\[\^[^\]\s]+\]/;
const LINK_REF_DEF_RE = /^[ \t]{0,3}\[[^\]\n]+\]:[ \t]*\S/m;
const FENCE_OPEN_RE = /^[ ]{0,3}(`{3,}|~{3,})(.*)$/;
const LIST_FENCE_OPEN_RE = /^[ \t]*(`{3,}|~{3,})(.*)$/;
const LIST_ITEM_RE = /^[ ]{0,3}(?:[-*+]|\d{1,9}[.)])(?:[ \t]|$)/;
const INDENTED_LIST_CONT_RE = /^(?:[ ]{2,}|\t)/;
const INDENTED_CODE_RE = /^(?: {4}|\t)/;

function countUnescapedDoubleDollars(line: string): number {
  let count = 0;
  let inBackticks = 0;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line.charCodeAt(i);
    if (ch === 92 /* \ */ && inBackticks === 0) {
      i += 1;
      continue;
    }
    if (ch === 96 /* ` */) {
      let run = 1;
      while (i + run < line.length && line.charCodeAt(i + run) === 96) run += 1;
      if (inBackticks === 0) inBackticks = run;
      else if (inBackticks === run) inBackticks = 0;
      i += run - 1;
      continue;
    }
    if (inBackticks === 0 && ch === 36 /* $ */ && line.charCodeAt(i + 1) === 36) {
      count += 1;
      i += 1;
    }
  }
  return count;
}

function isClosingFenceLine(line: string, fenceChar: '`' | '~', fenceLen: number, allowIndent: boolean): boolean {
  let idx = 0;
  const maxIndent = allowIndent ? line.length : 3;
  while (idx < line.length && idx < maxIndent && (line.charCodeAt(idx) === 32 || (allowIndent && line.charCodeAt(idx) === 9))) {
    idx += 1;
  }
  const targetCode = fenceChar.charCodeAt(0);
  let run = 0;
  while (idx + run < line.length && line.charCodeAt(idx + run) === targetCode) run += 1;
  if (run < fenceLen) return false;
  for (let rest = idx + run; rest < line.length; rest += 1) {
    const code = line.charCodeAt(rest);
    if (code !== 32 && code !== 9) return false;
  }
  return true;
}

/**
 * Splits long markdown into stable top-level blocks separated by blank lines outside open code fences,
 * display math (`$$`), lists, and indented code blocks. Falls back to single-pass rendering when short
 * or when cross-block link references / footnotes are present so rendered HTML stays 100% identical.
 */
function splitStableMarkdownBlocks(text: string): string[] | null {
  if (text.length < BLOCK_SPLIT_MIN_CHARS) return null;
  if (!text.includes('\n\n') && !text.includes('\r\n\r\n')) return null;
  if (FOOTNOTE_RE.test(text) || LINK_REF_DEF_RE.test(text)) return null;

  const blocks: string[] = [];
  let fenceChar: '`' | '~' | null = null;
  let fenceLen = 0;
  let inDollarMath = false;
  let inListContext = false;
  let inIndentedCode = false;
  let blockStart = -1;
  let lastNonBlankEnd = -1;
  let pendingBlank = false;

  const len = text.length;
  let pos = 0;
  while (pos < len) {
    const nl = text.indexOf('\n', pos);
    const lineEnd = nl === -1 ? len : nl + 1;
    const contentEnd = nl === -1
      ? len
      : (nl > pos && text.charCodeAt(nl - 1) === 13 ? nl - 1 : nl);
    const rawLine = text.slice(pos, contentEnd);

    let isBlank = true;
    for (let i = 0; i < rawLine.length; i += 1) {
      const code = rawLine.charCodeAt(i);
      if (code !== 32 && code !== 9) { isBlank = false; break; }
    }

    if (isBlank) {
      if (blockStart !== -1 && fenceChar === null && !inDollarMath) {
        pendingBlank = true;
      }
      pos = lineEnd;
      continue;
    }

    if (pendingBlank) {
      const continuesList = inListContext && (LIST_ITEM_RE.test(rawLine) || INDENTED_LIST_CONT_RE.test(rawLine));
      const continuesIndentedCode = inIndentedCode && INDENTED_CODE_RE.test(rawLine);
      if (!continuesList && !continuesIndentedCode) {
        blocks.push(text.slice(blockStart, lastNonBlankEnd));
        blockStart = pos;
        inListContext = false;
        inIndentedCode = false;
      }
      pendingBlank = false;
    }

    if (blockStart === -1) {
      blockStart = pos;
    }
    lastNonBlankEnd = lineEnd;

    if (fenceChar !== null) {
      if (isClosingFenceLine(rawLine, fenceChar, fenceLen, inListContext)) {
        fenceChar = null;
        fenceLen = 0;
      }
    } else if (inDollarMath) {
      if (countUnescapedDoubleDollars(rawLine) % 2 === 1) {
        inDollarMath = false;
      }
    } else {
      let openedFence = false;
      if (!inIndentedCode) {
        const fenceMatch = (inListContext ? LIST_FENCE_OPEN_RE : FENCE_OPEN_RE).exec(rawLine);
        if (fenceMatch && !(fenceMatch[1][0] === '`' && fenceMatch[2].includes('`'))) {
          fenceChar = fenceMatch[1][0] as '`' | '~';
          fenceLen = fenceMatch[1].length;
          openedFence = true;
        }
      }
      if (!openedFence) {
        if (countUnescapedDoubleDollars(rawLine) % 2 === 1) {
          inDollarMath = true;
        } else if (LIST_ITEM_RE.test(rawLine)) {
          inListContext = true;
          inIndentedCode = false;
        } else if (pos === blockStart && INDENTED_CODE_RE.test(rawLine)) {
          inIndentedCode = true;
        }
      }
    }

    pos = lineEnd;
  }

  if (blockStart !== -1) {
    blocks.push(text.slice(blockStart, len));
  }
  return blocks.length > 1 ? blocks : null;
}

const FrozenMarkdownBlock = memo(function FrozenMarkdownBlock({ text }: { text: string }) {
  return (
    <ReactMarkdown
      remarkPlugins={REMARK_PLUGINS}
      rehypePlugins={REHYPE_PLUGINS}
      urlTransform={richMarkdownUrl}
      components={COMPONENTS}
    >
      {text}
    </ReactMarkdown>
  );
});

/** Shared local Markdown, math and code rules; raw HTML and automatic remote media stay disabled. */
const RichMarkdown = memo(function RichMarkdown({ text }: { text: string }) {
  const blocks = useMemo(() => splitStableMarkdownBlocks(text), [text]);
  if (!blocks) {
    return <FrozenMarkdownBlock text={text} />;
  }
  return (
    <>
      {blocks.map((block, index) => (
        <Fragment key={index}>
          <FrozenMarkdownBlock text={block} />
        </Fragment>
      ))}
    </>
  );
});

export default RichMarkdown;
