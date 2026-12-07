import { Blob as NodeBlob } from 'node:buffer';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { loadMaterialPdf } from './pdfRuntime';

beforeEach(() => vi.stubGlobal('Blob', NodeBlob));
afterEach(() => vi.unstubAllGlobals());

const pdf = vi.hoisted(() => ({ getDocument: vi.fn((_options: Record<string, unknown>) => ({ promise: Promise.resolve({ numPages: 1 }) })), GlobalWorkerOptions: { workerSrc: '' }, version: '6.4.299' }));
vi.mock('pdfjs-dist/legacy/build/pdf.mjs', () => pdf);

describe('local PDF runtime', () => {
  it('passes only authenticated snapshot bytes to a locally bundled worker with versioned font/CMap resources', async () => {
    const bytes = new Uint8Array([37, 80, 68, 70]);
    const blob = await new Response(bytes).blob(); const task = await loadMaterialPdf(blob);
    expect(task).toBe(pdf.getDocument.mock.results[0].value);
    expect(pdf.getDocument).toHaveBeenCalledWith(expect.objectContaining({
      data: bytes, enableXfa: false, stopAtErrors: true, cMapPacked: true,
      cMapUrl: expect.stringMatching(/\/pdfjs\/6\.4\.299\/cmaps\/$/),
      standardFontDataUrl: expect.stringMatching(/\/pdfjs\/6\.4\.299\/standard_fonts\/$/),
      wasmUrl: expect.stringMatching(/\/pdfjs\/6\.4\.299\/wasm\/$/),
      iccUrl: expect.stringMatching(/\/pdfjs\/6\.4\.299\/iccs\/$/),
    }));
    const options = pdf.getDocument.mock.calls[0][0]; expect(options).not.toHaveProperty('url'); expect(options).not.toHaveProperty('httpHeaders');
    expect(pdf.GlobalWorkerOptions.workerSrc).toContain('pdf.worker.min.mjs'); expect(pdf.GlobalWorkerOptions.workerSrc).not.toMatch(/^https?:/);
  });
});
