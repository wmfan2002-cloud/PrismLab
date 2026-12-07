import { act, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { Blob as NodeBlob } from 'node:buffer';
import { webcrypto } from 'node:crypto';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { material } from '../test/materialFixtures';
import ChatComposer from '../chat/ChatComposer';
import MaterialExcerpt from './MaterialExcerpt';
import MaterialEvidenceHistory from './MaterialEvidenceHistory';
import EvidenceSourceDialog from './EvidenceSourceDialog';
import MessageEvidence from './MessageEvidence';
import { EvidenceContext } from './context';
import { useDraftReferences } from './useDraftReferences';
import { clearObservedMaterialMeta, draftPinRemover, observeMaterialMeta, readerEvidenceItems, useContentDigest } from './readerEvidence';
import { evidenceKey, type MaterialEvidenceRef, type PreparedEvidence, type TextExcerpt } from './types';

const owner = { project_id: 'p', conversation_id: 'one' };
function reference(overrides: Partial<MaterialEvidenceRef> = {}): MaterialEvidenceRef { return { owner, material: { material_id: 'material-plan', version: '1' }, content_digest: 'a'.repeat(64), integrity_origin: 'authoritative_inline_record', location: { kind: 'text_span', start_byte: '0', end_byte: '4' }, ...overrides }; }
const excerpt = (): TextExcerpt => ({ reference: reference(), text: '原文🧪\r\n', start_line: 1, end_line: 1, total_lines: 2, next_cursor: null });
function client() { return new ApiClient('synthetic', vi.fn()).forConversation('p', 'one'); }
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); clearObservedMaterialMeta(); });

