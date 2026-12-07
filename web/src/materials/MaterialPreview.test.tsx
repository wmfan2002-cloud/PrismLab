import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { Blob as NodeBlob } from 'node:buffer';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { fileMaterial, material } from '../test/materialFixtures';
import MaterialPreview from './MaterialPreview';
import type { MaterialView } from './types';
import type { PdfBboxPinSelection, PdfEvidenceReferenceItem, PdfTextPinSelection } from './MaterialPdf';
import { EvidenceContext } from '../evidence/context';
import { useDraftReferences } from '../evidence/useDraftReferences';
import type { MaterialEvidenceRef, PdfEvidenceBbox } from '../evidence/types';

type PdfProps = {
  blob: Blob;
  title: string;
  targetPage?: number;
  targetBbox?: PdfEvidenceBbox | null;
  evidenceReferences?: PdfEvidenceReferenceItem[];
  onRemoveEvidence?: (anchor: PdfEvidenceReferenceItem) => void;
  onCitePage?: (page: number) => void;
  onPinBbox?: (selection: PdfBboxPinSelection) => Promise<boolean | string | void> | boolean | string | void;
  onPinTextSelection?: (selection: PdfTextPinSelection) => Promise<boolean | string | void> | boolean | string | void;
};
// The real reader (chips, remove rule, page state) is covered by MaterialPdf.test; this stand-in reports what it receives.
vi.mock('./MaterialPdf', () => ({ default: ({ blob, title, targetPage, targetBbox, evidenceReferences = [], onRemoveEvidence, onCitePage, onPinBbox, onPinTextSelection }: PdfProps) => <section aria-label={title}>PDF 已交给内置阅读器 · {blob.size} bytes
  {targetPage !== undefined && targetBbox && <span data-testid="target-bbox">{`target:p${targetPage}:${targetBbox.x},${targetBbox.y},${targetBbox.width},${targetBbox.height}`}</span>}
  {onCitePage && <button type="button" onClick={() => onCitePage(2)}>引用本页文字</button>}
  {onPinBbox && <button type="button" onClick={() => void onPinBbox({ page: 2, bbox: { x: 0.1, y: 0.2, width: 0.5, height: 0.3 } })}>模拟框选图表</button>}
  {onPinTextSelection && <button type="button" onClick={() => void onPinTextSelection({ page: 2, text: '核心指标🧪', startUtf16: 6, endUtf16: 12, authoritative: true })}>模拟划选文字</button>}
  {evidenceReferences.map(item => <p key={JSON.stringify(item.reference)}>{`${item.origin} · v${item.reference.material.version}/${item.currentMaterialVersion} · 第 ${item.reference.location.kind === 'pdf_page_text' ? item.reference.location.page : '-'} 页${item.bbox ? ' · 图表选区' : ''}`}{onRemoveEvidence && <button type="button" onClick={() => onRemoveEvidence(item)}>移除</button>}</p>)}
</section> }));
beforeEach(() => {
  // Node Response uses the current global Blob; jsdom's Blob lacks the browser text/arrayBuffer methods.
  vi.stubGlobal('Blob', NodeBlob);
  vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: vi.fn(() => 'blob:material-test'), revokeObjectURL: vi.fn() }));
});
afterEach(() => vi.unstubAllGlobals());

function setup(value = fileMaterial(), content = 'method,score\nbase,0.4\nnew,0.6') {
  const api = new ApiClient('key'); const read = vi.spyOn(api, 'materialContent').mockImplementation(async () => new Response(content, { headers: { 'Content-Type': value.content.media_type } }).blob()); const failure = vi.fn();
  return { api, read, failure, value, render: () => render(<MaterialPreview api={api} projectId="p" material={value} connected onFailure={failure}/>) };
}

