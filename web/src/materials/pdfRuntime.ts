import type { PDFDocumentLoadingTask } from 'pdfjs-dist';
import workerUrl from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs?url';

/** PDF code and its worker load only for a PDF preview; the worker never receives API credentials or workspace paths. */
export async function loadMaterialPdf(blob: Blob): Promise<PDFDocumentLoadingTask> {
  const [pdf, bytes] = await Promise.all([import('pdfjs-dist/legacy/build/pdf.mjs'), blob.arrayBuffer()]);
  pdf.GlobalWorkerOptions.workerSrc = workerUrl;
  const resources = new URL(`${import.meta.env.BASE_URL}pdfjs/${pdf.version}/`, document.baseURI);
  return pdf.getDocument({
    data: new Uint8Array(bytes), enableXfa: false, stopAtErrors: true,
    cMapUrl: new URL('cmaps/', resources).href, cMapPacked: true,
    standardFontDataUrl: new URL('standard_fonts/', resources).href,
    wasmUrl: new URL('wasm/', resources).href, iccUrl: new URL('iccs/', resources).href,
  });
}
