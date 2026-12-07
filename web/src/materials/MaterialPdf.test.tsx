import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { PDFDocumentLoadingTask, PDFDocumentProxy, PDFPageProxy, RenderTask } from 'pdfjs-dist';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { MaterialEvidenceRef } from '../evidence/types';
import MaterialPdf from './MaterialPdf';
import { loadMaterialPdf } from './pdfRuntime';
import type { MaterialReadingState } from './reading';

vi.mock('./pdfRuntime', () => ({ loadMaterialPdf: vi.fn() }));
const load = vi.mocked(loadMaterialPdf);
const context = {} as CanvasRenderingContext2D;
const observers: { notify: () => void; disconnect: ReturnType<typeof vi.fn> }[] = [];
let width = 624;
function resize() { for (const observer of [...observers]) if (!observer.disconnect.mock.calls.length) observer.notify(); }

function deferred<T>() {
  let resolve!: (value: T) => void; let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function pdfFixture() {
  const cancel = vi.fn();
  const draw = vi.fn(() => ({ promise: Promise.resolve(), cancel }) as unknown as RenderTask);
  const page = { getViewport: vi.fn(({ scale }: { scale: number }) => ({ width: 600 * scale, height: 800 * scale })), render: draw } as unknown as PDFPageProxy;
  const getPage = vi.fn(async () => page);
  const document = { numPages: 3, getPage } as unknown as PDFDocumentProxy;
  const destroy = vi.fn(async () => undefined);
  const task = { promise: Promise.resolve(document), destroy } as unknown as PDFDocumentLoadingTask;
  load.mockResolvedValue(task);
  return { draw, page, getPage, document, task, destroy, cancel };
}
const pdfBlob = () => new Blob(['pdf-data'], { type: 'application/pdf' });

beforeEach(() => {
  load.mockReset(); observers.length = 0; width = 624;
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context);
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(() => width);
  vi.stubGlobal('ResizeObserver', class { disconnect = vi.fn(); constructor(notify: () => void) { observers.push({ notify, disconnect: this.disconnect }); } observe() {} });
});
afterEach(() => { vi.unstubAllGlobals(); });

