import { useEffect, useState, useSyncExternalStore } from 'react';
import type { PdfEvidenceReferenceItem } from '../materials/MaterialPdf';
import type { EvidenceContextValue, ObservedMaterialMeta } from './context';
import { evidenceKey, type EvidenceOwner, type MaterialEvidenceRef } from './types';

/** Decimal `u64` version strings compare by value, not lexicographically (`10` is newer than `9`). */
export function compareMaterialVersions(left: string, right: string): number {
  const a = left.replace(/^0+(?=\d)/u, '');
  const b = right.replace(/^0+(?=\d)/u, '');
  if (a.length !== b.length) return a.length < b.length ? -1 : 1;
  return a === b ? 0 : a < b ? -1 : 1;
}

export function maxMaterialVersion(...versions: Array<string | undefined>): string | undefined {
  let best: string | undefined;
  for (const version of versions) {
    if (!version || !/^(?:0|[1-9]\d*)$/u.test(version)) continue;
    if (best === undefined || compareMaterialVersions(version, best) > 0) best = version;
  }
  return best;
}

/**
 * Conversation-scoped passive metadata cache populated whenever a MaterialView is loaded in
 * MaterialPreview or EvidenceSourceDialog. Allows message chips to display real titles and
 * accurate stale-version badges without extra network requests or cross-conversation leaks.
 */
type ObservedMetaSnapshot = ReadonlyMap<string, ObservedMaterialMeta>;
let observedMetaMap = new Map<string, ObservedMaterialMeta>();
const observedListeners = new Set<() => void>();

function materialScopeKey(owner: EvidenceOwner, materialId: string): string {
  return `${owner.project_id}\0${owner.conversation_id}\0${materialId}`;
}

export function observeMaterialMeta(
  owner: EvidenceOwner,
  materialId: string,
  meta: ObservedMaterialMeta,
): void {
  if (!owner.project_id || !owner.conversation_id || !materialId) return;
  const key = materialScopeKey(owner, materialId);
  const previous = observedMetaMap.get(key);
  const nextTitle = meta.title?.trim() || previous?.title;
  const nextLatest = maxMaterialVersion(previous?.latestVersion, meta.latestVersion);
  if (previous && previous.title === nextTitle && previous.latestVersion === nextLatest) return;
  const next = new Map(observedMetaMap);
  next.set(key, { title: nextTitle, latestVersion: nextLatest });
  observedMetaMap = next;
  for (const listener of observedListeners) listener();
}

export function getObservedMaterialMeta(
  snapshot: ObservedMetaSnapshot,
  owner: EvidenceOwner,
  materialId: string,
): ObservedMaterialMeta | undefined {
  return snapshot.get(materialScopeKey(owner, materialId));
}

export function clearObservedMaterialMeta(): void {
  if (observedMetaMap.size === 0) return;
  observedMetaMap = new Map();
  for (const listener of observedListeners) listener();
}

function subscribeObservedMeta(listener: () => void) {
  observedListeners.add(listener);
  return () => { observedListeners.delete(listener); };
}

function getObservedMetaSnapshot(): ObservedMetaSnapshot {
  return observedMetaMap;
}

export function useObservedMaterialMeta(): ObservedMetaSnapshot {
  return useSyncExternalStore(subscribeObservedMeta, getObservedMetaSnapshot, getObservedMetaSnapshot);
}

/**
 * Chips for one open PDF: the draft's pins first (removable, with their excerpt), then references cited by loaded
 * messages. Only this conversation's `pdf_page_text` references accepted by `matches` appear, each identity once.
 */
export function readerEvidenceItems(
  context: EvidenceContextValue | null,
  matches: (reference: MaterialEvidenceRef) => boolean,
  view: { title: string; currentMaterialVersion?: string },
): PdfEvidenceReferenceItem[] {
  if (!context) return [];
  const seen = new Set<string>(); const items: PdfEvidenceReferenceItem[] = [];
  const push = (reference: MaterialEvidenceRef, origin: 'draft' | 'message', quote?: string) => {
    const key = evidenceKey(reference);
    if (seen.has(key) || reference.location.kind !== 'pdf_page_text' || reference.owner.project_id !== context.owner.project_id
      || reference.owner.conversation_id !== context.owner.conversation_id || !matches(reference)) return;
    seen.add(key);
    const bbox = reference.location.bbox ?? undefined;
    items.push({ reference, origin, quote, ...(bbox ? { bbox } : {}), ...view });
  };
  for (const draft of context.drafts ?? []) push(draft.reference, 'draft', draft.preview);
  for (const reference of context.cited ?? []) push(reference, 'message');
  return items;
}

/** Chip remove handler for draft pins; MaterialPdf never offers it on `message` chips. */
export function draftPinRemover(context: EvidenceContextValue | null) {
  const remove = context?.remove;
  return remove && ((anchor: { reference?: MaterialEvidenceRef }) => { if (anchor.reference) remove(evidenceKey(anchor.reference)); });
}

/**
 * Reads the current browser text selection strictly inside `container`, returning exact UTF-16
 * code-unit offsets into `container.textContent` so callers can map directly to UTF-8 byte spans.
 */
export function readElementTextSelection(
  container: HTMLElement | null,
): { start: number; end: number; text: string } | null {
  if (!container || typeof window === 'undefined') return null;
  const selection = window.getSelection?.();
  if (!selection || selection.rangeCount === 0 || selection.isCollapsed) return null;
  const range = selection.getRangeAt(0);
  if (!container.contains(range.startContainer) || !container.contains(range.endContainer)) {
    return null;
  }
  const offsetInContainer = (targetNode: Node, targetOffset: number): number | null => {
    if (targetNode === container) {
      let total = 0;
      for (let i = 0; i < targetOffset && i < container.childNodes.length; i += 1) {
        total += container.childNodes[i].textContent?.length ?? 0;
      }
      return total;
    }
    const walker = container.ownerDocument.createTreeWalker(container, NodeFilter.SHOW_TEXT);
    let total = 0;
    let node = walker.nextNode();
    while (node) {
      if (node === targetNode) return total + targetOffset;
      total += node.textContent?.length ?? 0;
      node = walker.nextNode();
    }
    return null;
  };
  const rawStart = offsetInContainer(range.startContainer, range.startOffset);
  const rawEnd = offsetInContainer(range.endContainer, range.endOffset);
  if (rawStart === null || rawEnd === null) return null;
  const start = Math.min(rawStart, rawEnd);
  const end = Math.max(rawStart, rawEnd);
  const full = container.textContent ?? '';
  const text = full.slice(start, end);
  if (end <= start || !text.trim()) return null;
  return { start, end, text };
}

const DIGEST_LIMIT = 64 * 1024 * 1024;

/** Lowercase SHA-256 hex of `blob`, the form `content_digest` stores; null while hashing, when absent or too large. */
export function useContentDigest(blob: Blob | null): string | null {
  const [value, setValue] = useState<{ blob: Blob; digest: string } | null>(null);
  useEffect(() => {
    if (!blob || blob.size > DIGEST_LIMIT) return;
    let active = true;
    void (async () => {
      const hash = await crypto.subtle.digest('SHA-256', await blob.arrayBuffer());
      if (active) setValue({ blob, digest: Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, '0')).join('') });
    })().catch(() => undefined);
    return () => { active = false; };
  }, [blob]);
  return blob && value?.blob === blob ? value.digest : null;
}
