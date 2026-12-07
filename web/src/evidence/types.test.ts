import { describe, expect, it } from 'vitest';
import {
  byteSpanToUtf16,
  evidenceKey,
  evidenceLocationLabel,
  findAuthoritativeTextSpan,
  isValidNormalizedPdfBbox,
  normalizePdfBbox,
  utf16SpanToByteSpan,
  type MaterialEvidenceRef,
} from './types';

const reference: MaterialEvidenceRef = { owner: { project_id: 'p', conversation_id: 'a' }, material: { material_id: 'same', version: '1' }, content_digest: 'a'.repeat(64), integrity_origin: 'captured_file', location: { kind: 'text_span', start_byte: '0', end_byte: '3' } };
describe('exact evidence identity and source offsets', () => {
  it('maps Chinese, astral characters and CRLF without changing the source', () => {
    const text = 'A\r\n中文😀end';
    const span = byteSpanToUtf16(text, '3', '13');
    expect(span).toEqual({ start: 3, end: 7 }); expect(text.slice(span!.start, span!.end)).toBe('中文😀');
    expect(byteSpanToUtf16(text, '0', '0')).toEqual({ start: 0, end: 0 });
    expect(utf16SpanToByteSpan(text, 3, 7)).toEqual({ start: '3', end: '13' });
    expect(utf16SpanToByteSpan(text, 3, 7, 100)).toEqual({ start: '103', end: '113' });
    // Rejects splitting the astral emoji surrogate pair (UTF-16 index 6 is mid-surrogate).
    expect(utf16SpanToByteSpan(text, 3, 6)).toBeNull();
    expect(utf16SpanToByteSpan(text, 4, 4)).toBeNull();
  });
  it('rejects split characters, noncanonical offsets, overflow and out of bounds', () => {
    for (const [start, end] of [['1', '3'], ['0', '2'], ['01', '3'], ['-1', '3'], ['3', '0'], ['0', '100'], ['0', '9007199254740992']]) expect(byteSpanToUtf16('中文', start, end)).toBeNull();
    expect(byteSpanToUtf16('\ud800', '0', '3')).toBeNull();
  });
  it('separates conversations, versions, PDF derivations and normalized bboxes', () => {
    expect(evidenceKey(reference)).not.toBe(evidenceKey({ ...reference, owner: { ...reference.owner, conversation_id: 'b' } }));
    expect(evidenceKey(reference)).not.toBe(evidenceKey({ ...reference, material: { ...reference.material, version: '2' } }));
    const pdf: MaterialEvidenceRef = { ...reference, location: { ...reference.location, kind: 'pdf_page_text', page: 2, extractor_id: 'pdf', configuration_id: 'v1', text_digest: 'b'.repeat(64) } };
    expect(evidenceKey(pdf)).not.toBe(evidenceKey({ ...pdf, location: { ...pdf.location, kind: 'pdf_page_text', page: 3, extractor_id: 'pdf', configuration_id: 'v1', text_digest: 'b'.repeat(64) } }));
    expect(evidenceLocationLabel(pdf)).toBe('v1 · 第 2 页'); expect(evidenceLocationLabel(reference)).toBe('v1 · 原文片段');

    const bboxA = { x: 0.1, y: 0.2, width: 0.4, height: 0.3 };
    const bboxB = { x: 0.1, y: 0.5, width: 0.4, height: 0.3 };
    const pdfA: MaterialEvidenceRef = { ...pdf, location: { ...pdf.location, kind: 'pdf_page_text', page: 2, extractor_id: 'pdf', configuration_id: 'v1', text_digest: 'b'.repeat(64), bbox: bboxA } };
    const pdfB: MaterialEvidenceRef = { ...pdf, location: { ...pdf.location, kind: 'pdf_page_text', page: 2, extractor_id: 'pdf', configuration_id: 'v1', text_digest: 'b'.repeat(64), bbox: bboxB } };
    const pdfNullBbox: MaterialEvidenceRef = { ...pdf, location: { ...pdf.location, kind: 'pdf_page_text', page: 2, extractor_id: 'pdf', configuration_id: 'v1', text_digest: 'b'.repeat(64), bbox: null } };
    expect(evidenceKey(pdf)).toBe(evidenceKey(pdfNullBbox));
    expect(evidenceKey(pdf)).not.toBe(evidenceKey(pdfA));
    expect(evidenceKey(pdfA)).not.toBe(evidenceKey(pdfB));
    expect(evidenceLocationLabel(pdfA)).toBe('v1 · 第 2 页 · 图表选区');
  });
  it('validates and normalizes 0..=1 PDF bounding boxes matching the Rust bounds', () => {
    expect(isValidNormalizedPdfBbox({ x: 0, y: 0, width: 1, height: 1 })).toBe(true);
    expect(isValidNormalizedPdfBbox({ x: 0.5, y: 0.5, width: 0.5 + Number.EPSILON, height: 0.5 })).toBe(false);
    expect(normalizePdfBbox({ x: -0, y: 0.123456, width: 0.44444, height: 0.33336 })).toEqual({ x: 0, y: 0.1235, width: 0.4444, height: 0.3334 });
    expect(normalizePdfBbox({ x: 0.5, y: 0.5, width: 0.5 + Number.EPSILON, height: 0.5 })).toEqual({ x: 0.5, y: 0.5, width: 0.5, height: 0.5 });
    for (const invalid of [
      { x: -0.01, y: 0, width: 0.2, height: 0.2 },
      { x: 0, y: 0, width: 0, height: 0.2 },
      { x: 0.5, y: 0.5, width: 0.50005, height: 0.5 },
      { x: 0.5, y: 0.5, width: 0.5, height: 0.50005 },
      { x: 0.5, y: 0.5, width: 0.5 + 1e-9, height: 0.5 },
      { x: 0.7, y: 0.1, width: 0.4, height: 0.2 },
      { x: 0.1, y: 0.8, width: 0.2, height: 0.3 },
      { x: 0.5, y: 0.5, width: 1e-17, height: 0.2 },
      { x: 0.5, y: 0.5, width: 0.2, height: 1e-17 },
      { x: Number.NaN, y: 0, width: 0.2, height: 0.2 },
    ]) {
      expect(isValidNormalizedPdfBbox(invalid)).toBe(false);
      expect(normalizePdfBbox(invalid)).toBeNull();
    }
  });
  it('aligns browser selections back to exact authoritative UTF-8 byte spans', () => {
    const pageText = 'Intro\n实验指标\r\n精度 98.4% 🧪\nRepeat 精度 98.4%';
    const collapsed = findAuthoritativeTextSpan(pageText, '实验指标 精度 98.4% 🧪', { baseStartByte: 10 });
    expect(collapsed).not.toBeNull();
    expect(collapsed!.text).toBe('实验指标\r\n精度 98.4% 🧪');
    const roundTrip = byteSpanToUtf16(pageText, String(Number(collapsed!.startByte) - 10), String(Number(collapsed!.endByte) - 10));
    expect(pageText.slice(roundTrip!.start, roundTrip!.end)).toBe('实验指标\r\n精度 98.4% 🧪');

    const second = findAuthoritativeTextSpan(pageText, '精度 98.4%', { occurrenceHint: 0.9 });
    expect(second?.startUtf16).toBe(pageText.lastIndexOf('精度 98.4%'));
    expect(findAuthoritativeTextSpan(pageText, '不存在的段落')).toBeNull();
  });
});
