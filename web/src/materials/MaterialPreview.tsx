import { useCallback, useEffect, useRef, useState } from 'react';
import { Code2, Download, ExternalLink, Eye, File, MessageSquarePlus, Table2 } from 'lucide-react';
import { ApiClient, ApiError as ApiClientError, asApiError, type ApiError } from '../api';
import { Button, EmptyState, IconButton, InlineLoading, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import AssistantText from '../chat/transcript/AssistantText';
import HtmlRenderFrame, { externalHttpHref } from '../chat/HtmlRenderFrame';
import { sanitizeExternalHttpUrl } from '../chat/htmlRenderGuard';
import { useLatest } from '../chat/useCommand';
import type { AgentInstance } from '../chat/types';
import { AUTOMATIC_PREVIEW_BYTES, CSV_PREVIEW_ROWS, TEXT_PREVIEW_BYTES, downloadName, formatBytes, materialKey, parseResultTable, textPresentation } from './presentation';
import MaterialPdf, { type PdfBboxPinSelection, type PdfTextPinSelection } from './MaterialPdf';
import type { MaterialView } from './types';
import { materialReadingKey, useReadingScroll, type MaterialReadingState } from './reading';
import MaterialExcerpt, { type ExcerptPageRequest, type MaterialCommentExcerpt } from '../evidence/MaterialExcerpt';
import MaterialEvidenceHistory from '../evidence/MaterialEvidenceHistory';
import { useEvidenceContext } from '../evidence/context';
import { draftPinRemover, observeMaterialMeta, readerEvidenceItems } from '../evidence/readerEvidence';
import {
  byteSpanToUtf16,
  evidenceKey,
  findAuthoritativeTextSpan,
  utf16SpanToByteSpan,
  type MaterialEvidenceRef,
  type PdfExcerpt,
} from '../evidence/types';
import StaticSvg from '../files/StaticSvg';
import StaticNotebook from '../files/StaticNotebook';
import { DiagramStudio } from '../diagrams';
import ExperimentLedgerReader from './ExperimentLedgerReader';
import { isManagedExperimentLedger } from './ExperimentLedgerTypes';

const IMAGES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/avif', 'image/bmp']);
const HTML_SANDBOX_MAX_BYTES = 524_288;
type Loaded = { key: string; blob: Blob; text: string | null };

function isDrawioFileName(name?: string | null): boolean {
  if (!name) return false;
  const lower = name.trim().toLowerCase();
  return lower.endsWith('.drawio') || lower.endsWith('.drawio.xml');
}

function isMxfileContent(text?: string | null): boolean {
  if (!text) return false;
  const trimmed = text.replace(/^\uFEFF/, '').trimStart();
  const withoutDecl = trimmed.startsWith('<?xml') ? trimmed.replace(/^<\?xml[\s\S]*?\?>\s*/i, '') : trimmed;
  return /^<mxfile(?:\s|>)/i.test(withoutDecl);
}

/** Fetches only immutable, authenticated snapshots. No workspace path becomes a browser URL. */
export default function MaterialPreview({ api, projectId, material, publicationId, instances = [], connected, onFailure, reading, visible = true, showVersion = true, showEvidence = true, evidenceTarget, onComment, commentDisabled = false }: {
  api: ApiClient; projectId: string; material: MaterialView; publicationId?: string; connected: boolean; onFailure: (error: ApiError) => void;
  instances?: AgentInstance[]; reading?: MaterialReadingState; visible?: boolean; showVersion?: boolean; showEvidence?: boolean; evidenceTarget?: MaterialEvidenceRef;
  onComment?: (excerpt: MaterialCommentExcerpt | null) => void; commentDisabled?: boolean;
}) {
  const key = `${projectId}:${publicationId ? `publication:${publicationId}` : `${api.conversationId ?? 'default'}:${materialKey(material)}`}`; const failure = useLatest(onFailure);
  const memory = !publicationId && reading?.key === materialReadingKey(projectId, api.conversationId, material) ? reading : undefined;
  const [loaded, setLoaded] = useState<Loaded | null>(() => memory?.preview ? { key, ...memory.preview } : null); const [request, setRequest] = useState(0);
  const [loading, setLoading] = useState(false); const [error, setError] = useState('');
  const [mediaError, setMediaError] = useState(''); const [objectUrl, setObjectUrl] = useState<{ blob: Blob; url: string } | null>(null);
  const [downloadPending, setDownloadPending] = useState(false); const [downloaded, setDownloaded] = useState(false);
  const [sourceKey, setSourceKey] = useState<string | null>(null);
  const evidence = useEvidenceContext(); const [citeRequest, setCiteRequest] = useState<ExcerptPageRequest & { key: string } | null>(null);
  const [verifiedSource, setVerifiedSource] = useState<{ key: string; blob: Blob | null; inline: string | null; text?: string; error?: string } | null>(null);
  const previousKey = useRef(key);
  const pdfExcerptCache = useRef<Map<string, PdfExcerpt>>(new Map());
  const value = loaded?.key === key ? loaded : memory?.preview ? { key, ...memory.preview } : null;
  const target = evidenceTarget?.owner.project_id === projectId && evidenceTarget.material.material_id === material.material_id && evidenceTarget.material.version === material.version && (!api.conversationId || evidenceTarget.owner.conversation_id === api.conversationId) ? evidenceTarget : undefined;
  const mediaType = material.content.media_type.toLowerCase().split(';', 1)[0];
  const image = material.content.preview === 'image' && IMAGES.has(mediaType);
  const pdf = material.content.preview === 'pdf' && mediaType === 'application/pdf';
  const textFile = material.content.preview === 'text';
  const svg = mediaType === 'image/svg+xml' || /\.svg$/i.test(material.content.file_name ?? '');
  const notebook = mediaType === 'application/x-ipynb+json' || /\.ipynb$/i.test(material.content.file_name ?? '');
  const drawioByName = isDrawioFileName(material.content.file_name) || isDrawioFileName(material.content.source_path);
  const htmlDoc = mediaType === 'text/html' || mediaType === 'application/xhtml+xml' || /\.html?$/i.test(material.content.file_name ?? '');
  const inline = material.kind === 'markdown'; const external = material.kind === 'external_link';
  const targetKey = target ? evidenceKey(target) : null;
  const previewable = image || pdf || textFile || svg || notebook || drawioByName || htmlDoc;
  const automatic = (!!publicationId && inline) || (material.kind === 'workspace_file' && previewable && /^\d+$/.test(material.content.byte_length) && BigInt(material.content.byte_length) <= BigInt(AUTOMATIC_PREVIEW_BYTES));
  // Chips and「引用本页文字」 belong to this conversation's own material, never to a publication copy.
  const pins = pdf && !publicationId && showEvidence && evidence?.owner.project_id === projectId && (!api.conversationId || evidence.owner.conversation_id === api.conversationId) ? evidence : null;

  useEffect(() => {
    if (publicationId) return;
    const conversationId = evidence?.owner.conversation_id ?? api.conversationId;
    if (!conversationId) return;
    observeMaterialMeta({ project_id: projectId, conversation_id: conversationId }, material.material_id, {
      title: material.title,
      latestVersion: material.latest_version,
    });
  }, [publicationId, projectId, evidence?.owner.conversation_id, api.conversationId, material.material_id, material.title, material.latest_version]);

  useEffect(() => {
    pdfExcerptCache.current.clear();
  }, [key]);

  const fetchAuthoritativePdfPage = useCallback(
    async (page: number, signal?: AbortSignal): Promise<PdfExcerpt> => {
      const cacheKey = `${key}:${page}`;
      const cached = pdfExcerptCache.current.get(cacheKey);
      if (cached) return cached;
      const excerpt = await api.materialPdfExcerpt(
        projectId,
        material.material_id,
        material.version,
        { page, cursor: null },
        signal,
      );
      const ref = excerpt.reference;
      const expectedConversation = pins?.owner.conversation_id ?? api.conversationId;
      if (
        ref.owner.project_id !== projectId
        || (expectedConversation && ref.owner.conversation_id !== expectedConversation)
        || ref.material.material_id !== material.material_id
        || ref.material.version !== material.version
        || ref.location.kind !== 'pdf_page_text'
        || ref.location.page !== page
      ) {
        throw new ApiClientError('evidence_scope_mismatch', '返回的片段不属于这个资料版本，请重新读取。', 409);
      }
      pdfExcerptCache.current.set(cacheKey, excerpt);
      return excerpt;
    },
    [api, key, projectId, material.material_id, material.version, pins?.owner.conversation_id],
  );

  const handleLoadSelectablePdfText = useCallback(
    async (page: number, signal?: AbortSignal) => {
      const excerpt = await fetchAuthoritativePdfPage(page, signal);
      return { text: excerpt.text, authoritative: true };
    },
    [fetchAuthoritativePdfPage],
  );

  const handlePinPdfBbox = useCallback(
    async ({ page, bbox }: PdfBboxPinSelection): Promise<boolean | string> => {
      if (!pins || pins.locked || !connected) return '当前暂不可添加引用，请确认连接与草稿状态。';
      try {
        const excerpt = await fetchAuthoritativePdfPage(page);
        if (excerpt.reference.location.kind !== 'pdf_page_text') return '当前页面不支持图表区域引用。';
        const reference: MaterialEvidenceRef = {
          ...excerpt.reference,
          location: {
            ...excerpt.reference.location,
            bbox,
          },
        };
        const previewText = excerpt.text.trim()
          ? excerpt.text.replace(/\s+/gu, ' ').trim().slice(0, 140)
          : `第 ${page} 页图表选区`;
        return pins.add({ reference, title: material.title, preview: previewText });
      } catch (failed) {
        const next = asApiError(failed);
        failure.current(next);
        return '引用未能添加，请重试。';
      }
    },
    [pins, connected, fetchAuthoritativePdfPage, material.title, failure],
  );

  const handlePinPdfTextSelection = useCallback(
    async (selection: PdfTextPinSelection): Promise<boolean | string> => {
      if (!pins || pins.locked || !connected) return '当前暂不可添加引用，请确认连接与草稿状态。';
      try {
        const excerpt = await fetchAuthoritativePdfPage(selection.page);
        if (excerpt.reference.location.kind !== 'pdf_page_text') return '当前页面不支持文字选区引用。';
        if (!excerpt.text) return '此页没有可提取文字，可使用「框选图表区域」引用图表。';
        const baseStartByte = Number(excerpt.reference.location.start_byte);
        let startByte: string | null = null;
        let endByte: string | null = null;
        let quote = '';
        if (
          selection.authoritative
          && selection.startUtf16 !== undefined
          && selection.endUtf16 !== undefined
        ) {
          const direct = utf16SpanToByteSpan(excerpt.text, selection.startUtf16, selection.endUtf16, baseStartByte);
          if (direct) {
            startByte = direct.start;
            endByte = direct.end;
            quote = excerpt.text.slice(selection.startUtf16, selection.endUtf16);
          }
        }
        if (startByte === null || endByte === null) {
          const matched = findAuthoritativeTextSpan(excerpt.text, selection.text, {
            baseStartByte,
            occurrenceHint: selection.occurrenceHint,
          });
          if (!matched) {
            return '选中文字未能在权威页内原文中精确匹配，请展开下方「提取页内文字」核对后引用。';
          }
          startByte = matched.startByte;
          endByte = matched.endByte;
          quote = matched.text;
        }
        const reference: MaterialEvidenceRef = {
          ...excerpt.reference,
          location: {
            ...excerpt.reference.location,
            start_byte: startByte,
            end_byte: endByte,
          },
        };
        return pins.add({ reference, title: material.title, preview: quote });
      } catch (failed) {
        const next = asApiError(failed);
        failure.current(next);
        return '引用未能添加，请重试。';
      }
    },
    [pins, connected, fetchAuthoritativePdfPage, material.title, failure],
  );

  const pdfEvidence = pins ? {
    evidenceReferences: readerEvidenceItems(pins, reference => reference.material.material_id === material.material_id, { title: material.title, currentMaterialVersion: material.latest_version }),
    onRemoveEvidence: draftPinRemover(pins),
    removeEvidenceDisabled: pins.locked, citePageDisabled: !connected || pins.locked,
    onCitePage: (page: number) => setCiteRequest(previous => ({ key, page, nonce: (previous?.nonce ?? 0) + 1 })),
    onPinBbox: handlePinPdfBbox,
    onPinTextSelection: handlePinPdfTextSelection,
    onLoadSelectableText: handleLoadSelectablePdfText,
    pinSelectionDisabled: !connected || pins.locked,
  } : undefined;

  useEffect(() => {
    if (!target || !targetKey || (!inline && !value?.blob)) return;
    let active = true; const blob = value?.blob ?? null; const source = inline ? material.content.text : null;
    const identity = { key: targetKey, blob, inline: source };
    void (async () => {
      if ((!inline && (!blob || blob.size > 16 * 1024 * 1024)) || (inline && source === null)) throw new Error('无法读取此版本的完整原文。');
      const bytes = inline ? new TextEncoder().encode(source!) : new Uint8Array(await blob!.arrayBuffer());
      const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');
      if (digest !== target.content_digest) throw new Error('预览内容与引用版本不一致，请重新核对来源。');
      const text = target.location.kind === 'text_span' ? new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes) : undefined;
      if (active) setVerifiedSource({ ...identity, text });
    })().catch(failed => { if (active) setVerifiedSource({ ...identity, error: failed instanceof Error ? failed.message : '无法核对原文，请重新读取。' }); });
    return () => { active = false; };
  }, [targetKey, value?.blob, inline, material.content.text, request]);

  useEffect(() => {
    const changed = previousKey.current !== key;
    if (changed) { previousKey.current = key; setRequest(0); setDownloadPending(false); setDownloaded(false); setMediaError(''); setError(''); }
    if (memory?.preview && request === 0) { setLoading(false); return; }
    if (external || !connected || (inline && !publicationId && (changed || request === 0)) || (!automatic && !target && (changed || request === 0))) { setLoading(false); return; }
    const controller = new AbortController(); let active = true;
    setLoading(true); setError('');
    const read = publicationId ? api.publishedMaterialContent(projectId, publicationId, controller.signal) : api.materialContent(projectId, material.material_id, material.version, controller.signal);
    read.then(async blob => {
      const text = svg || notebook || drawioByName
        ? await blob.text()
        : htmlDoc
          ? await blob.slice(0, HTML_SANDBOX_MAX_BYTES).text()
          : ((textFile && !inline) || (!!publicationId && inline))
            ? await blob.slice(0, TEXT_PREVIEW_BYTES).text()
            : null;
      if (active) { if (memory) memory.preview = { blob, text }; setLoaded({ key, blob, text }); }
    }).catch(failed => {
      if (active) { const next = asApiError(failed); setError(next.message); setDownloadPending(false); failure.current(next); }
    }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; controller.abort(); };
  }, [api, projectId, material.material_id, material.version, publicationId, key, connected, automatic, external, request, textFile, inline, svg, notebook, drawioByName, htmlDoc, failure, memory, !!target]);

  useEffect(() => {
    if (!value?.blob) { setObjectUrl(null); return; }
    const blob = value.blob; const url = URL.createObjectURL(blob);
    setObjectUrl({ blob, url }); return () => URL.revokeObjectURL(url);
  }, [value?.blob]);
  const url = objectUrl?.blob === value?.blob ? objectUrl?.url : undefined;
  useEffect(() => {
    if (!downloadPending || !url) return;
    const anchor = document.createElement('a'); anchor.href = url; anchor.download = downloadName(material);
    document.body.append(anchor); anchor.click(); anchor.remove(); setDownloadPending(false); setDownloaded(true);
  }, [downloadPending, url, material]);

  function download() {
    if ((!connected && !value) || loading) return;
    setDownloaded(false); setDownloadPending(true); if (!value) setRequest(count => count + 1);
  }
  const href = external && material.content.external_url ? sanitizeExternalHttpUrl(material.content.external_url) ?? undefined : undefined;
  if (external) return <section className="material-external" aria-label="版本内容"><div className="material-external-heading"><span><ExternalLink size={22}/></span><div><small>外部资料引用 · v{material.version}</small><h4>{href ? new URL(href).host : '来源链接'}</h4></div></div><p className="material-external-address">{material.content.external_url}</p><div className="material-preview-actions">{href ? <a className="button secondary" href={href} target="_blank" rel="noopener noreferrer">打开来源<ExternalLink size={14}/></a> : <Notice tone="warning">此引用没有可安全打开的 HTTP(S) 地址。</Notice>}{!publicationId && onComment && <Button size="sm" variant="quiet" icon={<MessageSquarePlus size={14}/>} disabled={commentDisabled} onClick={() => onComment(null)}>评论此版本</Button>}</div><p className="choice-help">链接内容由来源网站维护；这里保存的是引用记录。</p></section>;

  const htmlTooLarge = !!value && htmlDoc && value.blob.size > HTML_SANDBOX_MAX_BYTES;
  const previewByteLimit = htmlDoc ? HTML_SANDBOX_MAX_BYTES : TEXT_PREVIEW_BYTES;
  const truncated = !!value && !svg && !notebook && !drawioByName && value.blob.size > previewByteLimit;
  const drawio = drawioByName || (!inline && !truncated && isMxfileContent(value?.text));
  const verified = verifiedSource?.key === targetKey && verifiedSource?.blob === (value?.blob ?? null) && verifiedSource?.inline === (inline ? material.content.text : null) ? verifiedSource : null;
  const rawText = target?.location.kind === 'text_span' ? verified?.text ?? null : inline && !publicationId ? material.content.text : value?.text ?? null;
  const canShowSource = !target && rawText !== null && (svg || notebook || drawio || htmlDoc || (inline || textFile) && textPresentation(material) !== 'text');
  const showSource = (canShowSource && sourceKey === key) || target?.location.kind === 'text_span';
  return <section className="material-preview" aria-label="版本内容">
    <div className="material-preview-toolbar"><span className="material-preview-file"><strong>{material.content.file_name ?? 'Markdown 记录'}</strong><small>{showVersion && <>v{material.version} · </>}{formatBytes(material.content.byte_length)}</small></span><div className="material-preview-actions">{canShowSource && <div className="material-preview-mode" role="group" aria-label="内容显示方式"><IconButton label="预览" icon={<Eye size={16}/>} aria-pressed={!showSource} onClick={() => setSourceKey(null)}/><IconButton label="源文本" icon={<Code2 size={16}/>} aria-pressed={showSource} onClick={() => setSourceKey(key)}/></div>}{!publicationId && onComment && <Button size="sm" variant="quiet" icon={<MessageSquarePlus size={14}/>} disabled={commentDisabled} onClick={() => onComment(null)}>评论此版本</Button>}<IconButton label="下载此版本" icon={<Download size={16}/>} busy={downloadPending} disabled={(!connected && !value) || loading || downloadPending} onClick={download}/></div></div>
    {downloaded && <p className="material-download-status" role="status">已交给浏览器下载。</p>}
    {error && <ErrorNotice tone="error" role="alert" summary="内容读取失败，请重试。" detail={error}><Button size="sm" onClick={() => setRequest(count => count + 1)} disabled={!connected || loading}>重新读取</Button></ErrorNotice>}
    {target && (!verified || verified.error) ? verified?.error ? <ErrorNotice tone="error" role="alert" summary="原文核对失败，请重新读取。" detail={verified.error}><Button size="sm" disabled={!connected || loading} onClick={() => setRequest(count => count + 1)}>重新读取原文</Button></ErrorNotice> : !error && <InlineLoading>正在核对并定位原文…</InlineLoading> : showSource ? rawText === null ? <InlineLoading>正在定位原文片段…</InlineLoading> : <><RawMaterialText text={rawText} reading={memory} visible={visible} scope={`${key}:source`} target={target}/>{!target && truncated && (!inline || publicationId) && <p className="choice-help">仅预览前 {formatBytes(String(previewByteLimit))}，下载可查看完整文件。</p>}</> : inline && !publicationId ? material.content.text !== null ? isManagedExperimentLedger(material) ? <ExperimentLedgerReader material={material} projectId={projectId} conversationId={api.conversationId} instances={instances}/> : <div className="material-markdown"><AssistantText text={material.content.text}/></div> : <Notice tone="warning">此版本的记录正文不可用。</Notice>
      : loading && !value ? <InlineLoading>正在读取这个版本的内容…</InlineLoading>
        : !value ? <EmptyState compact icon={<File size={28}/>} title={previewable ? '按需载入这个版本' : '文件快照已保存'} action={previewable && !error ? <Button onClick={() => setRequest(count => count + 1)} disabled={!connected}>载入预览 · {formatBytes(material.content.byte_length)}</Button> : undefined}>{previewable ? '预览读取保存时的内容，不读取后来修改的原文件。' : '此格式暂不支持页内预览，可下载原始内容。'}</EmptyState>
          : drawio && value.text !== null ? <div className="material-diagram-preview mt-3 flex h-[62dvh] min-h-[380px] flex-col overflow-hidden rounded-md border border-border"><DiagramStudio key={key} projectId={projectId} path={material.content.source_path ?? material.content.file_name ?? material.title} initialXml={value.text} readOnly className="flex-1 min-h-0"/></div>
            : svg && value.text !== null ? <StaticSvg source={value.text} title={material.title}/>
            : notebook && value.text !== null ? <StaticNotebook text={value.text} title={material.title}/>
              : image && url && !mediaError ? <figure className="material-image static-image-canvas"><img src={url} alt={material.title} onError={() => setMediaError('图片无法显示，可以下载该版本核对文件。')}/></figure>
            : pdf ? <MaterialPdf key={key} blob={value.blob} title={`${material.title} · PDF v${material.version}`} reading={memory} visible={visible} targetPage={target?.location.kind === 'pdf_page_text' ? target.location.page : undefined} targetBbox={target?.location.kind === 'pdf_page_text' ? target.location.bbox ?? undefined : undefined} {...pdfEvidence}/>
              : htmlDoc && value.text !== null ? htmlTooLarge ? <Notice tone="warning">此 HTML 文件超过 512 KiB 沙箱上限，请切换源文本或下载查看。</Notice> : <HtmlRenderFrame key={key} title={material.title} html={value.text} onPublish={async (doc, docTitle) => { const res = await api.publishHtmlSandbox(doc, docTitle); return { url: res.url, renderId: res.render_id }; }} onOpenExternalLink={href => { const safe = externalHttpHref(href); if (safe) window.open(safe, '_blank', 'noopener,noreferrer'); }}/>
              : value.text !== null ? <TextPreview material={material} text={value.text} truncated={truncated} reading={memory} visible={visible} scope={key}/>
                : !previewable ? <EmptyState compact icon={<File size={28}/>}>此格式可下载查看。</EmptyState> : null}
    {mediaError && <Notice tone="warning" role="status">{mediaError}</Notice>}
    {!publicationId && showEvidence && <MaterialExcerpt api={api} projectId={projectId} material={material} connected={connected} onFailure={onFailure} onComment={onComment ? excerpt => onComment(excerpt) : undefined} commentDisabled={commentDisabled} request={citeRequest?.key === key ? citeRequest : undefined}/>}
    {!publicationId && showEvidence && <MaterialEvidenceHistory api={api} projectId={projectId} materialId={material.material_id} version={material.version} connected={connected}/>}
  </section>;
}

