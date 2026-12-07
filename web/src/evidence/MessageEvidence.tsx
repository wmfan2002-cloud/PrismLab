import {
  Fragment,
  createContext,
  useCallback,
  useContext,
  useMemo,
  useSyncExternalStore,
  type ReactNode,
} from 'react';
import { BookOpenText } from 'lucide-react';
import { useEvidenceContext, type ObservedMaterialMeta } from './context';
import {
  PdfEvidenceChip,
  isEvidenceAnchorStale,
  pdfEvidenceAnchorFromReference,
} from './PdfEvidenceChip';
import {
  getObservedMaterialMeta,
  maxMaterialVersion,
  useObservedMaterialMeta,
} from './readerEvidence';
import { evidenceKey, evidenceLocationLabel, type MaterialEvidenceRef } from './types';

export type MessageEvidenceProps = {
  values?: MaterialEvidenceRef[];
  /** Optional override map of known titles and latest versions keyed by `material_id`. */
  materialMeta?: Readonly<Record<string, ObservedMaterialMeta>>;
  /** Optional controlled active citation key (`evidenceKey(ref)`) for bidirectional hover/focus linking. */
  activeCitationKey?: string | null;
  /** Optional controlled callback notified when a chip is hovered or focused. */
  onActiveCitationChange?: (key: string | null) => void;
};

type ResolvedDisplayMeta = {
  title: string;
  currentMaterialVersion?: string;
  quote?: string;
};

type CitationStore = {
  getSnapshot: () => string | null;
  subscribe: (listener: () => void) => () => void;
  setHover: (key: string) => void;
  clearHover: (key: string) => void;
  setFocus: (key: string) => void;
  clearFocus: (key: string) => void;
};

function createCitationStore(): CitationStore {
  let hoveredKey: string | null = null;
  let focusedKey: string | null = null;
  let activeKey: string | null = null;
  const listeners = new Set<() => void>();

  const emit = () => {
    const next = hoveredKey ?? focusedKey;
    if (next === activeKey) return;
    activeKey = next;
    for (const listener of listeners) listener();
  };

  return {
    getSnapshot: () => activeKey,
    subscribe: listener => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    setHover: key => {
      hoveredKey = key;
      emit();
    },
    clearHover: key => {
      if (hoveredKey === key) {
        hoveredKey = null;
        emit();
      }
    },
    setFocus: key => {
      focusedKey = key;
      emit();
    },
    clearFocus: key => {
      if (focusedKey === key) {
        focusedKey = null;
        emit();
      }
    },
  };
}

const CitationScopeContext = createContext<CitationStore | null>(null);
const fallbackStoreByRefs = new WeakMap<readonly MaterialEvidenceRef[], CitationStore>();
const EMPTY_STORE = createCitationStore();

function getFallbackStore(refs?: readonly MaterialEvidenceRef[]): CitationStore {
  if (!refs) return EMPTY_STORE;
  let store = fallbackStoreByRefs.get(refs);
  if (!store) {
    store = createCitationStore();
    fallbackStoreByRefs.set(refs, store);
  }
  return store;
}

/**
 * Optional scoped container linking one `<MessageInlineCitationText>` with its `<MessageEvidence>` strip
 * even when callers pass separately derived `evidenceRefs` arrays.
 */
export function CitedAnswerGroup({ children }: { children: ReactNode }) {
  const store = useMemo(() => createCitationStore(), []);
  return <CitationScopeContext.Provider value={store}>{children}</CitationScopeContext.Provider>;
}

function useCitationLinkState(
  refs: readonly MaterialEvidenceRef[] | undefined,
  controlledActiveKey?: string | null,
  onControlledChange?: (key: string | null) => void,
) {
  const contextStore = useContext(CitationScopeContext);
  const store = useMemo(
    () => contextStore ?? getFallbackStore(refs),
    [contextStore, refs],
  );
  const storeActiveKey = useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    store.getSnapshot,
  );
  const isControlled = controlledActiveKey !== undefined;
  const activeKey = isControlled ? controlledActiveKey : storeActiveKey;

  const enterCitation = useCallback(
    (key: string) => {
      if (isControlled) onControlledChange?.(key);
      else store.setHover(key);
    },
    [isControlled, onControlledChange, store],
  );

  const leaveCitation = useCallback(
    (key: string) => {
      if (isControlled) onControlledChange?.(null);
      else store.clearHover(key);
    },
    [isControlled, onControlledChange, store],
  );

  const focusCitation = useCallback(
    (key: string) => {
      if (isControlled) onControlledChange?.(key);
      else store.setFocus(key);
    },
    [isControlled, onControlledChange, store],
  );

  const blurCitation = useCallback(
    (key: string) => {
      if (isControlled) onControlledChange?.(null);
      else store.clearFocus(key);
    },
    [isControlled, onControlledChange, store],
  );

  return {
    activeKey,
    enterCitation,
    leaveCitation,
    focusCitation,
    blurCitation,
  };
}

