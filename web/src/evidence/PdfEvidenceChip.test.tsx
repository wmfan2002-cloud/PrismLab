import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import chipSource from './PdfEvidenceChip.tsx?raw';
import {
  PdfEvidenceChip,
  formatEvidenceCitation,
  isEvidenceAnchorStale,
  isValidPdfEvidenceAnchor,
  isValidPdfEvidenceBbox,
  isValidPdfEvidencePage,
  pdfEvidenceAnchorFromReference,
  type PdfEvidenceAnchor,
} from './PdfEvidenceChip';
import type { MaterialEvidenceRef } from './types';

const reference: MaterialEvidenceRef = {
  owner: { project_id: 'project-1', conversation_id: 'conversation-1' },
  material: { material_id: 'material-1', version: '1' },
  content_digest: 'a'.repeat(64),
  integrity_origin: 'captured_file',
  location: {
    kind: 'pdf_page_text',
    page: 4,
    extractor_id: 'pdf-extract@0.12.1+lopdf@0.42.0',
    configuration_id: 'prismlab-pdf-v1-strict',
    text_digest: 'b'.repeat(64),
    start_byte: '100',
    end_byte: '160',
  },
};

const bbox = { x: 0.12, y: 0.18, width: 0.64, height: 0.36 };

function anchorWith(overrides: Partial<PdfEvidenceAnchor> = {}): PdfEvidenceAnchor {
  const anchor = pdfEvidenceAnchorFromReference(reference, {
    title: '论文',
    quote: 'Figure 2 shows the ablation over four seeds.',
    bbox,
    kind: 'figure',
  });
  if (!anchor) throw new Error('fixture reference must be a pdf page');
  return { ...anchor, ...overrides };
}