function RawMaterialText({ text, reading, visible, scope, target }: { text: string; reading?: MaterialReadingState; visible: boolean; scope: string; target?: MaterialEvidenceRef }) {
  const viewport = useRef<HTMLPreElement>(null);
  const scroll = useReadingScroll({ viewport, content: viewport, state: target ? undefined : reading, scope, visible });
  const marked = useRef<HTMLElement>(null);
  const span = target?.location.kind === 'text_span' ? byteSpanToUtf16(text, target.location.start_byte, target.location.end_byte) : null;
  // Show the verified span with local context rather than mounting a 16 MiB
  // text node to navigate a short quote, especially on narrow screens.
  let before = span ? Math.max(0, span.start - 2000) : 0;
  let after = span ? Math.min(text.length, span.end + 2000) : text.length;
  if (before > 0 && /[\uDC00-\uDFFF]/.test(text[before])) before--;
  if (after < text.length && /[\uDC00-\uDFFF]/.test(text[after])) after++;
  useEffect(() => { if (visible && span) marked.current?.scrollIntoView?.({ block: 'center' }); }, [visible, scope, span?.start, span?.end]);
  return <>{target && !span && <Notice compact tone="warning">引用的位置不在已读取的原文中，未自动跳转。</Notice>}{span && (before > 0 || after < text.length) && <p className="choice-help">已定位引用及附近原文；下载此版本可查看全文。</p>}<pre className="material-source-text" ref={viewport} tabIndex={0} aria-label="源文本内容" {...scroll.events}>{span ? <>{before > 0 ? '…\n' : ''}{text.slice(before, span.start)}<mark ref={marked} aria-label="引用的原文片段">{text.slice(span.start, span.end)}</mark>{text.slice(span.end, after)}{after < text.length ? '\n…' : ''}</> : text || '（空文件）'}</pre></>;
}