describe('immutable material previews', () => {
  it('preserves a UTF-8 BOM before mapping captured byte offsets into a file reference', async () => {
    const text = '\uFEFFhead\r\n原文🧪\r\ntail';
    const value = fileMaterial({ content: { ...fileMaterial().content, media_type: 'text/plain', file_name: 'bom.txt', byte_length: String(new TextEncoder().encode(text).length) } });
    const digest = vi.fn(async (_algorithm: AlgorithmIdentifier, _data: BufferSource) => new Uint8Array(32).fill(3).buffer);
    vi.stubGlobal('crypto', { ...crypto, subtle: { digest } });
    const target: MaterialEvidenceRef = { owner: { project_id: 'p', conversation_id: 'one' }, material: { material_id: value.material_id, version: value.version }, content_digest: '03'.repeat(32), integrity_origin: 'captured_file', location: { kind: 'text_span', start_byte: '9', end_byte: '21' } };
    const api = new ApiClient('key').forConversation('p', 'one');
    vi.spyOn(api, 'materialContent').mockResolvedValue(await new Response(text).blob());
    render(<MaterialPreview api={api} projectId="p" material={value} connected onFailure={vi.fn()} evidenceTarget={target}/>);
    expect((await screen.findByLabelText('引用的原文片段')).textContent).toBe('原文🧪\r\n');
    expect(screen.getByLabelText('源文本内容').textContent).toBe(text);
    expect(Array.from(digest.mock.calls[0][1] as Uint8Array).slice(0, 3)).toEqual([239, 187, 191]);
  });
  it('checks the displayed bytes before navigating an exact Unicode reference and refuses changed content', async () => {
    const text = 'head\r\n原文🧪\r\ntail'; const value = material({ content: { ...material().content, text } });
    const digest = vi.fn(async (_algorithm: AlgorithmIdentifier, _data: BufferSource) => new Uint8Array(32).fill(1).buffer);
    vi.stubGlobal('crypto', { ...crypto, subtle: { digest } });
    const target: MaterialEvidenceRef = { owner: { project_id: 'p', conversation_id: 'one' }, material: { material_id: value.material_id, version: '1' }, content_digest: '01'.repeat(32), integrity_origin: 'authoritative_inline_record', location: { kind: 'text_span', start_byte: '6', end_byte: '18' } };
    const api = new ApiClient('key').forConversation('p', 'one');
    const view = render(<MaterialPreview api={api} projectId="p" material={value} connected onFailure={vi.fn()} evidenceTarget={target}/>);
    expect((await screen.findByLabelText('引用的原文片段')).textContent).toBe('原文🧪\r\n');
    expect(new TextDecoder().decode(digest.mock.calls[0][1])).toBe(text);
    digest.mockResolvedValue(new Uint8Array(32).fill(2).buffer);
    view.rerender(<MaterialPreview api={api} projectId="p" material={{ ...value, content: { ...value.content, text: 'changed' } }} connected onFailure={vi.fn()} evidenceTarget={target}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('预览内容与引用版本不一致'); expect(screen.queryByLabelText('引用的原文片段')).not.toBeInTheDocument();
  });
  it('renders stored markdown without fetching and keeps embedded HTML/images inert', async () => {
    const b = setup(material({ content: { ...material().content, text: '# Saved\n\n![remote](https://tracker.example/image.png)\n\n<script>bad()</script>' } })); b.render();
    expect(screen.getByRole('heading', { name: 'Saved' })).toBeVisible(); expect(screen.getByText('[图片：remote]')).toBeVisible(); expect(screen.queryByRole('img')).not.toBeInTheDocument(); expect(b.read).not.toHaveBeenCalled();
    expect(document.querySelector('.material-preview script')).toBeNull();
  });
  it('switches saved Markdown to literal source without fetching or executing embedded markup', () => {
    const text = '# 原始记录\n\n<script>doNotRun()</script>\n\n![来源](https://example.com/image.png)';
    const b = setup(material({ content: { ...material().content, text } })); b.render();
    fireEvent.click(screen.getByRole('button', { name: '源文本' }));
    expect(screen.getByLabelText('源文本内容').textContent).toBe(text); expect(document.querySelector('.material-preview script')).toBeNull();
    expect(screen.getByRole('button', { name: '源文本' })).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(screen.getByRole('button', { name: '预览' })); expect(screen.getByRole('heading', { name: '原始记录' })).toBeVisible();
    expect(screen.queryByRole('img')).not.toBeInTheDocument(); expect(b.read).not.toHaveBeenCalled();
  });
  it('uses the same loaded CSV bytes for source view and resets the view when another exact version is selected', async () => {
    const b = setup(fileMaterial({ version: '4' })); const view = b.render(); await screen.findByRole('table');
    fireEvent.click(screen.getByRole('button', { name: '源文本' })); expect(screen.getByLabelText('源文本内容').textContent).toBe('method,score\nbase,0.4\nnew,0.6');
    expect(b.read).toHaveBeenCalledOnce();
    view.rerender(<MaterialPreview api={b.api} projectId="p" material={fileMaterial({ version: '5' })} connected onFailure={b.failure}/>);
    expect(await screen.findByRole('table')).toBeVisible(); expect(screen.getByRole('button', { name: '预览' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.queryByLabelText('源文本内容')).not.toBeInTheDocument();
    expect(b.read.mock.calls.map(call => call.slice(0, 3))).toEqual([['p', 'material-results', '4'], ['p', 'material-results', '5']]);
  });
  it('shows a CSV result table and downloads the exact requested version with a local Blob URL', async () => {
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    const b = setup(fileMaterial({ version: '3' })); const view = b.render();
    expect(await screen.findByRole('columnheader', { name: 'score' })).toBeVisible(); expect(screen.getByRole('cell', { name: '0.6' })).toBeVisible();
    expect(b.read).toHaveBeenCalledWith('p', 'material-results', '3', expect.any(AbortSignal));
    fireEvent.click(screen.getByRole('button', { name: '下载此版本' })); await waitFor(() => expect(click).toHaveBeenCalledOnce()); expect(b.read).toHaveBeenCalledOnce();
    expect(screen.getByText('已交给浏览器下载。')).toBeVisible(); view.unmount(); expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:material-test');
  });
  it('previews only recognized raster/PDF types and never embeds active HTML or SVG', async () => {
    const png = fileMaterial({ content: { ...fileMaterial().content, preview: 'image', media_type: 'image/png', file_name: 'figure.png' } }); const b = setup(png, 'binary'); const view = b.render();
    expect(await screen.findByRole('img', { name: png.title })).toHaveAttribute('src', 'blob:material-test'); fireEvent.error(screen.getByRole('img')); expect(await screen.findByText(/图片无法显示/)).toBeVisible();
    const pdf = fileMaterial({ material_id: 'pdf', content: { ...fileMaterial().content, preview: 'pdf', media_type: 'application/pdf' } }); view.rerender(<MaterialPreview api={b.api} projectId="p" material={pdf} connected onFailure={b.failure}/>);
    expect(await screen.findByRole('region', { name: /PDF v1/ })).toHaveTextContent('PDF 已交给内置阅读器'); expect(document.querySelector('iframe')).toBeNull();
    const html = fileMaterial({ material_id: 'html', content: { ...fileMaterial().content, preview: 'text', media_type: 'text/html' } }); b.read.mockImplementation(async () => new Response('<script>bad()</script>').blob()); view.rerender(<MaterialPreview api={b.api} projectId="p" material={html} connected onFailure={b.failure}/>);
    expect(await screen.findByText('<script>bad()</script>')).toBeVisible(); expect(screen.queryByRole('region', { name: /PDF/ })).not.toBeInTheDocument(); expect(document.querySelector('.material-preview script')).toBeNull();
    const svg = fileMaterial({ material_id: 'svg', content: { ...fileMaterial().content, preview: 'image', media_type: 'image/svg+xml' } }); view.rerender(<MaterialPreview api={b.api} projectId="p" material={svg} connected onFailure={b.failure}/>); expect(await screen.findByText('SVG 内容无法解析，请查看源文本或下载文件。')).toBeVisible(); expect(screen.queryByRole('img')).not.toBeInTheDocument(); expect(document.querySelector('.material-preview script')).toBeNull();
  });
  it('does not fetch external links, unknown binaries or large files until requested', async () => {
    const unknown = fileMaterial({ content: { ...fileMaterial().content, preview: 'download', media_type: 'application/octet-stream' } }); const b = setup(unknown); const view = b.render(); expect(b.read).not.toHaveBeenCalled();
    const large = fileMaterial({ content: { ...fileMaterial().content, byte_length: String(20 * 1024 * 1024) } }); view.rerender(<MaterialPreview api={b.api} projectId="p" material={large} connected onFailure={b.failure}/>);
    expect(b.read).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '载入预览 · 20 MiB' })); await screen.findByRole('table'); expect(b.read).toHaveBeenCalledOnce();
    const external = material({ material_id: 'external', kind: 'external_link', content: { ...material().content, preview: 'link', external_url: 'https://example.com/paper', text: null } }); view.rerender(<MaterialPreview api={b.api} projectId="p" material={external} connected onFailure={b.failure}/>);
    expect(screen.getByRole('link', { name: '打开来源' })).toHaveAttribute('href', 'https://example.com/paper'); expect(b.read).toHaveBeenCalledOnce();
  });
  it('preserves a read error and retries without showing another revision as current', async () => {
    const b = setup(); b.read.mockRejectedValueOnce(new ApiError('material_content_unavailable', '内容暂不可读', 409)); const view = b.render();
    expect(await screen.findByRole('alert')).toHaveTextContent('内容暂不可读'); fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await screen.findByRole('table');
    view.rerender(<MaterialPreview api={b.api} projectId="p" material={fileMaterial({ version: '2' })} connected={false} onFailure={b.failure}/>); expect(screen.queryByRole('table')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '下载此版本' })).toBeDisabled();
  });
  it('cancels obsolete content reads on unmount', async () => {
    const b = setup(); b.read.mockImplementation(() => new Promise(() => undefined)); const view = b.render(); await waitFor(() => expect(b.read).toHaveBeenCalledOnce()); const signal = b.read.mock.calls[0][3]; view.unmount(); expect(signal?.aborted).toBe(true);
  });
  it('clears an aborted loading state on disconnect and starts a fresh exact read after reconnect', async () => {
    const b = setup(fileMaterial({ version: '4' })); b.read.mockImplementationOnce(() => new Promise(() => undefined)); const view = b.render();
    await screen.findByText('正在读取这个版本的内容…'); const signal = b.read.mock.calls[0][3];
    view.rerender(<MaterialPreview api={b.api} projectId="p" material={b.value} connected={false} onFailure={b.failure}/>);
    expect(signal?.aborted).toBe(true); expect(screen.queryByText('正在读取这个版本的内容…')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /载入预览/ })).toBeDisabled();
    view.rerender(<MaterialPreview api={b.api} projectId="p" material={b.value} connected onFailure={b.failure}/>);
    expect(await screen.findByRole('cell', { name: '0.6' })).toBeVisible(); expect(b.read.mock.calls.map(call => call.slice(0, 3))).toEqual([['p', b.value.material_id, '4'], ['p', b.value.material_id, '4']]);
    expect(b.failure).not.toHaveBeenCalled(); view.unmount();
  });
  it('reads and downloads published bytes rather than a same-named local material or the metadata text', async () => {
    const b = setup(material({ content: { ...material().content, text: '这不是发布内容。' } }));
    const blob = await new Response('# 已发布的计划\n\n保留最初的研究范围。', { headers: { 'Content-Type': 'text/markdown' } }).blob();
    const published = vi.spyOn(b.api, 'publishedMaterialContent').mockResolvedValue(blob);
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    render(<MaterialPreview api={b.api} projectId="p" material={b.value} publicationId="publication-source-v1" connected onFailure={b.failure}/>);
    expect(await screen.findByText('保留最初的研究范围。')).toBeVisible(); expect(screen.queryByText('这不是发布内容。')).not.toBeInTheDocument();
    expect(published).toHaveBeenCalledWith('p', 'publication-source-v1', expect.any(AbortSignal)); expect(b.read).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '下载此版本' })); await waitFor(() => expect(click).toHaveBeenCalledOnce());
    expect(URL.createObjectURL).toHaveBeenCalledWith(blob); expect(published).toHaveBeenCalledOnce();
  });
  it('does not reuse bytes for identical material IDs in different publications and cancels the old read', async () => {
    const b = setup(); const first = new Response('method,score\nsource-a,0.1');
    const published = vi.spyOn(b.api, 'publishedMaterialContent').mockResolvedValueOnce(await first.blob()).mockImplementation(() => new Promise(() => undefined));
    const view = render(<MaterialPreview api={b.api} projectId="p" material={b.value} publicationId="source-a" connected onFailure={b.failure}/>);
    expect(await screen.findByRole('cell', { name: 'source-a' })).toBeVisible(); const oldSignal = published.mock.calls[0][2];
    view.rerender(<MaterialPreview api={b.api} projectId="p" material={b.value} publicationId="source-b" connected onFailure={b.failure}/>);
    await waitFor(() => expect(published).toHaveBeenCalledTimes(2)); expect(oldSignal?.aborted).toBe(true);
    expect(screen.queryByRole('cell', { name: 'source-a' })).not.toBeInTheDocument(); expect(b.read).not.toHaveBeenCalled();
    const signal = published.mock.calls[1][2]; view.unmount(); expect(signal?.aborted).toBe(true);
  });
  it('keeps publication read failures on that endpoint and never falls back to private content', async () => {
    const b = setup(); const published = vi.spyOn(b.api, 'publishedMaterialContent').mockRejectedValueOnce(new ApiError('material_content_unavailable', '发布版本暂不可读。', 409)).mockResolvedValue(await new Response('method,score\nsource,0.7').blob());
    render(<MaterialPreview api={b.api} projectId="p" material={b.value} publicationId="source" connected onFailure={b.failure}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('发布版本暂不可读。'); fireEvent.click(screen.getByRole('button', { name: '重新读取' }));
    expect(await screen.findByRole('cell', { name: '0.7' })).toBeVisible(); expect(published).toHaveBeenCalledTimes(2); expect(b.read).not.toHaveBeenCalled();
  });
});

