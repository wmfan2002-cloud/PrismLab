import type { MaterialRef } from '../materials/types';

export type EvidenceOwner = { project_id: string; conversation_id: string };
/** Normalized page-space bounding box (`0..=1`, top-left origin). */
export type PdfEvidenceBbox = { x: number; y: number; width: number; height: number };
export type EvidenceLocation =
  | { kind: 'text_span'; start_byte: string; end_byte: string }
  | {
      kind: 'pdf_page_text';
      page: number;
      extractor_id: string;
      configuration_id: string;
      text_digest: string;
      start_byte: string;
      end_byte: string;
      bbox?: PdfEvidenceBbox | null;
    };
export type MaterialEvidenceRef = {
  owner: EvidenceOwner; material: MaterialRef; content_digest: string;
  integrity_origin: 'captured_file' | 'authoritative_inline_record'; location: EvidenceLocation;
};
export type TextLineRange = { start_line: number; end_line?: number | null };
export type TextExcerptCursor = {
  owner: EvidenceOwner; material: MaterialRef; content_digest: string; range: TextLineRange; next_byte: string;
};
export type TextExcerptRequest = { range: TextLineRange; cursor?: TextExcerptCursor | null };
export type TextExcerpt = {
  reference: MaterialEvidenceRef; text: string; start_line: number; end_line: number;
  total_lines: number; next_cursor: TextExcerptCursor | null;
};
export type PdfExcerptCursor = {
  owner: EvidenceOwner; material: MaterialRef; content_digest: string; page: number;
  extractor_id: string; configuration_id: string; text_digest: string; next_byte: string;
};
export type PdfExcerptRequest = { page: number; cursor?: PdfExcerptCursor | null };
export type PdfExcerpt = {
  reference: MaterialEvidenceRef; text: string; page: number; total_pages: number;
  next_cursor: PdfExcerptCursor | null; status: 'text' | 'no_extractable_text';
};
export type EvidenceDraft = { reference: MaterialEvidenceRef; title: string; preview: string };
export type PreparedEvidence = {
  sequence: string; evidence_id: string; owner: EvidenceOwner; session_id: string; attempt_id: string; turn_id: string;
  instance_id: string; role: string; task_id: string | null; run_id: string | null; revision: number | null;
  reference: MaterialEvidenceRef; prepared_at_ms: string; status: 'result_prepared'; transport: 'unknown';
};

const PDF_BBOX_FLOAT_EPSILON = 1e-12;

function hasValidPdfBboxBounds(bbox: unknown, sumUpperBound: number): bbox is PdfEvidenceBbox {
  if (!bbox || typeof bbox !== 'object') return false;
  const { x, y, width, height } = bbox as Record<string, unknown>;
  return typeof x === 'number'
    && typeof y === 'number'
    && typeof width === 'number'
    && typeof height === 'number'
    && Number.isFinite(x)
    && Number.isFinite(y)
    && Number.isFinite(width)
    && Number.isFinite(height)
    && x >= 0
    && x <= 1
    && y >= 0
    && y <= 1
    && width > 0
    && width <= 1
    && height > 0
    && height <= 1
    && x + width > x
    && y + height > y
    && x + width <= sumUpperBound
    && y + height <= sumUpperBound;
}

/** Validates normalized `[0, 1]` PDF bounding boxes matching the Rust `PdfEvidenceBbox` contract. */
export function isValidNormalizedPdfBbox(bbox: unknown): bbox is PdfEvidenceBbox {
  return hasValidPdfBboxBounds(bbox, 1);
}

/** Rounds and clamps a normalized PDF bbox to 4 decimal places for stable serialization and equality. */
export function normalizePdfBbox(bbox: PdfEvidenceBbox): PdfEvidenceBbox | null {
  // Allow only tiny IEEE-754 rounding slop (1e-12) before clamping; reject genuinely out-of-bounds inputs.
  if (!hasValidPdfBboxBounds(bbox, 1 + PDF_BBOX_FLOAT_EPSILON)) return null;
  const round4 = (value: number) => {
    const rounded = Math.round(value * 10000) / 10000;
    return rounded === 0 ? 0 : rounded;
  };
  const clampSpan = (origin: number, span: number) => {
    const candidate = Math.min(round4(1 - origin), Math.max(0, round4(span)));
    return origin + candidate <= 1 ? candidate : Math.max(0, round4(1 - origin - 0.0001));
  };
  const x = Math.min(1, Math.max(0, round4(bbox.x)));
  const y = Math.min(1, Math.max(0, round4(bbox.y)));
  const width = clampSpan(x, bbox.width);
  const height = clampSpan(y, bbox.height);
  const normalized = { x, y, width, height };
  return isValidNormalizedPdfBbox(normalized) ? normalized : null;
}