function useResolvedEvidenceMeta(
  values: readonly MaterialEvidenceRef[] | undefined,
  explicitMeta?: Readonly<Record<string, ObservedMaterialMeta>>,
) {
  const context = useEvidenceContext();
  const observed = useObservedMaterialMeta();

  return useMemo(() => {
    const byKey = new Map<string, ResolvedDisplayMeta>();
    if (!values?.length) return byKey;

    const latestByScope = new Map<string, string>();
    const titleByScope = new Map<string, string>();
    const quoteByKey = new Map<string, string>();

    const scopeOf = (ref: MaterialEvidenceRef) =>
      `${ref.owner.project_id}\0${ref.owner.conversation_id}\0${ref.material.material_id}`;

    const recordVersion = (ref: MaterialEvidenceRef, version?: string) => {
      const scope = scopeOf(ref);
      const next = maxMaterialVersion(latestByScope.get(scope), version);
      if (next) latestByScope.set(scope, next);
    };

    for (const draft of context?.drafts ?? []) {
      const scope = scopeOf(draft.reference);
      recordVersion(draft.reference, draft.reference.material.version);
      if (draft.title.trim() && !titleByScope.has(scope)) titleByScope.set(scope, draft.title.trim());
      if (draft.preview.trim()) quoteByKey.set(evidenceKey(draft.reference), draft.preview);
    }
    for (const cited of context?.cited ?? []) {
      recordVersion(cited, cited.material.version);
    }
    for (const ref of values) {
      recordVersion(ref, ref.material.version);
      const obs = getObservedMaterialMeta(observed, ref.owner, ref.material.material_id);
      if (obs?.latestVersion) recordVersion(ref, obs.latestVersion);
      if (obs?.title) titleByScope.set(scopeOf(ref), obs.title);

      const ctxMeta = context?.materialMeta?.[ref.material.material_id];
      if (ctxMeta?.latestVersion) recordVersion(ref, ctxMeta.latestVersion);
      if (ctxMeta?.title) titleByScope.set(scopeOf(ref), ctxMeta.title);

      const propMeta = explicitMeta?.[ref.material.material_id];
      if (propMeta?.latestVersion) recordVersion(ref, propMeta.latestVersion);
      if (propMeta?.title) titleByScope.set(scopeOf(ref), propMeta.title);
    }

    values.forEach((value, index) => {
      const key = evidenceKey(value);
      const scope = scopeOf(value);
      byKey.set(key, {
        title: titleByScope.get(scope) ?? `引用 ${index + 1}`,
        currentMaterialVersion: latestByScope.get(scope),
        quote: quoteByKey.get(key),
      });
    });

    return byKey;
  }, [values, context?.drafts, context?.cited, context?.materialMeta, observed, explicitMeta]);
}

