import { FileText, X } from 'lucide-react';
import { isValidNormalizedPdfBbox, type MaterialEvidenceRef, type PdfEvidenceBbox } from './types';

/** Page-space region exactly as the reader reports it; the chip forwards it untouched. */
export type { PdfEvidenceBbox };
export type PdfEvidenceKind = 'text' | 'figure' | 'table' | 'region';

/**
 * Visible projection of one saved `pdf_page_text` reference (see `crates/prismlab-web/src/pdf_evidence.rs`).
 * `reference` is the canonical record: material, version, digest and byte span all come from it, so keep it
 * whenever the caller has it and build anchors through `pdfEvidenceAnchorFromReference`.
 */
export type PdfEvidenceAnchor = {
  materialId: string;
  /** `MaterialRef.version`: the decimal version string PrismLab stores, never a float. */
  materialVersion: string;
  /** `MaterialView.latest_version` when the chip is rendered; omitted when the caller has no reading. */
  currentMaterialVersion?: string;
  title: string;
  /** 1-based physical PDF page, equal to `reference.location.page`. */
  page: number;
  quote?: string;
  bbox?: PdfEvidenceBbox | null;
  kind?: PdfEvidenceKind;
  reference?: MaterialEvidenceRef;
};

const KIND_LABEL: Record<PdfEvidenceKind, string> = {
  text: '摘录',
  figure: '图表',
  table: '表格',
  region: '图表选区',
};

const CITATION_QUOTE_LIMIT = 80;
const CHIP_QUOTE_LIMIT = 160;

function compactText(value: string, limit: number): string {
  const text = value.replace(/\s+/gu, ' ').trim();
  return text.length <= limit ? text : `${text.slice(0, limit - 1).trimEnd()}…`;
}

const DECIMAL_VERSION = /^(?:0|[1-9]\d*)$/u;

/** Decimal `u64` version strings compare by value, not lexicographically (`10` is newer than `9`). */
function compareVersions(left: string, right: string): number | null {
  if (!DECIMAL_VERSION.test(left) || !DECIMAL_VERSION.test(right)) return null;
  if (left.length !== right.length) return left.length < right.length ? -1 : 1;
  return left === right ? 0 : left < right ? -1 : 1;
}

export function isEvidenceAnchorStale(
  anchor: Pick<PdfEvidenceAnchor, 'materialVersion' | 'currentMaterialVersion'>,
): boolean {
  const { currentMaterialVersion } = anchor;
  if (currentMaterialVersion === undefined) return false;
  const compared = compareVersions(currentMaterialVersion, anchor.materialVersion);
  return compared !== null && compared > 0;
}

/** Matches `crates/prismlab-web/src/pdf_evidence.rs`: PDF pages are 1-based positive integers. */
export function isValidPdfEvidencePage(page: unknown): page is number {
  return typeof page === 'number' && Number.isSafeInteger(page) && page >= 1;
}

/** Optional normalized `[0, 1]` page-space bounding boxes matching `isValidNormalizedPdfBbox`. */
export function isValidPdfEvidenceBbox(bbox: unknown): bbox is PdfEvidenceBbox {
  return isValidNormalizedPdfBbox(bbox);
}

/** Validates an anchor before rendering or forwarding: rejects invalid pages or malformed optional bboxes. */
export function isValidPdfEvidenceAnchor(
  anchor: PdfEvidenceAnchor | null | undefined,
): anchor is PdfEvidenceAnchor {
  if (!anchor || typeof anchor !== 'object') return false;
  if (!isValidPdfEvidencePage(anchor.page)) return false;
  if (anchor.bbox !== undefined && anchor.bbox !== null && !isValidPdfEvidenceBbox(anchor.bbox)) {
    return false;
  }
  return true;
}

/** One compact line for the composer or prompt context; stale evidence says so in the same line. */
export function formatEvidenceCitation(
  anchor: Pick<PdfEvidenceAnchor, 'title' | 'materialVersion' | 'currentMaterialVersion' | 'page' | 'quote' | 'kind'>,
): string {
  if (!isValidPdfEvidencePage(anchor.page)) return '';
  const parts = [anchor.title, `v${anchor.materialVersion}`, `第 ${anchor.page} 页`];
  if (anchor.kind) parts.push(KIND_LABEL[anchor.kind]);
  const quote = compactText(anchor.quote ?? '', CITATION_QUOTE_LIMIT);
  if (quote) parts.push(`「${quote}」`);
  if (isEvidenceAnchorStale(anchor)) parts.push(`基于旧版 v${anchor.materialVersion}，当前 v${anchor.currentMaterialVersion}`);
  return parts.join(' · ');
}

