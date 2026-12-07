import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { Blob as NodeBlob } from 'node:buffer';
import { webcrypto } from 'node:crypto';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { EvidenceContext, type EvidenceContextValue } from '../evidence/context';
import { evidenceKey, type MaterialEvidenceRef } from '../evidence/types';
import type { PdfEvidenceReferenceItem } from '../materials/MaterialPdf';
import WorkspaceFileDock from './WorkspaceFileDock';
import type { WorkspaceFileReading } from './types';

type PdfProps = { title: string; evidenceReferences?: PdfEvidenceReferenceItem[]; onRemoveEvidence?: (anchor: PdfEvidenceReferenceItem) => void; onCitePage?: (page: number) => void };
// The real reader (chip rendering, remove rule) is covered by MaterialPdf.test; this stand-in reports what the dock passes.
vi.mock('../materials/MaterialPdf', () => {
  const page = (item: PdfEvidenceReferenceItem) => item.reference.location.kind === 'pdf_page_text' ? item.reference.location.page : 0;
  return { default: ({ title, evidenceReferences = [], onRemoveEvidence, onCitePage }: PdfProps) => <section aria-label={`阅读器 ${title}`}>
    {evidenceReferences.map(item => <p key={page(item)}>{`${item.origin} · 第 ${page(item)} 页`}{onRemoveEvidence && <button type="button" onClick={() => onRemoveEvidence(item)}>移除</button>}</p>)}
    {onCitePage && <button type="button">引用本页文字</button>}
  </section> };
});

const owner = { project_id: 'p', conversation_id: 'one' };
// SHA-256 of the bytes `abc`, the open snapshot below.
const SAME = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';
const pdfRef = (n: number, content_digest: string): MaterialEvidenceRef => ({
  owner, material: { material_id: 'paper', version: '2' }, content_digest, integrity_origin: 'captured_file',
  location: { kind: 'pdf_page_text', page: n, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '4' },
});
const reading = (): WorkspaceFileReading => ({ key: `dock-${crypto.randomUUID()}`, positions: {}, snapshot: { path: 'docs/paper.pdf', file_name: 'paper.pdf', media_type: 'application/pdf', byte_length: '3', read_at_ms: '1', blob: new NodeBlob(['abc']) as unknown as Blob } });
function renderDock(context: Partial<EvidenceContextValue>) {
  const value: EvidenceContextValue = { owner, locked: false, add: vi.fn(() => true), open: vi.fn(), ...context };
  return render(<EvidenceContext.Provider value={value}><WorkspaceFileDock api={new ApiClient('key').forConversation('p', 'one')} projectId="p" target={{ path: 'docs/paper.pdf' }} reading={reading()} connected onFailure={vi.fn()} onClose={vi.fn()}/></EvidenceContext.Provider>);
}

beforeEach(() => {
  vi.stubGlobal('crypto', webcrypto);
  vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: vi.fn(() => 'blob:dock-evidence'), revokeObjectURL: vi.fn() }));
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe('workspace PDF evidence chips', () => {
  it('shows saved PDF evidence on a live file only when the open bytes match its digest', async () => {
    const remove = vi.fn(); const draft = pdfRef(2, SAME); const digest = vi.spyOn(webcrypto.subtle, 'digest');
    renderDock({ remove, drafts: [{ reference: draft, title: '论文', preview: '摘录' }], cited: [pdfRef(4, SAME), pdfRef(6, 'a'.repeat(64))] });
    const reader = screen.getByRole('region', { name: '阅读器 paper.pdf' });
    const pin = await within(reader).findByText('draft · 第 2 页'); expect(digest).toHaveBeenCalledOnce();
    expect(within(reader).getByText('message · 第 4 页')).toBeVisible(); expect(within(reader).queryByText(/第 6 页/)).not.toBeInTheDocument();
    fireEvent.click(within(pin).getByRole('button', { name: '移除' })); expect(remove).toHaveBeenCalledWith(evidenceKey(draft));
    // A live file has no material version to excerpt from, so the dock never offers page pinning.
    expect(within(reader).queryByRole('button', { name: '引用本页文字' })).not.toBeInTheDocument();
  });
  it('does not hash the open file when no PDF evidence of this conversation could apply', async () => {
    const digest = vi.spyOn(webcrypto.subtle, 'digest');
    renderDock({ cited: [{ ...pdfRef(3, SAME), owner: { project_id: 'p', conversation_id: 'two' } }] });
    const reader = await screen.findByRole('region', { name: '阅读器 paper.pdf' });
    await waitFor(() => expect(URL.createObjectURL).toHaveBeenCalled());
    expect(digest).not.toHaveBeenCalled(); expect(within(reader).queryByText(/第 3 页/)).not.toBeInTheDocument();
  });
});