describe('in-app PDF reader', () => {
  it('opens an exact reference page before the remembered page and then allows ordinary navigation', async () => {
    const b = pdfFixture(); const reading: MaterialReadingState = { key: 'exact-version', positions: {}, pdf: { page: 3, zoom: 'fit' } };
    render(<MaterialPdf blob={pdfBlob()} title="引用报告" reading={reading} targetPage={2}/>);
    expect(await screen.findByRole('img', { name: '引用报告，第 2 页' })).toBeVisible();
    expect(b.getPage).toHaveBeenCalledWith(2); expect(b.getPage).not.toHaveBeenCalledWith(3);
    expect(screen.getByText('第 2 / 3 页')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    expect(await screen.findByRole('img', { name: '引用报告，第 3 页' })).toBeVisible(); expect(b.getPage).toHaveBeenLastCalledWith(3);
  });
  it('rejects a reference beyond the physical page count without clamping or rendering another page', async () => {
    const b = pdfFixture(); const reading: MaterialReadingState = { key: 'exact-version', positions: {}, pdf: { page: 2, zoom: 'fit' } };
    render(<MaterialPdf blob={pdfBlob()} title="引用报告" reading={reading} targetPage={4}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('引用的第 4 页不在这份文件的 3 页中，未自动跳到其他页面。');
    expect(b.getPage).not.toHaveBeenCalled(); expect(b.draw).not.toHaveBeenCalled(); expect(screen.queryByRole('img')).not.toBeInTheDocument();
    expect(reading.pdf?.page).toBe(2); expect(screen.queryByRole('button', { name: '下一页' })).not.toBeInTheDocument();
  });
  it('restores the selected page, zoom and page scroll from window-local reading state', async () => {
    pdfFixture(); const blob = pdfBlob(); const reading: MaterialReadingState = { key: 'exact-version', positions: {} };
    const view = render(<MaterialPdf blob={blob} title="固定报告" reading={reading}/>); await screen.findByRole('img');
    fireEvent.click(screen.getByRole('button', { name: '下一页' })); await screen.findByRole('img', { name: /第 2 页/ });
    fireEvent.change(screen.getByRole('combobox', { name: 'PDF 缩放' }), { target: { value: '1.5' } }); await screen.findByRole('img', { name: /第 2 页/ });
    const pages = screen.getByRole('region', { name: 'PDF 页面，可滚动查看' }); pages.scrollTop = 210; pages.scrollLeft = 64; fireEvent.scroll(pages);
    view.unmount(); const resumed = pdfFixture(); render(<MaterialPdf blob={blob} title="固定报告" reading={reading}/>);
    expect(await screen.findByRole('img', { name: '固定报告，第 2 页' })).toBeVisible(); expect(screen.getByRole('combobox', { name: 'PDF 缩放' })).toHaveValue('1.5');
    expect(resumed.getPage).toHaveBeenCalledWith(2); expect(screen.getByRole('region', { name: 'PDF 页面，可滚动查看' }).scrollTop).toBe(210);
    expect(screen.getByRole('region', { name: 'PDF 页面，可滚动查看' }).scrollLeft).toBe(64);
  });
  it('does not render a one-pixel PDF when the containing pane is hidden', async () => {
    const b = pdfFixture(); const blob = pdfBlob(); const view = render(<MaterialPdf blob={blob} title="报告"/>); await screen.findByRole('img'); const count = b.draw.mock.calls.length;
    view.rerender(<MaterialPdf blob={blob} title="报告" visible={false}/>); await act(async () => { width = 0; resize(); }); expect(b.draw).toHaveBeenCalledTimes(count);
    view.rerender(<MaterialPdf blob={blob} title="报告"/>); await act(async () => { width = 324; resize(); });
    await waitFor(() => expect(b.draw).toHaveBeenLastCalledWith(expect.objectContaining({ viewport: { width: 300, height: 400 } })));
  });
  it('renders the actual page canvas with page count, navigation and zoom instead of a native PDF iframe', async () => {
    const b = pdfFixture(); const blob = pdfBlob(); const view = render(<MaterialPdf blob={blob} title="研究报告 · PDF v2"/>);
    expect(await screen.findByRole('img', { name: '研究报告 · PDF v2，第 1 页' })).toBeVisible();
    expect(load).toHaveBeenCalledWith(blob); expect(b.getPage).toHaveBeenCalledWith(1);
    expect(b.draw).toHaveBeenCalledWith(expect.objectContaining({ canvas: expect.any(HTMLCanvasElement), canvasContext: context, viewport: { width: 600, height: 800 } }));
    expect(screen.getByText('第 1 / 3 页')).toBeVisible(); expect(screen.getByRole('button', { name: '上一页' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    expect(await screen.findByRole('img', { name: /第 2 页/ })).toBeVisible(); expect(b.getPage).toHaveBeenLastCalledWith(2);
    fireEvent.change(screen.getByRole('combobox', { name: 'PDF 缩放' }), { target: { value: '1.5' } });
    await waitFor(() => expect(b.draw).toHaveBeenLastCalledWith(expect.objectContaining({ viewport: { width: 1200, height: 1600 } })));
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    expect(await screen.findByRole('img', { name: /第 3 页/ })).toBeVisible(); expect(screen.getByRole('button', { name: '下一页' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '上一页' })); await screen.findByRole('img', { name: /第 2 页/ });
    expect(document.querySelector('iframe')).toBeNull(); view.unmount(); expect(b.destroy).toHaveBeenCalledOnce(); expect(observers.length).toBeGreaterThan(0); expect(observers.every(observer => observer.disconnect.mock.calls.length === 1)).toBe(true);
  });
  it('fits the current page again when the reading pane changes width', async () => {
    const b = pdfFixture(); render(<MaterialPdf blob={pdfBlob()} title="报告"/>); await screen.findByRole('img');
    await act(async () => { width = 324; resize(); });
    await waitFor(() => expect(b.draw).toHaveBeenLastCalledWith(expect.objectContaining({ viewport: { width: 300, height: 400 } })));
  });
  it('shows document loading errors with a retry and never passes raw parser internals to the user', async () => {
    const b = pdfFixture(); load.mockRejectedValueOnce(new Error('private parser internals'));
    render(<MaterialPdf blob={pdfBlob()} title="报告"/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('PDF 暂时无法读取'); expect(screen.queryByText('private parser internals')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重新加载 PDF' })); await screen.findByRole('img'); expect(load).toHaveBeenCalledTimes(2); expect(b.draw).toHaveBeenCalled();
  });
  it('reports encrypted or invalid files explicitly without an indefinite loading state', async () => {
    pdfFixture(); load.mockImplementationOnce(async () => ({ promise: Promise.reject({ name: 'PasswordException' }), destroy: vi.fn(async () => undefined) } as unknown as PDFDocumentLoadingTask));
    const view = render(<MaterialPdf blob={pdfBlob()} title="加密报告"/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('此 PDF 需要密码'); expect(screen.queryByText('正在打开 PDF…')).not.toBeInTheDocument();
    load.mockRejectedValueOnce({ name: 'InvalidPDFException' }); view.rerender(<MaterialPdf blob={pdfBlob()} title="损坏报告"/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('文件内容不是可读取的 PDF');
  });
  it('does not treat a failed canvas render as a readable PDF and can retry that page', async () => {
    const b = pdfFixture(); b.draw.mockImplementationOnce(() => ({ promise: Promise.reject(new Error('render failed')), cancel: b.cancel } as unknown as RenderTask));
    render(<MaterialPdf blob={pdfBlob()} title="报告"/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('第 1 页未能显示'); expect(screen.queryByRole('img')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试此页' })); expect(await screen.findByRole('img')).toBeVisible();
  });
  it('cancels an obsolete page render and ignores its completion after navigation', async () => {
    const b = pdfFixture(); const pending = deferred<void>(); b.draw.mockReturnValueOnce({ promise: pending.promise, cancel: b.cancel } as unknown as RenderTask);
    const view = render(<MaterialPdf blob={pdfBlob()} title="报告"/>); await waitFor(() => expect(b.draw).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole('button', { name: '下一页' })); expect(await screen.findByRole('img', { name: /第 2 页/ })).toBeVisible(); expect(b.cancel).toHaveBeenCalled();
    await act(async () => pending.resolve()); expect(screen.queryByRole('img', { name: /第 1 页/ })).not.toBeInTheDocument(); view.unmount(); expect(b.destroy).toHaveBeenCalledOnce();
  });
  it('destroys a late loading task after unmount and a replaced document without showing stale pages', async () => {
    const b = pdfFixture(); const pending = deferred<PDFDocumentLoadingTask>(); load.mockReturnValueOnce(pending.promise);
    const view = render(<MaterialPdf blob={pdfBlob()} title="旧报告"/>); view.unmount();
    await act(async () => pending.resolve(b.task)); expect(b.destroy).toHaveBeenCalledOnce(); expect(b.getPage).not.toHaveBeenCalled();
    const next = pdfFixture(); const current = render(<MaterialPdf blob={pdfBlob()} title="新版报告"/>); await screen.findByRole('img');
    load.mockReturnValueOnce(new Promise(() => undefined)); current.rerender(<MaterialPdf blob={pdfBlob()} title="另一个版本"/>);
    expect(screen.queryByRole('img')).not.toBeInTheDocument(); expect(next.destroy).toHaveBeenCalledOnce();
  });

  it('renders PdfEvidenceChip for valid pdf_page_text references, jumps on click and supports removal', async () => {
    const b = pdfFixture();
    const pdfRef = (page: number): MaterialEvidenceRef => ({
      owner: { project_id: 'p', conversation_id: 'c' },
      material: { material_id: 'mat-pdf', version: '2' },
      content_digest: 'a'.repeat(64),
      integrity_origin: 'captured_file',
      location: {
        kind: 'pdf_page_text',
        page,
        extractor_id: 'pdf-extract@0.12.1',
        configuration_id: 'strict',
        text_digest: 'b'.repeat(64),
        start_byte: '10',
        end_byte: '40',
      },
    });
    const textSpanRef: MaterialEvidenceRef = {
      owner: { project_id: 'p', conversation_id: 'c' },
      material: { material_id: 'mat-md', version: '1' },
      content_digest: 'c'.repeat(64),
      integrity_origin: 'authoritative_inline_record',
      location: { kind: 'text_span', start_byte: '0', end_byte: '12' },
    };
    const onJumpToEvidence = vi.fn();
    const onRemoveEvidence = vi.fn();

    render(
      <MaterialPdf
        blob={pdfBlob()}
        title="消融实验论文"
        evidenceReferences={[
          {
            reference: pdfRef(3),
            title: '消融实验论文',
            quote: 'Table 2 compares four random seeds.',
            kind: 'table',
          },
          textSpanRef,
          {
            reference: pdfRef(0),
            title: '无效页码',
          },
        ]}
        onJumpToEvidence={onJumpToEvidence}
        onRemoveEvidence={onRemoveEvidence}
      />,
    );

    expect(await screen.findByRole('img', { name: '消融实验论文，第 1 页' })).toBeVisible();
    const chipsRegion = screen.getByRole('region', { name: 'PDF 证据引用' });
    expect(chipsRegion).toBeInTheDocument();
    expect(screen.getByText('p.3')).toBeInTheDocument();
    expect(screen.getByText('Table 2 compares four random seeds.')).toBeInTheDocument();
    expect(screen.queryByText('无效页码')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /^消融实验论文/u }));
    expect(await screen.findByRole('img', { name: '消融实验论文，第 3 页' })).toBeVisible();
    expect(b.getPage).toHaveBeenLastCalledWith(3);
    expect(onJumpToEvidence).toHaveBeenCalledWith(expect.objectContaining({ page: 3, materialId: 'mat-pdf' }));

    fireEvent.click(screen.getByRole('button', { name: '移除 PDF 引用 消融实验论文 第 3 页' }));
    expect(onRemoveEvidence).toHaveBeenCalledWith(expect.objectContaining({ page: 3, materialId: 'mat-pdf' }));
    expect(screen.getByRole('img', { name: '消融实验论文，第 3 页' })).toBeVisible();
  });

  it('offers remove only on draft pins, keeps sent citations jump-only and cites the page on screen', async () => {
    pdfFixture(); const onRemoveEvidence = vi.fn(); const onCitePage = vi.fn();
    const ref = (page: number, version: string): MaterialEvidenceRef => ({
      owner: { project_id: 'p', conversation_id: 'c' }, material: { material_id: 'mat-pdf', version }, content_digest: 'a'.repeat(64), integrity_origin: 'captured_file',
      location: { kind: 'pdf_page_text', page, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '8' },
    });
    render(<MaterialPdf blob={pdfBlob()} title="论文 · PDF v2" onRemoveEvidence={onRemoveEvidence} onCitePage={onCitePage} evidenceReferences={[
      { reference: ref(2, '2'), title: '论文', quote: '草稿摘录', origin: 'draft', currentMaterialVersion: '2' },
      { reference: ref(3, '1'), title: '论文', origin: 'message', currentMaterialVersion: '2' },
    ]}/>);
    await screen.findByRole('img', { name: '论文 · PDF v2，第 1 页' });
    expect(screen.getByText('待发送')).toBeVisible(); expect(screen.getByText('草稿摘录')).toBeVisible();
    expect(screen.getByRole('button', { name: '移除 PDF 引用 论文 第 2 页' })).toBeEnabled();
    expect(screen.queryByRole('button', { name: '移除 PDF 引用 论文 第 3 页' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByText('基于旧版 v1'));
    expect(await screen.findByRole('img', { name: '论文 · PDF v2，第 3 页' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '引用本页文字' })); expect(onCitePage).toHaveBeenCalledWith(3);
    fireEvent.click(screen.getByRole('button', { name: '移除 PDF 引用 论文 第 2 页' }));
    expect(onRemoveEvidence).toHaveBeenCalledWith(expect.objectContaining({ page: 2, materialVersion: '2' }));
  });

  it('keeps page citing and pin removal disabled while the composer cannot accept them', async () => {
    pdfFixture(); const onCitePage = vi.fn(); const onRemoveEvidence = vi.fn();
    const reference: MaterialEvidenceRef = {
      owner: { project_id: 'p', conversation_id: 'c' }, material: { material_id: 'mat-pdf', version: '2' }, content_digest: 'a'.repeat(64), integrity_origin: 'captured_file',
      location: { kind: 'pdf_page_text', page: 1, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '8' },
    };
    render(<MaterialPdf blob={pdfBlob()} title="论文" onCitePage={onCitePage} citePageDisabled onRemoveEvidence={onRemoveEvidence} removeEvidenceDisabled evidenceReferences={[{ reference, origin: 'draft' }]}/>);
    await screen.findByRole('img', { name: '论文，第 1 页' });
    const cite = screen.getByRole('button', { name: '引用本页文字' }); expect(cite).toBeDisabled(); fireEvent.click(cite); expect(onCitePage).not.toHaveBeenCalled();
    const remove = screen.getByRole('button', { name: '移除 PDF 引用 论文 第 1 页' }); expect(remove).toBeDisabled(); fireEvent.click(remove); expect(onRemoveEvidence).not.toHaveBeenCalled();
  });

  it('draws a strict-CSP SVG bbox drag selection, enforces minimum size, and emits normalized coordinates', async () => {
    // jsdom lacks PointerEvent (which inherits clientX/clientY/button from MouseEvent in real browsers).
    if (typeof window.PointerEvent === 'undefined') {
      class TestPointerEvent extends MouseEvent {
        readonly pointerId: number;
        constructor(type: string, init: MouseEventInit & { pointerId?: number } = {}) {
          super(type, init);
          this.pointerId = init.pointerId ?? 0;
        }
      }
      vi.stubGlobal('PointerEvent', TestPointerEvent);
    }
    pdfFixture();
    const onPinBbox = vi.fn(async () => true);
    const { container } = render(<MaterialPdf blob={pdfBlob()} title="图表论文" onPinBbox={onPinBbox} />);
    await screen.findByRole('img', { name: '图表论文，第 1 页' });

    fireEvent.click(screen.getByRole('button', { name: '框选图表区域' }));
    expect(screen.getByRole('button', { name: '退出框选' })).toHaveAttribute('aria-pressed', 'true');
    const overlay = container.querySelector('svg.pdf-bbox-overlay') as SVGSVGElement;
    expect(overlay).not.toBeNull();
    expect(overlay.getAttribute('viewBox')).toBe('0 0 1 1');
    vi.spyOn(overlay, 'getBoundingClientRect').mockReturnValue({
      left: 100, top: 50, width: 400, height: 500, right: 500, bottom: 550, x: 100, y: 50, toJSON: () => ({}),
    });

    // Drag smaller than 2% is rejected honestly without emitting.
    fireEvent(overlay, new PointerEvent('pointerdown', { bubbles: true, pointerId: 1, button: 0, clientX: 120, clientY: 80 }));
    fireEvent(overlay, new PointerEvent('pointerup', { bubbles: true, pointerId: 1, button: 0, clientX: 124, clientY: 84 }));
    expect(onPinBbox).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('框选区域过小');

    // Valid drag draws a live draft rect and emits normalized bbox on release.
    fireEvent(overlay, new PointerEvent('pointerdown', { bubbles: true, pointerId: 2, button: 0, clientX: 140, clientY: 150 }));
    fireEvent(overlay, new PointerEvent('pointermove', { bubbles: true, pointerId: 2, button: 0, clientX: 340, clientY: 400 }));
    const draftRect = container.querySelector('rect.pdf-bbox-draft');
    expect(draftRect).not.toBeNull();
    expect(Number(draftRect!.getAttribute('x'))).toBeCloseTo(0.1, 4);
    expect(Number(draftRect!.getAttribute('y'))).toBeCloseTo(0.2, 4);
    expect(Number(draftRect!.getAttribute('width'))).toBeCloseTo(0.5, 4);
    expect(Number(draftRect!.getAttribute('height'))).toBeCloseTo(0.5, 4);

    fireEvent(overlay, new PointerEvent('pointerup', { bubbles: true, pointerId: 2, button: 0, clientX: 340, clientY: 400 }));
    await waitFor(() => expect(onPinBbox).toHaveBeenCalledWith({
      page: 1,
      bbox: { x: 0.1, y: 0.2, width: 0.5, height: 0.5 },
    }));
    expect(container.querySelector('rect.pdf-bbox-highlight')).not.toBeNull();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('highlights the target bbox on jump-back from both targetBbox prop and chip clicks', async () => {
    pdfFixture();
    const bbox = { x: 0.15, y: 0.25, width: 0.45, height: 0.3 };
    const chipBbox = { x: 0.2, y: 0.5, width: 0.5, height: 0.25 };
    const ref: MaterialEvidenceRef = {
      owner: { project_id: 'p', conversation_id: 'c' },
      material: { material_id: 'mat-pdf', version: '1' },
      content_digest: 'a'.repeat(64),
      integrity_origin: 'captured_file',
      location: { kind: 'pdf_page_text', page: 3, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '0', bbox: chipBbox },
    };
    const { container } = render(
      <MaterialPdf
        blob={pdfBlob()}
        title="高亮论文"
        targetPage={2}
        targetBbox={bbox}
        evidenceReferences={[{ reference: ref, title: '高亮论文', origin: 'message' }]}
      />,
    );
    await screen.findByRole('img', { name: '高亮论文，第 2 页' });
    const initialHighlight = container.querySelector('rect.pdf-bbox-highlight');
    expect(initialHighlight).not.toBeNull();
    expect(Number(initialHighlight!.getAttribute('x'))).toBeCloseTo(0.15, 4);
    expect(Number(initialHighlight!.getAttribute('y'))).toBeCloseTo(0.25, 4);

    // Click the chip for page 3 with a different bbox and verify highlight moves to page 3.
    expect(screen.getByText('图表选区')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /^高亮论文/u }));
    await screen.findByRole('img', { name: '高亮论文，第 3 页' });
    const movedHighlight = container.querySelector('rect.pdf-bbox-highlight');
    expect(movedHighlight).not.toBeNull();
    expect(Number(movedHighlight!.getAttribute('x'))).toBeCloseTo(0.2, 4);
    expect(Number(movedHighlight!.getAttribute('y'))).toBeCloseTo(0.5, 4);
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('opens the selectable page text layer and pins selected text with UTF-16 offsets', async () => {
    pdfFixture();
    const onLoadSelectableText = vi.fn(async () => ({ text: 'Figure 2: Ablation accuracy 94.2%', authoritative: true }));
    const onPinTextSelection = vi.fn(async () => true);
    render(
      <MaterialPdf
        blob={pdfBlob()}
        title="划选论文"
        onLoadSelectableText={onLoadSelectableText}
        onPinTextSelection={onPinTextSelection}
      />,
    );
    await screen.findByRole('img', { name: '划选论文，第 1 页' });

    fireEvent.click(screen.getByRole('button', { name: '划选本页文字' }));
    const textBox = await screen.findByLabelText('第 1 页可选正文');
    expect(textBox).toHaveTextContent('Figure 2: Ablation accuracy 94.2%');

    const textNode = textBox.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 10);
    range.setEnd(textNode, 33);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    fireEvent.mouseUp(textBox);

    fireEvent.click(await screen.findByRole('button', { name: '引用选中文字' }));
    await waitFor(() => expect(onPinTextSelection).toHaveBeenCalledWith(expect.objectContaining({
      page: 1,
      text: 'Ablation accuracy 94.2%',
      startUtf16: 10,
      endUtf16: 33,
      authoritative: true,
    })));
  });
});