/**
 * Derive the visible fields from a saved reference so a second, drifting PDF schema cannot appear.
 * Returns null for text-span references or invalid page/bbox inputs: they belong to `EvidenceReferences`
 * or fail closed matching `pdf_evidence.rs`.
 */
export function pdfEvidenceAnchorFromReference(
  reference: MaterialEvidenceRef,
  view: {
    title: string;
    currentMaterialVersion?: string;
    quote?: string;
    bbox?: PdfEvidenceBbox | null;
    kind?: PdfEvidenceKind;
  },
): PdfEvidenceAnchor | null {
  if (reference.location.kind !== 'pdf_page_text') return null;
  if (!isValidPdfEvidencePage(reference.location.page)) return null;
  const bbox = view.bbox !== undefined ? view.bbox : (reference.location.bbox ?? undefined);
  if (bbox !== undefined && bbox !== null && !isValidPdfEvidenceBbox(bbox)) {
    return null;
  }
  const kind = view.kind ?? (bbox ? 'region' : undefined);
  return {
    ...view,
    bbox,
    kind,
    reference,
    materialId: reference.material.material_id,
    materialVersion: reference.material.version,
    page: reference.location.page,
  };
}

export function PdfEvidenceChip({
  anchor,
  note,
  disabled = false,
  onJumpToEvidence,
  onRemove,
  removeDisabled = false,
}: {
  anchor: PdfEvidenceAnchor;
  /** Short state tag shown after the page, e.g. `待发送` for a composer draft pin. */
  note?: string;
  disabled?: boolean;
  onJumpToEvidence: (anchor: PdfEvidenceAnchor) => void;
  onRemove?: (anchor: PdfEvidenceAnchor) => void;
  removeDisabled?: boolean;
}) {
  if (!isValidPdfEvidenceAnchor(anchor)) return null;
  const stale = isEvidenceAnchorStale(anchor);
  const quote = anchor.quote?.trim() ?? '';
  const preview = compactText(quote, CHIP_QUOTE_LIMIT);
  const kindLabel = anchor.kind ? KIND_LABEL[anchor.kind] : anchor.bbox ? KIND_LABEL.region : undefined;
  return (
    <div className="pdf-evidence-chip" data-stale={stale ? 'true' : undefined}>
      <button
        type="button"
        className="pdf-evidence-chip-main"
        title={quote || undefined}
        disabled={disabled}
        onClick={() => onJumpToEvidence(anchor)}
      >
        <span className="pdf-evidence-chip-mark" aria-hidden="true">
          <FileText size={12} />
        </span>
        <span className="pdf-evidence-chip-body">
          <span className="pdf-evidence-chip-head">
            <span className="pdf-evidence-chip-title">{anchor.title}</span>
            {!stale && <span className="pdf-evidence-chip-version">v{anchor.materialVersion}</span>}
            <span className="pdf-evidence-chip-page">p.{anchor.page}</span>
            {kindLabel && <span className="pdf-evidence-chip-kind">{kindLabel}</span>}
            {note && <span className="pdf-evidence-chip-note">{note}</span>}
            {stale && (
              <span
                className="pdf-evidence-chip-stale"
                title={`证据来自 v${anchor.materialVersion}，资料当前为 v${anchor.currentMaterialVersion}`}
              >
                基于旧版 v{anchor.materialVersion}
              </span>
            )}
          </span>
          {preview && <span className="pdf-evidence-chip-quote">{preview}</span>}
        </span>
      </button>
      {onRemove && (
        <button
          type="button"
          className="pdf-evidence-chip-remove"
          aria-label={`移除 PDF 引用 ${anchor.title} 第 ${anchor.page} 页`}
          disabled={removeDisabled}
          onClick={() => onRemove(anchor)}
        >
          <X size={12} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

export default PdfEvidenceChip;