describe('version-bound material evidence', () => {
  it('pages exact-version prepared history and labels delivery as unknown', async () => {
    const api = client(); const row: PreparedEvidence = { sequence: '1', evidence_id: 'fact-one', owner, session_id: 's', attempt_id: 'a', turn_id: 't', instance_id: 'worker', role: 'executor', task_id: 'task-one', run_id: 'run-one', revision: 1, reference: reference(), prepared_at_ms: '1', status: 'result_prepared', transport: 'unknown' };
    const read = vi.spyOn(api, 'materialEvidenceHistory').mockResolvedValueOnce({ items: [row], next_after: '1' }).mockResolvedValueOnce({ items: [{ ...row, evidence_id: 'fact-two', sequence: '2' }], next_after: null });
    const open = vi.fn(); render(<EvidenceContext.Provider value={{ owner, locked: false, add: vi.fn(), open }}><MaterialEvidenceHistory api={api} projectId="p" materialId="material-plan" version="1" connected/></EvidenceContext.Provider>);
    expect(read).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: 'Agent 取证记录' }));
    expect(await screen.findByText('已准备 · 传输未知')).toBeVisible(); expect(screen.getByText(/任务 task-one · 运行 run-one/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '继续读取记录' })); await screen.findByRole('button', { name: 'Agent 取证记录 · 2' });
    expect(read.mock.calls[1].slice(0, 4)).toEqual(['p', 'material-plan', '1', '1']); expect(screen.getAllByText('已准备 · 传输未知')).toHaveLength(2);
    fireEvent.click(screen.getAllByRole('button', { name: 'v1 · 原文片段' })[1]); expect(open).toHaveBeenCalledWith(reference());
  });
  it('rejects a historical result for another material version', async () => {
    const api = client(); vi.spyOn(api, 'materialEvidenceHistory').mockResolvedValue({ items: [{ owner, reference: reference({ material: { material_id: 'material-plan', version: '2' } }) } as PreparedEvidence], next_after: null });
    render(<MaterialEvidenceHistory api={api} projectId="p" materialId="material-plan" version="1" connected/>); fireEvent.click(screen.getByRole('button', { name: 'Agent 取证记录' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('不属于当前资料版本'); expect(screen.queryByText('已准备 · 传输未知')).not.toBeInTheDocument();
  });
  it('reads only on request, preserves exact text and attaches the structured reference without sending', async () => {
    const api = client(); const read = vi.spyOn(api, 'materialTextExcerpt').mockResolvedValue(excerpt()); const add = vi.fn(() => true);
    render(<EvidenceContext.Provider value={{ owner, locked: false, add, open: vi.fn() }}><MaterialExcerpt api={api} projectId="p" material={material()} connected onFailure={vi.fn()}/></EvidenceContext.Provider>);
    expect(read).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '引用原文片段' }));
    fireEvent.click(screen.getByRole('button', { name: '读取片段' }));
    expect(await screen.findByLabelText('原文片段')).toHaveTextContent('原文🧪');
    expect(screen.getByLabelText('原文片段').textContent).toBe('原文🧪\r\n');
    fireEvent.click(screen.getByRole('button', { name: '附到消息' }));
    expect(add).toHaveBeenCalledWith({ reference: reference(), title: material().title, preview: '原文🧪\r\n' });
    expect(screen.getByRole('button', { name: '附到消息' })).toBeDisabled();
  });
  it('re-enables attaching when a composer draft chip is removed from receiver.drafts', async () => {
    const api = client();
    vi.spyOn(api, 'materialTextExcerpt').mockResolvedValue(excerpt());
    const draftItem = { reference: reference(), title: material().title, preview: '原文🧪\r\n' };
    const add = vi.fn(() => true);
    const props = { api, projectId: 'p', material: material(), connected: true, onFailure: vi.fn() };
    const { rerender } = render(
      <EvidenceContext.Provider value={{ owner, locked: false, add, open: vi.fn(), drafts: [] }}>
        <MaterialExcerpt {...props}/>
      </EvidenceContext.Provider>,
    );
    fireEvent.click(screen.getByRole('button', { name: '引用原文片段' }));
    fireEvent.click(screen.getByRole('button', { name: '读取片段' }));
    await screen.findByLabelText('原文片段');

    const attach = screen.getByRole('button', { name: '附到消息' });
    expect(attach).toBeEnabled();
    fireEvent.click(attach);
    expect(add).toHaveBeenCalledOnce();

    rerender(
      <EvidenceContext.Provider value={{ owner, locked: false, add, open: vi.fn(), drafts: [draftItem] }}>
        <MaterialExcerpt {...props}/>
      </EvidenceContext.Provider>,
    );
    expect(screen.getByRole('button', { name: '附到消息' })).toBeDisabled();
    expect(screen.getByText('已附到消息草稿')).toBeVisible();

    rerender(
      <EvidenceContext.Provider value={{ owner, locked: false, add, open: vi.fn(), drafts: [] }}>
        <MaterialExcerpt {...props}/>
      </EvidenceContext.Provider>,
    );
    expect(screen.getByRole('button', { name: '附到消息' })).toBeEnabled();
    expect(screen.queryByText('已附到消息草稿')).not.toBeInTheDocument();
  });
  it('rejects wrong ownership and keeps a retryable failure instead of offering the quote', async () => {
    const api = client(); vi.spyOn(api, 'materialTextExcerpt').mockResolvedValue({ ...excerpt(), reference: reference({ owner: { ...owner, conversation_id: 'other' } }) }); const failure = vi.fn();
    render(<MaterialExcerpt api={api} projectId="p" material={material()} connected onFailure={failure}/>);
    fireEvent.click(screen.getByRole('button', { name: '引用原文片段' })); fireEvent.click(screen.getByRole('button', { name: '读取片段' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('不属于这个资料版本'); expect(failure).toHaveBeenCalledOnce(); expect(screen.queryByLabelText('原文片段')).not.toBeInTheDocument();
  });
  it('does not display a late result after the selected material version changes', async () => {
    const api = client(); let resolve!: (value: TextExcerpt) => void; const read = vi.spyOn(api, 'materialTextExcerpt').mockImplementation(() => new Promise(yes => { resolve = yes; }));
    const props = { api, projectId: 'p', connected: true, onFailure: vi.fn() };
    const view = render(<MaterialExcerpt {...props} material={material()}/>);
    fireEvent.click(screen.getByRole('button', { name: '引用原文片段' })); fireEvent.click(screen.getByRole('button', { name: '读取片段' }));
    view.rerender(<MaterialExcerpt {...props} material={material({ version: '2' })}/>);
    await act(async () => resolve(excerpt())); expect(read.mock.calls[0][4]?.aborted).toBe(true); expect(screen.queryByLabelText('原文片段')).not.toBeInTheDocument();
  });
  it('keeps PDF pages physical and displays no extractable text without guessing OCR status', async () => {
    const api = client(); const pdf = material({ kind: 'workspace_file', content: { ...material().content, preview: 'pdf', media_type: 'application/pdf', text: null } });
    const read = vi.spyOn(api, 'materialPdfExcerpt').mockResolvedValue({ reference: reference({ location: { kind: 'pdf_page_text', page: 3, start_byte: '0', end_byte: '0', extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64) } }), text: '', page: 3, total_pages: 5, next_cursor: null, status: 'no_extractable_text' });
    render(<MaterialExcerpt api={api} projectId="p" material={pdf} connected onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: '提取页内文字' })); fireEvent.change(screen.getByLabelText('物理页码'), { target: { value: '3' } }); fireEvent.click(screen.getByRole('button', { name: '读取本页' }));
    expect(await screen.findByText(/第 3 \/ 5 页/)).toBeVisible(); expect(screen.getByText(/没有可提取的文字/)).toBeVisible(); expect(screen.queryByRole('button', { name: '附到消息' })).not.toBeInTheDocument(); expect(read.mock.calls[0][3].page).toBe(3);
  });
  it('resolves the exact reference before displaying its source and recovers a missing source', async () => {
    const api = client(); vi.spyOn(api, 'material').mockResolvedValue(material()); const resolve = vi.spyOn(api, 'resolveMaterialEvidence').mockRejectedValueOnce(new ApiError('missing', '原文版本暂不可用', 409)).mockResolvedValue({ reference: reference(), text: '已核对原文' });
    render(<EvidenceSourceDialog api={api} projectId="p" reference={reference()} connected onClose={vi.fn()} onFailure={vi.fn()}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('原文版本暂不可用'); expect(screen.queryByLabelText('已核对引用原文')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重新核对来源' }));
    expect(await screen.findByLabelText('已核对引用原文')).toHaveTextContent('已核对原文'); expect(resolve.mock.calls[1][1]).toEqual(reference());
  });
  it('computes exact UTF-8 byte spans when pinning a selected substring in MaterialExcerpt', async () => {
    const api = client();
    const pdf = material({ kind: 'workspace_file', content: { ...material().content, preview: 'pdf', media_type: 'application/pdf', text: null } });
    const fullText = '前缀：核心结论🧪尾注';
    const pdfRef = reference({
      integrity_origin: 'captured_file',
      location: { kind: 'pdf_page_text', page: 2, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '20', end_byte: '51' },
    });
    vi.spyOn(api, 'materialPdfExcerpt').mockResolvedValue({ reference: pdfRef, text: fullText, page: 2, total_pages: 4, next_cursor: null, status: 'text' });
    const add = vi.fn(() => true);
    render(<EvidenceContext.Provider value={{ owner, locked: false, add, open: vi.fn() }}><MaterialExcerpt api={api} projectId="p" material={pdf} connected onFailure={vi.fn()}/></EvidenceContext.Provider>);
    fireEvent.click(screen.getByRole('button', { name: '提取页内文字' }));
    fireEvent.change(screen.getByLabelText('物理页码'), { target: { value: '2' } });
    fireEvent.click(screen.getByRole('button', { name: '读取本页' }));
    const pre = await screen.findByLabelText('原文片段');
    const textNode = pre.firstChild!;
    const range = document.createRange();
    // Select '核心结论🧪' (UTF-16 indices 3..9; UTF-8 bytes inside fullText are 9..25, plus base 20 -> 29..45).
    range.setStart(textNode, 3);
    range.setEnd(textNode, 9);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    fireEvent.mouseUp(pre);
    fireEvent.click(await screen.findByRole('button', { name: '引用选中文字' }));
    expect(add).toHaveBeenCalledWith({
      reference: {
        ...pdfRef,
        location: { ...pdfRef.location, start_byte: '29', end_byte: '45' },
      },
      title: pdf.title,
      preview: '核心结论🧪',
    });
  });
  it('renders PDF message citations as clickable PdfEvidenceChip with bbox tag and stale-version badge', async () => {
    const open = vi.fn();
    const bbox = { x: 0.1, y: 0.2, width: 0.5, height: 0.35 };
    const pdfRef = reference({
      material: { material_id: 'paper-1', version: '1' },
      integrity_origin: 'captured_file',
      location: { kind: 'pdf_page_text', page: 4, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '0', bbox },
    });
    observeMaterialMeta(owner, 'paper-1', { title: '消融实验论文', latestVersion: '3' });
    const { container } = render(
      <EvidenceContext.Provider value={{ owner, locked: false, add: vi.fn(), open }}>
        <MessageEvidence values={[pdfRef]} />
      </EvidenceContext.Provider>,
    );
    expect(screen.getByText('消融实验论文')).toBeVisible();
    expect(screen.getByText('p.4')).toBeVisible();
    expect(screen.getByText('图表选区')).toBeVisible();
    expect(screen.getByText('基于旧版 v1')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /消融实验论文/u }));
    expect(open).toHaveBeenCalledWith(pdfRef);
  });
});