function TextPreview({ material, text, truncated, reading, visible, scope }: { material: MaterialView; text: string; truncated: boolean; reading?: MaterialReadingState; visible: boolean; scope: string }) {
  const mode = textPresentation(material);
  const viewport = useRef<HTMLElement>(null);
  const scroll = useReadingScroll({ viewport, content: viewport, state: reading, scope: `${scope}:text`, visible, anchors: mode === 'csv' ? 'tbody > tr' : undefined });
  if (mode === 'csv') {
    const table = parseResultTable(text, material.content.media_type, truncated); const columns = Math.min(table.columnCount, 60);
    return <div className="material-result-table"><div className="material-table-summary"><Table2 size={16}/><span>{table.rows.length} 行 · {table.columnCount} 列{table.more ? ` · 预览前 ${CSV_PREVIEW_ROWS} 行` : ''}{columns < table.columnCount ? ' · 仅显示前 60 列' : ''}</span></div>{table.error && <Notice tone="warning">{table.error}</Notice>}{columns ? <div className="material-table-scroll" ref={element => { viewport.current = element; }} tabIndex={0} role="region" aria-label={`${material.title}的数据表`} {...scroll.events}><table><thead><tr><th scope="col" className="material-row-number">行</th>{Array.from({ length: columns }, (_, index) => <th key={index} scope="col">{table.header[index] || `列 ${index + 1}`}</th>)}</tr></thead><tbody>{table.rows.map((row, rowIndex) => <tr key={rowIndex}><th scope="row" className="material-row-number">{rowIndex + 1}</th>{Array.from({ length: columns }, (_, index) => <td key={index} className={/^-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?$/.test(row[index] ?? '') ? 'numeric' : undefined}>{row[index] ?? ''}</td>)}</tr>)}</tbody></table></div> : <EmptyState compact>这个表格没有数据。</EmptyState>}{(table.more || columns < table.columnCount) && <p className="choice-help">下载此版本可查看完整表格。</p>}</div>;
  }
  return <>{truncated && <Notice tone="info" compact>仅预览前 {formatBytes(String(TEXT_PREVIEW_BYTES))}，下载可查看完整文件。</Notice>}{mode === 'markdown' ? <div className="material-markdown"><AssistantText text={text}/></div> : <pre className="material-source-text" ref={element => { viewport.current = element; }} tabIndex={0} aria-label="文本内容" {...scroll.events}>{text || '（空文件）'}</pre>}</>;
}