export function evidenceKey(value: MaterialEvidenceRef) {
  const at = value.location;
  const pdfFields = at.kind === 'pdf_page_text'
    ? [
        at.page,
        at.extractor_id,
        at.configuration_id,
        at.text_digest,
        ...(at.bbox ? [[at.bbox.x, at.bbox.y, at.bbox.width, at.bbox.height]] : []),
      ]
    : [];
  return JSON.stringify([value.owner.project_id, value.owner.conversation_id, value.material.material_id, value.material.version,
    value.content_digest, value.integrity_origin, at.kind, at.start_byte, at.end_byte,
    ...pdfFields]);
}
export function evidenceLocationLabel(value: MaterialEvidenceRef) {
  if (value.location.kind === 'pdf_page_text') {
    return `v${value.material.version} · 第 ${value.location.page} 页${value.location.bbox ? ' · 图表选区' : ''}`;
  }
  return `v${value.material.version} · 原文片段`;
}

/** Convert only exact UTF-8 boundaries. A split multibyte character must never be rounded to another source span. */
export function byteSpanToUtf16(text: string, start: string, end: string): { start: number; end: number } | null {
  if (![start, end].every(value => /^(0|[1-9]\d*)$/.test(value))) return null;
  const a = Number(start); const b = Number(end);
  if (!Number.isSafeInteger(a) || !Number.isSafeInteger(b) || a > b) return null;
  let bytes = 0; let units = 0; let from = a === 0 ? 0 : -1; let to = b === 0 ? 0 : -1;
  for (const scalar of text) {
    const point = scalar.codePointAt(0)!;
    if (point >= 0xd800 && point <= 0xdfff) return null;
    bytes += point <= 0x7f ? 1 : point <= 0x7ff ? 2 : point <= 0xffff ? 3 : 4;
    units += scalar.length;
    if (bytes === a) from = units;
    if (bytes === b) to = units;
    if (bytes > b) break;
  }
  return from >= 0 && to >= 0 ? { start: from, end: to } : null;
}

/** Inverse of `byteSpanToUtf16`: converts valid UTF-16 code-unit bounds to exact canonical UTF-8 byte offsets. */
export function utf16SpanToByteSpan(
  text: string,
  startUtf16: number,
  endUtf16: number,
  baseStartByte = 0,
): { start: string; end: string } | null {
  if (
    !Number.isSafeInteger(startUtf16)
    || !Number.isSafeInteger(endUtf16)
    || !Number.isSafeInteger(baseStartByte)
    || baseStartByte < 0
    || startUtf16 < 0
    || endUtf16 <= startUtf16
    || endUtf16 > text.length
  ) {
    return null;
  }
  let bytes = 0;
  let units = 0;
  let from = startUtf16 === 0 ? 0 : -1;
  let to = -1;
  for (const scalar of text) {
    const point = scalar.codePointAt(0)!;
    if (point >= 0xd800 && point <= 0xdfff) return null;
    bytes += point <= 0x7f ? 1 : point <= 0x7ff ? 2 : point <= 0xffff ? 3 : 4;
    units += scalar.length;
    if (units === startUtf16) from = bytes;
    if (units === endUtf16) {
      to = bytes;
      break;
    }
    if (units > endUtf16) return null;
  }
  if (from < 0 || to < 0 || !Number.isSafeInteger(baseStartByte + to)) return null;
  return { start: String(baseStartByte + from), end: String(baseStartByte + to) };
}

export type AuthoritativeTextSpanMatch = {
  startUtf16: number;
  endUtf16: number;
  startByte: string;
  endByte: string;
  text: string;
};

/**
 * Locate a user-selected string inside the authoritative page text and return exact UTF-8 byte offsets.
 * Falls back to whitespace-collapsed token matching (mapped back to exact source indices) when the
 * browser reader's line wrapping differs from the server extractor's whitespace.
 */