describe('PDF reader chips', () => {
  const page = (n: number) => reference({ location: { kind: 'pdf_page_text', page: n, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '4' } });
  it('lists each reference once and keeps a re-pinned citation as the removable draft', () => {
    const remove = vi.fn();
    const context = { owner, locked: false, add: vi.fn(), open: vi.fn(), remove, drafts: [{ reference: page(2), title: '计划', preview: '摘录' }], cited: [page(4), page(2), reference()] };
    const items = readerEvidenceItems(context, () => true, { title: '计划', currentMaterialVersion: '3' });
    expect(items.map(item => [item.origin, item.reference.location.kind === 'pdf_page_text' && item.reference.location.page, item.quote, item.currentMaterialVersion])).toEqual([['draft', 2, '摘录', '3'], ['message', 4, undefined, '3']]);
    draftPinRemover(context)?.({ reference: page(2) }); expect(remove).toHaveBeenCalledWith(evidenceKey(page(2)));
    expect(readerEvidenceItems(null, () => true, { title: '计划' })).toEqual([]); expect(draftPinRemover({ ...context, remove: undefined })).toBeUndefined();
  });
  it('hashes the open bytes in content_digest form so a live PDF shows only evidence from identical bytes', async () => {
    vi.stubGlobal('crypto', webcrypto);
    const blob = new NodeBlob(['abc']) as unknown as Blob;
    const { result } = renderHook(() => useContentDigest(blob));
    await waitFor(() => expect(result.current).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'));
  });
  it('keeps only PDF page references of this conversation that the open reader accepts', () => {
    const context = { owner, locked: false, add: vi.fn(), open: vi.fn(), drafts: [{ reference: reference(), title: '计划', preview: '第一行' }], cited: [
      { ...page(1), owner: { project_id: 'p', conversation_id: 'two' } }, { ...page(2), owner: { project_id: 'other', conversation_id: 'one' } },
      { ...page(3), material: { material_id: 'material-other', version: '1' } }, page(5),
    ] };
    const items = readerEvidenceItems(context, ref => ref.material.material_id === 'material-plan', { title: '计划' });
    expect(items.map(item => [item.origin, item.reference.location.kind === 'pdf_page_text' && item.reference.location.page])).toEqual([['message', 5]]);
  });
});

describe('reference drafts', () => {
  it('isolates conversations, deduplicates exact identities, and preserves a queue copy after clearing the composer', () => {
    const key = `draft-${crypto.randomUUID()}`; const hook = renderHook(({ scope }) => useDraftReferences(scope), { initialProps: { scope: key } });
    const item = { reference: reference(), title: 'source', preview: 'text' };
    act(() => { hook.result.current.add(item); hook.result.current.add(item); }); expect(hook.result.current.value.evidence).toHaveLength(1);
    const queued = hook.result.current.value; hook.rerender({ scope: `${key}-other` }); expect(hook.result.current.value.evidence).toHaveLength(0);
    hook.rerender({ scope: key }); expect(hook.result.current.value.evidence).toHaveLength(1);
    act(() => hook.result.current.clear()); expect(queued.evidence).toEqual([item]); expect(hook.result.current.value.evidence).toHaveLength(0);
    act(() => hook.result.current.replace(queued)); act(() => hook.result.current.remove(evidenceKey(item.reference))); expect(hook.result.current.value.evidence).toHaveLength(0);
  });
  it('bounds references and retains resource versions independently from draft text', () => {
    const key = `bounded-${crypto.randomUUID()}`;
    const fixed = renderHook(() => useDraftReferences(key));
    act(() => fixed.result.current.clear());
    for (let n = 1; n <= 8; n++) act(() => { expect(fixed.result.current.add({ reference: reference({ material: { material_id: 'material-plan', version: String(n) } }), title: 'source', preview: '' })).toBe(true); });
    act(() => { expect(fixed.result.current.add({ reference: reference({ material: { material_id: 'material-plan', version: '9' } }), title: 'source', preview: '' })).toBe(false); });
    const resource = { source: 'library' as const, kind: 'skill' as const, name: 'Review', resource_id: 'review', version: '9007199254740993' };
    act(() => { fixed.result.current.addResource(resource); fixed.result.current.addResource(resource); }); expect(fixed.result.current.value.resources).toEqual([resource]); act(() => fixed.result.current.clear());
  });
  it('allows a reference-only message while leaving an empty ordinary composer disabled', () => {
    const send = vi.fn(); const props = { value: '', onChange: vi.fn(), onSend: send, canSend: true, canStop: false, onStop: vi.fn() };
    const view = render(<ChatComposer {...props}/>); expect(screen.getByLabelText('发送消息')).toBeDisabled();
    view.rerender(<ChatComposer {...props} hasAttachments attachments={<span>引用 v1</span>}/>); fireEvent.click(screen.getByLabelText('发送消息')); expect(send).toHaveBeenCalledOnce();
  });
});