export function MessageEvidence({
  values,
  materialMeta,
  activeCitationKey,
  onActiveCitationChange,
}: MessageEvidenceProps) {
  const context = useEvidenceContext();
  const displayMeta = useResolvedEvidenceMeta(values, materialMeta);
  const {
    activeKey,
    enterCitation,
    leaveCitation,
    focusCitation,
    blurCitation,
  } = useCitationLinkState(values, activeCitationKey, onActiveCitationChange);

  if (!values?.length) return null;
  const hasActiveLink = activeKey !== null && values.some(value => evidenceKey(value) === activeKey);

  return (
    <div className="message-evidence" aria-label="消息引用的资料">
      {values.map((value, index) => {
        const key = evidenceKey(value);
        const meta = displayMeta.get(key);
        const title = meta?.title ?? `引用 ${index + 1}`;
        const currentMaterialVersion = meta?.currentMaterialVersion;
        const active = hasActiveLink && activeKey === key;
        const dimmed = hasActiveLink && activeKey !== key;

        if (value.location.kind === 'pdf_page_text') {
          const anchor = pdfEvidenceAnchorFromReference(value, {
            title,
            currentMaterialVersion,
            quote: meta?.quote,
          });
          if (anchor) {
            return (
              <div
                key={key}
                className="message-evidence-source"
                data-citation-key={key}
                data-citation-active={active ? 'true' : undefined}
                data-citation-dimmed={dimmed ? 'true' : undefined}
                onMouseEnter={() => enterCitation(key)}
                onMouseLeave={() => leaveCitation(key)}
                onFocus={() => focusCitation(key)}
                onBlur={event => {
                  if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
                    blurCitation(key);
                  }
                }}
              >
                <PdfEvidenceChip
                  anchor={anchor}
                  disabled={!context}
                  onJumpToEvidence={() => context?.open(value)}
                />
              </div>
            );
          }
        }

        const stale = isEvidenceAnchorStale({
          materialVersion: value.material.version,
          currentMaterialVersion,
        });
        return (
          <button
            type="button"
            key={key}
            className="message-evidence-item"
            data-citation-key={key}
            data-citation-active={active ? 'true' : undefined}
            data-citation-dimmed={dimmed ? 'true' : undefined}
            data-stale={stale ? 'true' : undefined}
            onMouseEnter={() => enterCitation(key)}
            onMouseLeave={() => leaveCitation(key)}
            onFocus={() => focusCitation(key)}
            onBlur={() => blurCitation(key)}
            onClick={() => context?.open(value)}
            disabled={!context}
          >
            <BookOpenText size={14} aria-hidden="true" />
            <span>{title} · {evidenceLocationLabel(value)}</span>
            {stale && (
              <span
                className="pdf-evidence-chip-stale"
                title={`证据来自 v${value.material.version}，资料当前为 v${currentMaterialVersion}`}
              >
                基于旧版 v{value.material.version}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}

export type InlineCitationSegment =
  | { kind: 'text'; text: string }
  | { kind: 'citation'; raw: string; index: number; reference: MaterialEvidenceRef };

const INLINE_CITE_PATTERN = /\[cite:([^\]]+)\]/gu;

function matchInlineCitationToken(
  token: string,
  refs: readonly MaterialEvidenceRef[],
): { index: number; reference: MaterialEvidenceRef } | null {
  const trimmed = token.trim();
  if (!trimmed) return null;
  // 1-based index into `message.evidence_refs`, e.g. `[cite:1]`
  if (/^[1-9]\d*$/u.test(trimmed)) {
    const idx = Number(trimmed) - 1;
    if (idx >= 0 && idx < refs.length) {
      return { index: idx, reference: refs[idx] };
    }
    return null;
  }
  // Structured shorthand matching an attached PDF ref: `[cite:material_id#p4]` or `[cite:material_id@v2#p4]`
  const pdfMatch = /^([^@#\s]+)(?:@v?([1-9]\d*))?#p([1-9]\d*)$/iu.exec(trimmed);
  if (pdfMatch) {
    const [, materialId, version, pageStr] = pdfMatch;
    const page = Number(pageStr);
    const idx = refs.findIndex(
      ref => ref.material.material_id === materialId
        && (version === undefined || ref.material.version === version)
        && ref.location.kind === 'pdf_page_text'
        && ref.location.page === page,
    );
    if (idx >= 0) return { index: idx, reference: refs[idx] };
  }
  return null;
}

/**
 * Splits plain message text around verified `[cite:...]` markers that resolve to an attached `evidence_refs` item.
 * Unmatched or out-of-range markers stay literal text so unverified text can never masquerade as a source link.
 */
export function parseInlineCitations(
  text: string,
  refs?: readonly MaterialEvidenceRef[],
): InlineCitationSegment[] {
  if (!text || !refs?.length || !text.includes('[cite:')) {
    return [{ kind: 'text', text }];
  }
  const segments: InlineCitationSegment[] = [];
  let cursor = 0;
  let matchedAny = false;
  for (const match of text.matchAll(INLINE_CITE_PATTERN)) {
    const start = match.index ?? 0;
    const resolved = matchInlineCitationToken(match[1], refs);
    if (!resolved) continue;
    matchedAny = true;
    if (start > cursor) {
      segments.push({ kind: 'text', text: text.slice(cursor, start) });
    }
    segments.push({
      kind: 'citation',
      raw: match[0],
      index: resolved.index,
      reference: resolved.reference,
    });
    cursor = start + match[0].length;
  }
  if (!matchedAny) return [{ kind: 'text', text }];
  if (cursor < text.length) {
    segments.push({ kind: 'text', text: text.slice(cursor) });
  }
  return segments;
}

export function hasInlineCitations(
  text: string,
  refs?: readonly MaterialEvidenceRef[],
): boolean {
  if (!text || !refs?.length || !text.includes('[cite:')) return false;
  return parseInlineCitations(text, refs).some(segment => segment.kind === 'citation');
}

type ClausePiece =
  | { kind: 'text'; text: string }
  | { kind: 'citation'; segment: Extract<InlineCitationSegment, { kind: 'citation' }>; citationKey: string };

type CitationClause = {
  pieces: ClausePiece[];
  citationKeys: string[];
};

const TRAILING_PUNCT_CONTINUATION = /^([,.;:!?，。；：！？]+[^\S\r\n]*)(.*)$/su;

function splitTextIntoClauseChunks(text: string): { chunk: string; terminated: boolean }[] {
  const chunks: { chunk: string; terminated: boolean }[] = [];
  // Keep whole-period ASCII splits (`model. `) intact while splitting at actual sentence boundaries.
  const parts = text.split(/(?<=[。！？；;!?\n]|(?:\.(?=\s|$)))/u).filter(Boolean);
  if (!parts.length) return [{ chunk: text, terminated: false }];
  for (const part of parts) {
    const terminated = /(?:[。！？；;!?\n]|\.(?=\s|$))$/u.test(part);
    chunks.push({ chunk: part, terminated });
  }
  return chunks;
}

function buildCitationClauses(segments: readonly InlineCitationSegment[]): CitationClause[] {
  const clauses: CitationClause[] = [];
  let current: CitationClause = { pieces: [], citationKeys: [] };
  let justTerminated = false;

  const commit = () => {
    if (current.pieces.length > 0) clauses.push(current);
    current = { pieces: [], citationKeys: [] };
    justTerminated = false;
  };

  for (const segment of segments) {
    if (segment.kind === 'text') {
      let remaining = segment.text;
      // Attach immediate punctuation (e.g. " [cite:1]." or " [cite:1]，...") onto the citation's clause cleanly.
      if (current.citationKeys.length > 0) {
        const cont = TRAILING_PUNCT_CONTINUATION.exec(remaining);
        if (cont) {
          current.pieces.push({ kind: 'text', text: cont[1] });
          remaining = cont[2];
          if (/^[。！？；;!?\n]/u.test(cont[1]) || cont[1].startsWith('.')) {
            commit();
          } else if (cont[1].startsWith('，') && remaining.trim().length > 0) {
            commit();
          }
        }
      }
      if (!remaining) continue;
      for (const { chunk, terminated } of splitTextIntoClauseChunks(remaining)) {
        if (!chunk) continue;
        // Pure whitespace immediately after a terminated sentence belongs between clauses or attached ahead.
        if (justTerminated && !chunk.trim() && clauses.length > 0) {
          current.pieces.push({ kind: 'text', text: chunk });
          continue;
        }
        current.pieces.push({ kind: 'text', text: chunk });
        if (terminated) {
          commit();
          justTerminated = true;
        } else {
          justTerminated = false;
        }
      }
      continue;
    }

    const key = evidenceKey(segment.reference);
    // If `[cite:1]` immediately follows `结论如此。` (with optional whitespace), attach it to that sentence.
    if (justTerminated && current.pieces.every(p => p.kind === 'text' && !p.text.trim()) && clauses.length > 0) {
      const target = clauses[clauses.length - 1];
      for (const ws of current.pieces) target.pieces.push(ws);
      target.pieces.push({ kind: 'citation', segment, citationKey: key });
      if (!target.citationKeys.includes(key)) target.citationKeys.push(key);
      current = { pieces: [], citationKeys: [] };
      continue;
    }

    justTerminated = false;
    current.pieces.push({ kind: 'citation', segment, citationKey: key });
    if (!current.citationKeys.includes(key)) current.citationKeys.push(key);
  }

  commit();
  return clauses;
}

// Keep the preceding word or last CJK character + optional trailing punctuation attached to the inline citation button.
const TRAILING_ANCHOR_TOKEN = /^(.*?)((?:[A-Za-z0-9_.%+-]{1,24}|[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff])[^\S\r\n.,;:!?，。；：！？]*[.,;:!?，。；：！？]*[^\S\r\n]*)$/u;

function splitLeadingTextForAnchor(text: string): { head: string; tail: string } {
  if (!text) return { head: '', tail: '' };
  const match = TRAILING_ANCHOR_TOKEN.exec(text);
  if (!match || !match[2]) return { head: text, tail: '' };
  return { head: match[1], tail: match[2] };
}

export function MessageInlineCitationText({
  text,
  evidenceRefs,
  materialMeta,
  activeCitationKey,
  onActiveCitationChange,
}: {
  text: string;
  evidenceRefs: readonly MaterialEvidenceRef[];
  materialMeta?: Readonly<Record<string, ObservedMaterialMeta>>;
  activeCitationKey?: string | null;
  onActiveCitationChange?: (key: string | null) => void;
}) {
  const context = useEvidenceContext();
  const displayMeta = useResolvedEvidenceMeta(evidenceRefs, materialMeta);
  const segments = useMemo(() => parseInlineCitations(text, evidenceRefs), [text, evidenceRefs]);
  const clauses = useMemo(() => buildCitationClauses(segments), [segments]);
  const {
    activeKey,
    enterCitation,
    leaveCitation,
    focusCitation,
    blurCitation,
  } = useCitationLinkState(evidenceRefs, activeCitationKey, onActiveCitationChange);

  const hasActiveLink = activeKey !== null && evidenceRefs.some(ref => evidenceKey(ref) === activeKey);

  const renderCitationButton = (
    piece: Extract<ClausePiece, { kind: 'citation' }>,
    keySuffix: number,
  ) => {
    const { segment, citationKey } = piece;
    const ref = segment.reference;
    const meta = displayMeta.get(citationKey);
    const title = meta?.title ?? `引用 ${segment.index + 1}`;
    const stale = isEvidenceAnchorStale({
      materialVersion: ref.material.version,
      currentMaterialVersion: meta?.currentMaterialVersion,
    });
    const pdfLocation = ref.location.kind === 'pdf_page_text' ? ref.location : null;
    const hasBbox = Boolean(pdfLocation?.bbox);
    const active = hasActiveLink && activeKey === citationKey;
    const dimmed = hasActiveLink && activeKey !== citationKey;

    return (
      <button
        key={`${citationKey}:${keySuffix}`}
        type="button"
        className="inline-evidence-cite"
        data-citation-key={citationKey}
        data-citation-active={active ? 'true' : undefined}
        data-citation-dimmed={dimmed ? 'true' : undefined}
        data-stale={stale ? 'true' : undefined}
        disabled={!context}
        title={stale ? `证据来自 v${ref.material.version}，资料当前为 v${meta?.currentMaterialVersion}` : `${title} · ${evidenceLocationLabel(ref)}`}
        onMouseEnter={() => enterCitation(citationKey)}
        onMouseLeave={() => leaveCitation(citationKey)}
        onFocus={() => focusCitation(citationKey)}
        onBlur={() => blurCitation(citationKey)}
        onClick={() => context?.open(ref)}
      >
        <span className="inline-evidence-cite-title">{title}</span>
        <span className="inline-evidence-cite-loc">
          v{ref.material.version}
          {pdfLocation ? ` p.${pdfLocation.page}` : ''}
        </span>
        {hasBbox && <span className="inline-evidence-cite-tag">图表选区</span>}
        {stale && <span className="inline-evidence-cite-stale">基于旧版</span>}
      </button>
    );
  };

  return (
    <p className="inline-evidence-answer" data-citation-linking={hasActiveLink ? 'true' : undefined}>
      {clauses.map((clause, clauseIndex) => {
        const clauseActive = hasActiveLink && clause.citationKeys.includes(activeKey);
        const clauseDimmed = hasActiveLink && !clauseActive && clause.citationKeys.length > 0;
        const nodes: ReactNode[] = [];

        for (let i = 0; i < clause.pieces.length; i += 1) {
          const piece = clause.pieces[i];
          if (piece.kind === 'text') {
            const next = clause.pieces[i + 1];
            if (next && next.kind === 'citation') {
              // Group trailing word/CJK char + consecutive citations together so citations never orphan-wrap.
              const { head, tail } = splitLeadingTextForAnchor(piece.text);
              if (head) nodes.push(<Fragment key={`head-${i}`}>{head}</Fragment>);
              const groupedCites: Extract<ClausePiece, { kind: 'citation' }>[] = [];
              let cursor = i + 1;
              while (cursor < clause.pieces.length && clause.pieces[cursor].kind === 'citation') {
                groupedCites.push(clause.pieces[cursor] as Extract<ClausePiece, { kind: 'citation' }>);
                cursor += 1;
              }
              nodes.push(
                <span key={`anchor-${i}`} className="inline-evidence-cite-anchor">
                  {tail}
                  {groupedCites.map((citePiece, offset) => renderCitationButton(citePiece, i + 1 + offset))}
                </span>,
              );
              i = cursor - 1;
            } else {
              nodes.push(<Fragment key={`text-${i}`}>{piece.text}</Fragment>);
            }
          } else {
            nodes.push(renderCitationButton(piece, i));
          }
        }

        return (
          <span
            key={`clause-${clauseIndex}`}
            className="inline-evidence-clause"
            data-citation-active={clauseActive ? 'true' : undefined}
            data-citation-dimmed={clauseDimmed ? 'true' : undefined}
          >
            {nodes}
          </span>
        );
      })}
    </p>
  );
}

export default MessageEvidence;