export function findAuthoritativeTextSpan(
  authoritativeText: string,
  selectedText: string,
  options?: { baseStartByte?: number; occurrenceHint?: number },
): AuthoritativeTextSpanMatch | null {
  const baseStartByte = options?.baseStartByte ?? 0;
  const trimmed = selectedText.trim();
  if (!authoritativeText || !trimmed) return null;

  const pickClosest = (matches: Array<{ start: number; end: number }>) => {
    if (!matches.length) return null;
    if (matches.length === 1 || options?.occurrenceHint === undefined || !Number.isFinite(options.occurrenceHint)) {
      return matches[0];
    }
    const target = Math.max(0, Math.min(1, options.occurrenceHint)) * authoritativeText.length;
    let best = matches[0];
    let bestDistance = Math.abs(best.start - target);
    for (let i = 1; i < matches.length; i += 1) {
      const distance = Math.abs(matches[i].start - target);
      if (distance < bestDistance) {
        best = matches[i];
        bestDistance = distance;
      }
    }
    return best;
  };

  // 1. Exact substring match (preferring raw selection, then trimmed selection).
  for (const needle of selectedText === trimmed ? [trimmed] : [selectedText, trimmed]) {
    const exactMatches: Array<{ start: number; end: number }> = [];
    let from = 0;
    while (from <= authoritativeText.length - needle.length) {
      const idx = authoritativeText.indexOf(needle, from);
      if (idx < 0) break;
      exactMatches.push({ start: idx, end: idx + needle.length });
      from = idx + 1;
    }
    const chosen = pickClosest(exactMatches);
    if (chosen) {
      const span = utf16SpanToByteSpan(authoritativeText, chosen.start, chosen.end, baseStartByte);
      if (span) {
        return {
          startUtf16: chosen.start,
          endUtf16: chosen.end,
          startByte: span.start,
          endByte: span.end,
          text: authoritativeText.slice(chosen.start, chosen.end),
        };
      }
    }
  }

  // 2. Whitespace-normalized alignment mapped back to exact UTF-16 source indices.
  const normChars: string[] = [];
  const normStarts: number[] = [];
  const normEnds: number[] = [];
  let inSpace = false;
  let index = 0;
  for (const scalar of authoritativeText) {
    const len = scalar.length;
    if (/\s/u.test(scalar)) {
      if (normChars.length > 0 && !inSpace) {
        normChars.push(' ');
        normStarts.push(index);
        normEnds.push(index + len);
        inSpace = true;
      }
    } else {
      normChars.push(scalar);
      normStarts.push(index);
      normEnds.push(index + len);
      inSpace = false;
    }
    index += len;
  }
  const normalizedSource = normChars.join('');
  const normalizedNeedle = trimmed.replace(/\s+/gu, ' ');
  if (!normalizedNeedle) return null;

  const fuzzyMatches: Array<{ start: number; end: number }> = [];
  let from = 0;
  while (from <= normalizedSource.length - normalizedNeedle.length) {
    const idx = normalizedSource.indexOf(normalizedNeedle, from);
    if (idx < 0) break;
    // Map normalized UTF-16 index to scalar array index via counting scalars.
    let normPos = 0;
    let arrStart = -1;
    let arrEnd = -1;
    const endTarget = idx + normalizedNeedle.length;
    for (let i = 0; i < normChars.length; i += 1) {
      if (normPos === idx) arrStart = i;
      normPos += normChars[i].length;
      if (normPos === endTarget) {
        arrEnd = i;
        break;
      }
    }
    if (arrStart >= 0 && arrEnd >= arrStart) {
      fuzzyMatches.push({ start: normStarts[arrStart], end: normEnds[arrEnd] });
    }
    from = idx + 1;
  }
  const chosen = pickClosest(fuzzyMatches);
  if (!chosen) return null;
  const span = utf16SpanToByteSpan(authoritativeText, chosen.start, chosen.end, baseStartByte);
  if (!span) return null;
  return {
    startUtf16: chosen.start,
    endUtf16: chosen.end,
    startByte: span.start,
    endByte: span.end,
    text: authoritativeText.slice(chosen.start, chosen.end),
  };
}