function PinHarness({ api, value, cited }: { api: ApiClient; value: MaterialView; cited: MaterialEvidenceRef[] }) {
  const draft = useDraftReferences('material-preview-pdf-pins');
  return <EvidenceContext.Provider value={{ owner: { project_id: 'p', conversation_id: 'one' }, locked: false, open: vi.fn(), add: draft.add, remove: draft.remove, drafts: draft.value.evidence, cited }}>
    <MaterialPreview api={api} projectId="p" material={value} connected onFailure={vi.fn()}/>
  </EvidenceContext.Provider>;
}

describe('PDF reader evidence pins', () => {
  const pdfRef = (page: number, overrides: Partial<MaterialEvidenceRef> = {}): MaterialEvidenceRef => ({
    owner: { project_id: 'p', conversation_id: 'one' }, material: { material_id: 'paper', version: '2' }, content_digest: 'a'.repeat(64), integrity_origin: 'captured_file',
    location: { kind: 'pdf_page_text', page, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '0', end_byte: '9' }, ...overrides,
  });
  it('pins the page on screen into the draft and lists draft and sent chips of this material only', async () => {
    const value = fileMaterial({ material_id: 'paper', version: '2', latest_version: '2', title: '论文', content: { ...fileMaterial().content, preview: 'pdf', media_type: 'application/pdf', file_name: 'paper.pdf' } });
    const api = new ApiClient('key').forConversation('p', 'one'); vi.spyOn(api, 'materialContent').mockImplementation(async () => new Response('pdf').blob());
    const excerpt = vi.spyOn(api, 'materialPdfExcerpt').mockResolvedValue({ reference: pdfRef(2), text: 'Table 2 本页文字', page: 2, total_pages: 4, next_cursor: null, status: 'text' });
    const old = pdfRef(5, { material: { material_id: 'paper', version: '1' } });
    render(<PinHarness api={api} value={value} cited={[old, old, pdfRef(1, { material: { material_id: 'other', version: '2' } }), pdfRef(3, { owner: { project_id: 'p', conversation_id: 'two' } })]}/>);
    const reader = await screen.findByRole('region', { name: '论文 · PDF v2' });
    expect(within(reader).getByText('message · v1/2 · 第 5 页')).toBeVisible(); expect(within(reader).getAllByText(/^message/)).toHaveLength(1);
    fireEvent.click(within(reader).getByRole('button', { name: '引用本页文字' }));
    expect(await screen.findByLabelText('原文片段')).toHaveTextContent('Table 2 本页文字');
    expect(excerpt).toHaveBeenCalledOnce(); expect(excerpt.mock.calls[0][3]).toEqual({ page: 2, cursor: null }); expect(screen.getByLabelText('物理页码')).toHaveValue(2);
    fireEvent.click(screen.getByRole('button', { name: '附到消息' }));
    const pin = await within(reader).findByText('draft · v2/2 · 第 2 页');
    fireEvent.click(within(pin).getByRole('button', { name: '移除' }));
    await waitFor(() => expect(within(reader).queryByText(/^draft/)).not.toBeInTheDocument());
    expect(within(reader).getByText('message · v1/2 · 第 5 页')).toBeVisible();
  });

  it('pins chart bbox and exact UTF-8 text spans from MaterialPdf using cached authoritative PDF excerpts', async () => {
    const value = fileMaterial({ material_id: 'paper', version: '2', latest_version: '2', title: '实验论文', content: { ...fileMaterial().content, preview: 'pdf', media_type: 'application/pdf', file_name: 'paper.pdf' } });
    const api = new ApiClient('key').forConversation('p', 'one');
    vi.spyOn(api, 'materialContent').mockImplementation(async () => new Response('pdf').blob());
    const authoritativeText = 'Table 核心指标🧪 98.4%';
    const excerpt = vi.spyOn(api, 'materialPdfExcerpt').mockResolvedValue({
      reference: pdfRef(2, { location: { kind: 'pdf_page_text', page: 2, extractor_id: 'pdf', configuration_id: 'strict', text_digest: 'b'.repeat(64), start_byte: '10', end_byte: '38' } }),
      text: authoritativeText,
      page: 2,
      total_pages: 4,
      next_cursor: null,
      status: 'text',
    });
    const added: Array<{ reference: MaterialEvidenceRef; title: string; preview: string }> = [];
    const add = vi.fn(item => { added.push(item); return true; });
    render(
      <EvidenceContext.Provider value={{ owner: { project_id: 'p', conversation_id: 'one' }, locked: false, open: vi.fn(), add, remove: vi.fn(), drafts: [], cited: [] }}>
        <MaterialPreview api={api} projectId="p" material={value} connected onFailure={vi.fn()}/>
      </EvidenceContext.Provider>,
    );
    const reader = await screen.findByRole('region', { name: '实验论文 · PDF v2' });

    fireEvent.click(within(reader).getByRole('button', { name: '模拟框选图表' }));
    await waitFor(() => expect(add).toHaveBeenCalledTimes(1));
    expect(added[0].reference.location).toMatchObject({
      kind: 'pdf_page_text',
      page: 2,
      bbox: { x: 0.1, y: 0.2, width: 0.5, height: 0.3 },
    });

    // Second pin on the same page reuses the cached authoritative excerpt and computes exact UTF-8 byte offsets.
    fireEvent.click(within(reader).getByRole('button', { name: '模拟划选文字' }));
    await waitFor(() => expect(add).toHaveBeenCalledTimes(2));
    expect(excerpt).toHaveBeenCalledTimes(1);
    // 'Table ' is 6 UTF-8 bytes, '核心指标🧪' is 12 + 4 = 16 UTF-8 bytes; base start_byte = 10 -> 16..32.
    expect(added[1].reference.location).toMatchObject({
      kind: 'pdf_page_text',
      page: 2,
      start_byte: '16',
      end_byte: '32',
    });
    expect(added[1].preview).toBe('核心指标🧪');
  });

  it('forwards targetBbox to MaterialPdf when opening a bbox-anchored PDF evidence target', async () => {
    const value = fileMaterial({ material_id: 'paper', version: '1', latest_version: '2', title: '实验论文', content: { ...fileMaterial().content, preview: 'pdf', media_type: 'application/pdf', file_name: 'paper.pdf' } });
    const api = new ApiClient('key').forConversation('p', 'one');
    vi.spyOn(api, 'materialContent').mockResolvedValue(await new Response('pdf').blob());
    const digest = vi.fn(async () => new Uint8Array(32).fill(0xaa).buffer);
    vi.stubGlobal('crypto', { ...crypto, subtle: { digest } });
    const target: MaterialEvidenceRef = {
      owner: { project_id: 'p', conversation_id: 'one' },
      material: { material_id: 'paper', version: '1' },
      content_digest: 'aa'.repeat(32),
      integrity_origin: 'captured_file',
      location: {
        kind: 'pdf_page_text',
        page: 2,
        extractor_id: 'pdf',
        configuration_id: 'strict',
        text_digest: 'bb'.repeat(32),
        start_byte: '0',
        end_byte: '0',
        bbox: { x: 0.12, y: 0.24, width: 0.5, height: 0.36 },
      },
    };
    render(<MaterialPreview api={api} projectId="p" material={value} connected onFailure={vi.fn()} evidenceTarget={target}/>);
    expect(await screen.findByTestId('target-bbox')).toHaveTextContent('target:p2:0.12,0.24,0.5,0.36');
  });
});