describe('PdfEvidenceChip', () => {
  it('marks a stale version honestly and stays silent when the version is current or unknown', () => {
    const { rerender } = render(<PdfEvidenceChip anchor={anchorWith({ currentMaterialVersion: '3' })} onJumpToEvidence={() => {}} />);
    expect(screen.getByText('基于旧版 v1')).toBeInTheDocument();
    expect(screen.getByText('基于旧版 v1')).toHaveAttribute('title', '证据来自 v1，资料当前为 v3');

    rerender(<PdfEvidenceChip anchor={anchorWith({ currentMaterialVersion: '1' })} onJumpToEvidence={() => {}} />);
    expect(screen.queryByText(/基于旧版/u)).not.toBeInTheDocument();

    rerender(<PdfEvidenceChip anchor={anchorWith()} onJumpToEvidence={() => {}} />);
    expect(screen.queryByText(/基于旧版/u)).not.toBeInTheDocument();
  });

  it('compares decimal versions by value and ignores non-canonical version strings', () => {
    expect(isEvidenceAnchorStale({ materialVersion: '9', currentMaterialVersion: '10' })).toBe(true);
    expect(isEvidenceAnchorStale({ materialVersion: '10', currentMaterialVersion: '9' })).toBe(false);
    expect(isEvidenceAnchorStale({ materialVersion: '10', currentMaterialVersion: '10' })).toBe(false);
    expect(isEvidenceAnchorStale({ materialVersion: '2' })).toBe(false);
    expect(isEvidenceAnchorStale({ materialVersion: '1', currentMaterialVersion: 'abc' })).toBe(false);
    expect(isEvidenceAnchorStale({ materialVersion: '1', currentMaterialVersion: '02' })).toBe(false);
    expect(isEvidenceAnchorStale({ materialVersion: '01', currentMaterialVersion: '2' })).toBe(false);
    expect(isEvidenceAnchorStale({ materialVersion: '1', currentMaterialVersion: '' })).toBe(false);
  });

  it('jumps with the exact anchor, page and bbox', async () => {
    const user = userEvent.setup();
    const anchor = anchorWith({ currentMaterialVersion: '2' });
    const onJumpToEvidence = vi.fn();
    render(<PdfEvidenceChip anchor={anchor} onJumpToEvidence={onJumpToEvidence} />);

    expect(screen.getByText('论文')).toBeInTheDocument();
    expect(screen.getByText('p.4')).toBeInTheDocument();
    expect(screen.getByText('图表')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /^论文/u }));
    expect(onJumpToEvidence).toHaveBeenCalledTimes(1);
    const jumped = onJumpToEvidence.mock.calls[0][0] as PdfEvidenceAnchor;
    expect(jumped).toBe(anchor);
    expect(jumped.page).toBe(4);
    expect(jumped.bbox).toEqual({ x: 0.12, y: 0.18, width: 0.64, height: 0.36 });
    expect(jumped.reference?.location.kind).toBe('pdf_page_text');
    expect(jumped.reference?.location.kind === 'pdf_page_text' && jumped.reference.location.start_byte).toBe('100');
  });

  it('removes a pinned chip without jumping, and only offers the button when wired', async () => {
    const user = userEvent.setup();
    const anchor = anchorWith();
    const onJumpToEvidence = vi.fn();
    const onRemove = vi.fn();
    const { rerender } = render(<PdfEvidenceChip anchor={anchor} onJumpToEvidence={onJumpToEvidence} onRemove={onRemove} />);

    await user.click(screen.getByRole('button', { name: '移除 PDF 引用 论文 第 4 页' }));
    expect(onRemove).toHaveBeenCalledWith(anchor);
    expect(onJumpToEvidence).not.toHaveBeenCalled();

    rerender(<PdfEvidenceChip anchor={anchor} onJumpToEvidence={onJumpToEvidence} />);
    expect(screen.queryByRole('button', { name: /移除 PDF 引用/u })).not.toBeInTheDocument();
  });

  it('renders no inline style and leaves its stylesheet to the central registry', () => {
    const { container } = render(<PdfEvidenceChip anchor={anchorWith({ currentMaterialVersion: '3' })} onJumpToEvidence={() => {}} onRemove={() => {}} />);
    expect(container.querySelector('[style]')).toBeNull();
    expect(container.querySelector('style')).toBeNull();

    expect(chipSource).not.toMatch(/style\s*=\s*\{\{/u);
    expect(chipSource).not.toContain('<style');
    expect(chipSource).not.toContain('pdf-evidence-chip.css');
  });

  it('keeps the citation compact, bounded and explicit about a stale base', () => {
    const citation = formatEvidenceCitation(anchorWith({ currentMaterialVersion: '3' }));
    expect(citation).toBe(
      '论文 · v1 · 第 4 页 · 图表 · 「Figure 2 shows the ablation over four seeds.」 · 基于旧版 v1，当前 v3',
    );

    const long = formatEvidenceCitation(anchorWith({ quote: 'x'.repeat(400), kind: undefined, bbox: null }));
    expect(long).not.toContain('x'.repeat(81));
    expect(long.endsWith('」')).toBe(true);
  });

  it('derives page, material and version from the saved reference and rejects text spans', () => {
    const anchor = pdfEvidenceAnchorFromReference(reference, { title: '论文' });
    expect(anchor).toMatchObject({ materialId: 'material-1', materialVersion: '1', page: 4 });

    const textSpan: MaterialEvidenceRef = {
      ...reference,
      location: { kind: 'text_span', start_byte: '0', end_byte: '12' },
    };
    expect(pdfEvidenceAnchorFromReference(textSpan, { title: '笔记' })).toBeNull();

    const bboxRef: MaterialEvidenceRef = {
      ...reference,
      location: {
        ...(reference.location.kind === 'pdf_page_text' ? reference.location : { kind: 'pdf_page_text', page: 4, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '0' }),
        bbox: { x: 0.1, y: 0.2, width: 0.5, height: 0.3 },
      },
    };
    const bboxAnchor = pdfEvidenceAnchorFromReference(bboxRef, { title: '消融图' });
    expect(bboxAnchor?.bbox).toEqual({ x: 0.1, y: 0.2, width: 0.5, height: 0.3 });
    expect(bboxAnchor?.kind).toBe('region');
    render(<PdfEvidenceChip anchor={bboxAnchor!} onJumpToEvidence={vi.fn()} />);
    expect(screen.getByText('v1')).toBeInTheDocument();
    expect(screen.getByText('p.4')).toBeInTheDocument();
    expect(screen.getByText('图表选区')).toBeInTheDocument();
  });

  it('validates positive integer pages and finite positive optional bboxes, failing closed on invalid anchors', () => {
    for (const badPage of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
      expect(isValidPdfEvidencePage(badPage)).toBe(false);
      const badAnchor = anchorWith({ page: badPage });
      expect(isValidPdfEvidenceAnchor(badAnchor)).toBe(false);
      expect(formatEvidenceCitation(badAnchor)).toBe('');

      const badRef: MaterialEvidenceRef = {
        ...reference,
        location: reference.location.kind === 'pdf_page_text'
          ? { ...reference.location, page: badPage }
          : reference.location,
      };
      expect(pdfEvidenceAnchorFromReference(badRef, { title: '论文' })).toBeNull();

      const { container } = render(<PdfEvidenceChip anchor={badAnchor} onJumpToEvidence={vi.fn()} />);
      expect(container).toBeEmptyDOMElement();
    }

    expect(isValidPdfEvidencePage(1)).toBe(true);
    expect(isValidPdfEvidencePage(4)).toBe(true);

    expect(isValidPdfEvidenceBbox({ x: 0, y: 0, width: 0.5, height: 0.25 })).toBe(true);
    expect(isValidPdfEvidenceBbox({ x: 0.5, y: 0.5, width: 0.5, height: 0.5 })).toBe(true);
    expect(isValidPdfEvidenceAnchor(anchorWith({ bbox: null }))).toBe(true);
    expect(isValidPdfEvidenceAnchor(anchorWith({ bbox: undefined }))).toBe(true);

    const badBboxes = [
      { x: 0, y: 0, width: 0, height: 0.5 },
      { x: 0, y: 0, width: -0.1, height: 0.5 },
      { x: 0, y: 0, width: 0.5, height: 0 },
      { x: 0, y: 0, width: 0.5, height: -0.2 },
      { x: -0.01, y: 0, width: 0.5, height: 0.5 },
      { x: 0, y: -0.01, width: 0.5, height: 0.5 },
      { x: 0, y: 0, width: 1.1, height: 0.5 },
      { x: 0.5, y: 0.5, width: 0.50005, height: 0.5 },
      { x: 0.5, y: 0.5, width: 0.5, height: 0.50005 },
      { x: 0.6, y: 0, width: 0.5, height: 0.5 },
      { x: 0, y: 0.6, width: 0.5, height: 0.5 },
      { x: 0.5, y: 0.5, width: 1e-17, height: 0.2 },
      { x: 0.5, y: 0.5, width: 0.2, height: 1e-17 },
      { x: Number.NaN, y: 0, width: 0.5, height: 0.5 },
      { x: 0, y: Number.POSITIVE_INFINITY, width: 0.5, height: 0.5 },
      { x: 0, y: 0, width: Number.POSITIVE_INFINITY, height: 0.5 },
      { x: 0, y: 0, width: 0.5, height: Number.NaN },
    ];
    for (const badBbox of badBboxes) {
      expect(isValidPdfEvidenceBbox(badBbox)).toBe(false);
      expect(pdfEvidenceAnchorFromReference(reference, { title: '论文', bbox: badBbox })).toBeNull();

      const badAnchor = anchorWith({ bbox: badBbox });
      expect(isValidPdfEvidenceAnchor(badAnchor)).toBe(false);

      const { container } = render(<PdfEvidenceChip anchor={badAnchor} onJumpToEvidence={vi.fn()} />);
      expect(container).toBeEmptyDOMElement();
    }
  });
});
