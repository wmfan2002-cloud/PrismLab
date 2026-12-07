import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject } from 'react';
import type { PDFDocumentLoadingTask, PDFDocumentProxy, RenderTask } from 'pdfjs-dist';
import { BookOpenText, ChevronLeft, ChevronRight, Crop, Highlighter, Quote } from 'lucide-react';
import { Button, IconButton, InlineLoading, Notice } from '../ui';
import {
  PdfEvidenceChip,
  pdfEvidenceAnchorFromReference,
  type PdfEvidenceAnchor,
  type PdfEvidenceBbox,
  type PdfEvidenceKind,
} from '../evidence/PdfEvidenceChip';
import { readElementTextSelection } from '../evidence/readerEvidence';
import { evidenceKey, isValidNormalizedPdfBbox, normalizePdfBbox, type MaterialEvidenceRef } from '../evidence/types';
import { loadMaterialPdf } from './pdfRuntime';
import { useReadingScroll, type MaterialReadingState, type PdfZoom } from './reading';

type Zoom = PdfZoom;
const PAGE_PADDING = 24;
const CSS_UNITS = 96 / 72;
const MIN_BBOX_FRACTION = 0.02;

export type PdfPageText = { page: number; text: string };
export type PdfBboxPinSelection = { page: number; bbox: PdfEvidenceBbox };
export type PdfTextPinSelection = {
  page: number;
  text: string;
  startUtf16?: number;
  endUtf16?: number;
  authoritative?: boolean;
  occurrenceHint?: number;
};
export type PdfSelectableTextResult = { text: string; authoritative: boolean };
export type PdfEvidenceReferenceItem = {
  reference: MaterialEvidenceRef;
  title?: string;
  currentMaterialVersion?: string;
  quote?: string;
  bbox?: PdfEvidenceBbox | null;
  kind?: PdfEvidenceKind;
  /** `draft`: a composer pin (removable, tagged); `message`: already sent, never removable here. */
  origin?: 'draft' | 'message';
};
type EvidenceProps = {
  evidenceReferences?: readonly (MaterialEvidenceRef | PdfEvidenceReferenceItem)[];
  onJumpToEvidence?: (anchor: PdfEvidenceAnchor) => void;
  onRemoveEvidence?: (anchor: PdfEvidenceAnchor) => void;
  removeEvidenceDisabled?: boolean;
  /** Starts the saved-version page excerpt flow for the page on screen. */
  onCitePage?: (page: number) => void;
  citePageDisabled?: boolean;
  /** Pins a dragged normalized chart/region bounding box on the current page. */
  onPinBbox?: (selection: PdfBboxPinSelection) => Promise<boolean | string | void> | boolean | string | void;
  /** Pins a selected text substring on the current page into the composer draft. */
  onPinTextSelection?: (selection: PdfTextPinSelection) => Promise<boolean | string | void> | boolean | string | void;
  /** Optional authoritative page-text loader for the accessible selectable text layer. */
  onLoadSelectableText?: (page: number, signal?: AbortSignal) => Promise<PdfSelectableTextResult>;
  pinSelectionDisabled?: boolean;
  /** Optional target bounding box to highlight on `targetPage` (e.g. from EvidenceSourceDialog). */
  targetBbox?: PdfEvidenceBbox | null;
};

type RenderedPageMetrics = {
  page: number;
  scale: number;
  width: number;
  height: number;
  baseWidth: number;
  baseHeight: number;
};

function clamp01(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(1, value));
}

function resolveNormalizedHighlight(
  bbox: PdfEvidenceBbox | null | undefined,
  metrics: RenderedPageMetrics | null,
): PdfEvidenceBbox | null {
  if (!bbox) return null;
  const { x, y, width, height } = bbox;
  if (isValidNormalizedPdfBbox(bbox)) return bbox;
  if (metrics && metrics.baseWidth > 0 && metrics.baseHeight > 0) {
    const normalized = normalizePdfBbox({
      x: x / metrics.baseWidth,
      y: y / metrics.baseHeight,
      width: width / metrics.baseWidth,
      height: height / metrics.baseHeight,
    });
    if (normalized) return normalized;
  }
  return null;
}

export default function MaterialPdf({
  blob,
  title,
  reading,
  visible = true,
  targetPage,
  onPageText,
  ...evidence
}: {
  blob: Blob;
  title: string;
  reading?: MaterialReadingState;
  visible?: boolean;
  targetPage?: number;
  onPageText?: (value: PdfPageText) => void;
} & EvidenceProps) {
  const [loaded, setLoaded] = useState<{ blob: Blob; attempt: number; document: PDFDocumentProxy } | null>(null);
  const [error, setError] = useState<{ blob: Blob; attempt: number; message: string } | null>(null);
  const [attempt, setAttempt] = useState(0);
  const document = loaded?.blob === blob && loaded.attempt === attempt ? loaded.document : null;
  const message = error?.blob === blob && error.attempt === attempt ? error.message : '';
  useEffect(() => {
    let active = true; let task: PDFDocumentLoadingTask | undefined;
    loadMaterialPdf(blob).then(async next => {
      task = next;
      if (!active) void next.destroy().catch(() => undefined);
      const document = await next.promise;
      if (active) setLoaded({ blob, attempt, document });
    }).catch(failed => { if (active) setError({ blob, attempt, message: pdfReadError(failed) }); });
    return () => { active = false; void task?.destroy().catch(() => undefined); };
  }, [blob, attempt]);
  const targetBboxKey = evidence.targetBbox
    ? `${evidence.targetBbox.x},${evidence.targetBbox.y},${evidence.targetBbox.width},${evidence.targetBbox.height}`
    : '';
  const pagesKey = targetPage === undefined ? 'reading' : `reference:${targetPage}:${targetBboxKey}`;
  return <section className="material-pdf-reader" aria-label={title}>
    {message ? <Notice tone="error" role="alert">{message}<Button size="sm" onClick={() => setAttempt(value => value + 1)}>重新加载 PDF</Button></Notice>
      : document ? targetPage !== undefined && (!Number.isInteger(targetPage) || targetPage < 1 || targetPage > document.numPages) ? <Notice tone="error" role="alert">引用的第 {targetPage} 页不在这份文件的 {document.numPages} 页中，未自动跳到其他页面。</Notice> : <PdfPages key={pagesKey} document={document} title={title} reading={reading} visible={visible} targetPage={targetPage} onPageText={onPageText} {...evidence}/>
        : <InlineLoading>正在打开 PDF…</InlineLoading>}
  </section>;
}

function pdfReadError(error: unknown) {
  const name = error && typeof error === 'object' && 'name' in error ? error.name : '';
  if (name === 'PasswordException') return '此 PDF 需要密码，请下载文件后在 PDF 阅读器中打开。';
  if (name === 'InvalidPDFException') return '文件内容不是可读取的 PDF，可下载后核对文件。';
  return 'PDF 暂时无法读取，请重试或下载文件查看。';
}

function toPdfEvidenceAnchor(
  item: MaterialEvidenceRef | PdfEvidenceReferenceItem,
  fallbackTitle: string,
): PdfEvidenceAnchor | null {
  if ('reference' in item) {
    return pdfEvidenceAnchorFromReference(item.reference, {
      title: item.title ?? fallbackTitle,
      currentMaterialVersion: item.currentMaterialVersion,
      quote: item.quote,
      bbox: item.bbox,
      kind: item.kind,
    });
  }
  return pdfEvidenceAnchorFromReference(item, { title: fallbackTitle });
}

function compactSelectionPreview(value: string): string {
  const collapsed = value.replace(/\s+/gu, ' ').trim();
  return collapsed.length <= 72 ? collapsed : `${collapsed.slice(0, 71).trimEnd()}…`;
}

function PdfPages({
  document,
  title,
  reading,
  visible,
  targetPage,
  onPageText,
  evidenceReferences,
  onJumpToEvidence,
  onRemoveEvidence,
  removeEvidenceDisabled = false,
  onCitePage,
  citePageDisabled = false,
  onPinBbox,
  onPinTextSelection,
  onLoadSelectableText,
  pinSelectionDisabled = false,
  targetBbox,
}: {
  document: PDFDocumentProxy;
  title: string;
  reading?: MaterialReadingState;
  visible: boolean;
  targetPage?: number;
  onPageText?: (value: PdfPageText) => void;
} & EvidenceProps) {
  const savedPage = typeof reading?.pdf?.page === 'number' && Number.isInteger(reading.pdf.page)
    ? reading.pdf.page
    : 1;
  const initialPage = targetPage ?? Math.max(1, Math.min(savedPage, document.numPages));
  const [page, setPage] = useState(initialPage);
  const [pageInput, setPageInput] = useState(String(initialPage));
  const [zoom, setZoom] = useState<Zoom>(reading?.pdf?.zoom ?? 'fit'); const [width, setWidth] = useState(0);
  const container = useRef<HTMLDivElement>(null); const content = useRef<HTMLDivElement>(null);
  const textLayerRef = useRef<HTMLPreElement>(null);
  const extraction = useRef(0); const [extracting, setExtracting] = useState(false); const [extractError, setExtractError] = useState('');
  const [jumpError, setJumpError] = useState('');
  const [pendingJump, setPendingJump] = useState<{ anchor: PdfEvidenceAnchor; nonce: number } | null>(() => (
    targetPage !== undefined && targetBbox
      ? {
          anchor: { materialId: '', materialVersion: '1', title, page: targetPage, bbox: targetBbox },
          nonce: 1,
        }
      : null
  ));
  const [activeHighlight, setActiveHighlight] = useState<{ page: number; bbox: PdfEvidenceBbox } | null>(() => (
    targetPage !== undefined && targetBbox ? { page: targetPage, bbox: targetBbox } : null
  ));
  const [renderedMetrics, setRenderedMetrics] = useState<RenderedPageMetrics | null>(null);

  // Interactive chart/region bbox drag mode state
  const [bboxMode, setBboxMode] = useState(false);
  const [pinningSelection, setPinningSelection] = useState(false);
  const [pinFeedback, setPinFeedback] = useState<{ tone: 'status' | 'error'; text: string } | null>(null);

  // Accessible selectable page-text layer state
  const [textSelectOpen, setTextSelectOpen] = useState(false);
  const [textLayerLoadAttempt, setTextLayerLoadAttempt] = useState(0);
  const [selectableText, setSelectableText] = useState<{ page: number; text: string; authoritative: boolean } | null>(null);
  const [selectableLoading, setSelectableLoading] = useState(false);
  const [selectableError, setSelectableError] = useState('');
  const [pageTextSelection, setPageTextSelection] = useState<{ start: number; end: number; text: string } | null>(null);

  const evidenceAnchors = useMemo(
    () => (evidenceReferences ?? []).flatMap(item => {
      const anchor = toPdfEvidenceAnchor(item, title);
      return anchor ? [{ anchor, origin: 'reference' in item ? item.origin : undefined }] : [];
    }),
    [evidenceReferences, title],
  );
  useEffect(() => { setPageInput(String(page)); setJumpError(''); setPageTextSelection(null); }, [page]);
  useEffect(() => { setExtracting(false); setExtractError(''); return () => { extraction.current++; }; }, [document, page]);
  useEffect(() => {
    if (!bboxMode) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setBboxMode(false);
        setPinFeedback(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [bboxMode]);

  useEffect(() => {
    if (!textSelectOpen) return;
    let active = true;
    const controller = new AbortController();
    setSelectableLoading(true);
    setSelectableError('');
    setPageTextSelection(null);
    const load = onLoadSelectableText
      ? onLoadSelectableText(page, controller.signal)
      : document.getPage(page).then(async source => {
          if (typeof source.getTextContent !== 'function') {
            return { text: '', authoritative: false };
          }
          const result = await source.getTextContent();
          const text = result.items
            .map(item => 'str' in item ? item.str + (item.hasEOL ? '\n' : ' ') : '')
            .join('')
            .replace(/[\t ]+\n/g, '\n')
            .trim();
          return { text, authoritative: false };
        });
    void load
      .then(result => {
        if (active) setSelectableText({ page, text: result.text, authoritative: result.authoritative });
      })
      .catch(() => {
        if (active && !controller.signal.aborted) {
          setSelectableError('本页可选文字暂时无法读取，请重试。');
        }
      })
      .finally(() => {
        if (active) setSelectableLoading(false);
      });
    return () => {
      active = false;
      controller.abort();
    };
  }, [textSelectOpen, document, page, onLoadSelectableText, textLayerLoadAttempt]);

  const syncPageTextSelection = useCallback(() => {
    setPageTextSelection(readElementTextSelection(textLayerRef.current));
  }, []);

  useEffect(() => {
    if (!textSelectOpen || !selectableText || selectableText.page !== page || !selectableText.text) return;
    const onSelectionChange = () => {
      const next = readElementTextSelection(textLayerRef.current);
      if (next) setPageTextSelection(next);
    };
    window.document.addEventListener('selectionchange', onSelectionChange);
    return () => window.document.removeEventListener('selectionchange', onSelectionChange);
  }, [textSelectOpen, selectableText, page]);

  const scroll = useReadingScroll({ viewport: container, content, state: reading, scope: `${reading?.key ?? title}:pdf:${page}`, visible, ready: width > 0 });
  useEffect(() => { if (reading) reading.pdf = { page, zoom }; }, [page, zoom, reading]);
  useEffect(() => {
    const element = container.current!;
    const measure = () => { if (element.clientWidth) setWidth(Math.max(1, element.clientWidth - PAGE_PADDING)); };
    measure(); const observer = new ResizeObserver(measure); observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (!pendingJump || !container.current) return;
    if (pendingJump.anchor.page !== page) return;
    if (!renderedMetrics || renderedMetrics.page !== page) return;
    const viewportEl = container.current;
    const bbox = pendingJump.anchor.bbox;
    if (
      bbox
      && Number.isFinite(bbox.x)
      && Number.isFinite(bbox.y)
      && Number.isFinite(bbox.width)
      && Number.isFinite(bbox.height)
    ) {
      const offsetTop = bbox.y >= 0 && bbox.y <= 1 && bbox.height <= 1
        ? bbox.y * renderedMetrics.height
        : bbox.y * renderedMetrics.scale;
      viewportEl.scrollTop = Math.max(0, Math.round(offsetTop));
    } else {
      viewportEl.scrollTop = 0;
    }
    setPendingJump(null);
  }, [pendingJump, page, renderedMetrics]);
  function commitPage() {
    const next = Number(pageInput.trim());
    if (Number.isInteger(next) && next >= 1 && next <= document.numPages) {
      setPage(next);
    } else {
      setPageInput(String(page));
    }
  }
  function handleJumpToEvidence(anchor: PdfEvidenceAnchor) {
    if (Number.isInteger(anchor.page) && anchor.page >= 1 && anchor.page <= document.numPages) {
      setPage(anchor.page);
      setJumpError('');
      setActiveHighlight(anchor.bbox ? { page: anchor.page, bbox: anchor.bbox } : null);
      setPendingJump(previous => ({ anchor, nonce: (previous?.nonce ?? 0) + 1 }));
      onJumpToEvidence?.(anchor);
    } else {
      setJumpError(`引用的第 ${anchor.page} 页不在这份文件的 ${document.numPages} 页中，未自动跳到其他页面。`);
    }
  }
  async function readPageText() {
    if (!onPageText || extracting) return;
    const attempt = ++extraction.current; setExtracting(true); setExtractError('');
    try {
      const source = await document.getPage(page); const result = await source.getTextContent();
      const text = result.items.map(item => 'str' in item ? item.str + (item.hasEOL ? '\n' : ' ') : '').join('').replace(/[\t ]+\n/g, '\n').trim();
      if (extraction.current === attempt) onPageText({ page, text });
    } catch { if (extraction.current === attempt) setExtractError('本页文字暂时无法提取，请重试；原页面仍可阅读。'); }
    finally { if (extraction.current === attempt) setExtracting(false); }
  }
  const handleCompleteBboxDrag = useCallback(async (raw: PdfEvidenceBbox) => {
    if (!onPinBbox || pinSelectionDisabled || pinningSelection) return;
    if (raw.width < MIN_BBOX_FRACTION || raw.height < MIN_BBOX_FRACTION) {
      setPinFeedback({ tone: 'error', text: '框选区域过小，请拖动选中至少占页宽与页高 2% 的图表或区域。' });
      return;
    }
    const bbox = normalizePdfBbox(raw);
    if (!bbox) {
      setPinFeedback({ tone: 'error', text: '框选坐标超出当前页面范围，请重新框选。' });
      return;
    }
    setActiveHighlight({ page, bbox });
    setPinningSelection(true);
    setPinFeedback(null);
    try {
      const outcome = await onPinBbox({ page, bbox });
      if (typeof outcome === 'string' && outcome) {
        setPinFeedback({ tone: 'error', text: outcome });
      } else if (outcome === false) {
        setPinFeedback({ tone: 'error', text: '每条消息最多附 8 个片段，请先移除不需要的引用。' });
      } else {
        setBboxMode(false);
        setPinFeedback({ tone: 'status', text: `已将第 ${page} 页图表选区钉入消息草稿` });
      }
    } catch {
      setPinFeedback({ tone: 'error', text: '图表区域引用暂时未能生成，请重试。' });
    } finally {
      setPinningSelection(false);
    }
  }, [onPinBbox, page, pinSelectionDisabled, pinningSelection]);

  async function handlePinSelectedText() {
    if (!onPinTextSelection || !pageTextSelection || pinSelectionDisabled || pinningSelection) return;
    const activeText = selectableText?.page === page ? selectableText : null;
    if (!activeText?.text) return;
    setPinningSelection(true);
    setPinFeedback(null);
    try {
      const outcome = await onPinTextSelection({
        page,
        text: pageTextSelection.text,
        startUtf16: pageTextSelection.start,
        endUtf16: pageTextSelection.end,
        authoritative: activeText.authoritative,
        occurrenceHint: activeText.text.length > 0 ? pageTextSelection.start / activeText.text.length : undefined,
      });
      if (typeof outcome === 'string' && outcome) {
        setPinFeedback({ tone: 'error', text: outcome });
      } else if (outcome === false) {
        setPinFeedback({ tone: 'error', text: '每条消息最多附 8 个片段，请先移除不需要的引用。' });
      } else {
        setPageTextSelection(null);
        window.getSelection?.()?.removeAllRanges();
        setPinFeedback({ tone: 'status', text: `已将第 ${page} 页选中文字钉入消息草稿` });
      }
    } catch {
      setPinFeedback({ tone: 'error', text: '选中文字暂时未能钉入草稿，请重试。' });
    } finally {
      setPinningSelection(false);
    }
  }

  const currentPageHighlight = useMemo(
    () => (
      activeHighlight && activeHighlight.page === page
        ? resolveNormalizedHighlight(
            activeHighlight.bbox,
            renderedMetrics?.page === page ? renderedMetrics : null,
          )
        : null
    ),
    [activeHighlight, page, renderedMetrics],
  );
  const currentSelectable = selectableText?.page === page ? selectableText : null;

  return <>
    <div className="material-pdf-toolbar">
      <div className="material-pdf-navigation">
        <Button size="sm" variant="quiet" icon={<ChevronLeft size={16}/>} disabled={page === 1} onClick={() => setPage(value => value - 1)}>上一页</Button>
        <form className="material-pdf-jump" onSubmit={event => { event.preventDefault(); commitPage(); }}>
          <span>第</span>
          <input
            type="number"
            className="material-pdf-page-input"
            aria-label="跳到页码"
            min={1}
            max={document.numPages}
            value={pageInput}
            onChange={event => setPageInput(event.target.value)}
            onBlur={commitPage}
          />
          <span>/ {document.numPages} 页</span>
          <span className="sr-only" aria-live="polite">第 {page} / {document.numPages} 页</span>
        </form>
        <Button size="sm" variant="quiet" icon={<ChevronRight size={16}/>} disabled={page === document.numPages} onClick={() => setPage(value => value + 1)}>下一页</Button>
      </div>
      <label className="material-pdf-zoom"><span>缩放</span><select aria-label="PDF 缩放" value={zoom} onChange={event => setZoom(event.target.value as Zoom)}><option value="fit">适合宽度</option><option value="0.75">75%</option><option value="1">100%</option><option value="1.25">125%</option><option value="1.5">150%</option><option value="2">200%</option></select></label>
      {onPinBbox && (
        <Button
          size="sm"
          variant={bboxMode ? 'primary' : 'quiet'}
          icon={<Crop size={14}/>}
          aria-pressed={bboxMode}
          disabled={pinSelectionDisabled || pinningSelection}
          onClick={() => {
            setBboxMode(value => !value);
            setPinFeedback(null);
          }}
        >
          {bboxMode ? '退出框选' : '框选图表区域'}
        </Button>
      )}
      {onPinTextSelection && (
        <Button
          size="sm"
          variant={textSelectOpen ? 'primary' : 'quiet'}
          icon={<Highlighter size={14}/>}
          aria-pressed={textSelectOpen}
          disabled={pinSelectionDisabled}
          onClick={() => {
            setTextSelectOpen(value => !value);
            setPinFeedback(null);
          }}
        >
          {textSelectOpen ? '收起划选' : '划选本页文字'}
        </Button>
      )}
      {onPageText && <Button size="sm" variant="quiet" icon={<BookOpenText size={14}/>} busy={extracting} disabled={extracting} onClick={() => void readPageText()}>提取本页文字</Button>}
      {onCitePage && <IconButton size="sm" label="引用本页文字" icon={<Quote size={16}/>} disabled={citePageDisabled} onClick={() => onCitePage(page)}/>}
    </div>
    {bboxMode && (
      <p className="material-pdf-pin-hint" role="status">
        在当前页面上按住拖动框选图表或区域，松开后自动生成版本锚定引用（按 Esc 退出）。
      </p>
    )}
    {pinFeedback && (
      pinFeedback.tone === 'error'
        ? <Notice compact tone="error" role="alert">{pinFeedback.text}</Notice>
        : <p className="material-pdf-pin-status" role="status">{pinFeedback.text}</p>
    )}
    {evidenceAnchors.length > 0 && (
      <div className="pdf-evidence-chips border-b border-border bg-raised px-2 py-1.5" role="region" aria-label="PDF 证据引用">
        {evidenceAnchors.map(({ anchor, origin }, index) => (
          <PdfEvidenceChip
            key={anchor.reference ? `${evidenceKey(anchor.reference)}:${index}` : `${anchor.materialId}:${anchor.materialVersion}:${anchor.page}:${index}`}
            anchor={anchor}
            note={origin === 'draft' ? '待发送' : undefined}
            onJumpToEvidence={handleJumpToEvidence}
            onRemove={origin === 'message' ? undefined : onRemoveEvidence}
            removeDisabled={removeEvidenceDisabled}
          />
        ))}
      </div>
    )}
    {jumpError && <Notice tone="error" role="alert">{jumpError}</Notice>}
    {extractError && <Notice tone="error" role="alert">{extractError}<Button size="sm" disabled={extracting} onClick={() => void readPageText()}>重试提取</Button></Notice>}
    <div className="material-pdf-pages" ref={container} tabIndex={0} role="region" aria-label="PDF 页面，可滚动查看" {...scroll.events}>
      {width > 0 && (
        <PdfCanvas
          key={`${page}:${zoom}:${width}`}
          document={document}
          page={page}
          title={title}
          zoom={zoom}
          width={width}
          content={content}
          onRendered={setRenderedMetrics}
          bboxMode={bboxMode && !pinSelectionDisabled && !pinningSelection}
          highlightRect={currentPageHighlight}
          onCompleteBboxDrag={handleCompleteBboxDrag}
        />
      )}
    </div>
    {textSelectOpen && onPinTextSelection && (
      <div className="material-pdf-text-layer" role="region" aria-label={`第 ${page} 页可选文字`}>
        <div className="material-pdf-text-layer-head">
          <span>第 {page} 页可选正文 · 划选任意文字后可精确锚定引用</span>
          {pageTextSelection && (
            <div className="material-pdf-selection-bar">
              <span className="material-pdf-selection-quote" title={pageTextSelection.text}>
                「{compactSelectionPreview(pageTextSelection.text)}」
              </span>
              <Button
                size="sm"
                variant="primary"
                icon={<Quote size={14}/>}
                busy={pinningSelection}
                disabled={pinSelectionDisabled || pinningSelection}
                onClick={() => void handlePinSelectedText()}
              >
                引用选中文字
              </Button>
            </div>
          )}
        </div>
        {selectableLoading && <InlineLoading>正在载入第 {page} 页可选文字…</InlineLoading>}
        {selectableError && (
          <Notice compact tone="error" role="alert">
            {selectableError}
            <Button size="sm" onClick={() => setTextLayerLoadAttempt(value => value + 1)}>重试</Button>
          </Notice>
        )}
        {!selectableLoading && !selectableError && currentSelectable && (
          currentSelectable.text ? (
            <pre
              ref={textLayerRef}
              className="material-pdf-selectable-text"
              tabIndex={0}
              aria-label={`第 ${page} 页可选正文`}
              onMouseUp={syncPageTextSelection}
              onKeyUp={syncPageTextSelection}
            >
              {currentSelectable.text}
            </pre>
          ) : (
            <p className="material-pdf-text-empty">此页没有可提取文字，可使用「框选图表区域」引用图表。</p>
          )
        )}
      </div>
    )}
  </>;
}

function PdfCanvas({
  document,
  page,
  title,
  zoom,
  width,
  content,
  onRendered,
  bboxMode = false,
  highlightRect = null,
  onCompleteBboxDrag,
}: {
  document: PDFDocumentProxy;
  page: number;
  title: string;
  zoom: Zoom;
  width: number;
  content: RefObject<HTMLDivElement | null>;
  onRendered?: (metrics: RenderedPageMetrics) => void;
  bboxMode?: boolean;
  highlightRect?: PdfEvidenceBbox | null;
  onCompleteBboxDrag?: (bbox: PdfEvidenceBbox) => void | Promise<void>;
}) {
  const canvas = useRef<HTMLCanvasElement>(null); const [ready, setReady] = useState(false); const [failed, setFailed] = useState(false); const [attempt, setAttempt] = useState(0);
  const [drag, setDrag] = useState<{ pointerId: number; startX: number; startY: number; currentX: number; currentY: number } | null>(null);
  const dragRef = useRef<{ pointerId: number; startX: number; startY: number; currentX: number; currentY: number } | null>(null);
  useEffect(() => {
    if (!bboxMode) {
      dragRef.current = null;
      setDrag(null);
    }
  }, [bboxMode]);
  useEffect(() => {
    let active = true; let render: RenderTask | undefined;
    setReady(false); setFailed(false); dragRef.current = null; setDrag(null);
    document.getPage(page).then(async source => {
      if (!active) return;
      const target = canvas.current!; const context = target.getContext('2d');
      if (!context) throw new Error('Canvas context unavailable');
      const base = source.getViewport({ scale: 1 });
      const rawScale = zoom === 'fit' ? (base.width > 0 ? width / base.width : 1) : Number(zoom) * CSS_UNITS;
      const scale = Number.isFinite(rawScale) && rawScale > 0 ? rawScale : 1;
      const viewport = source.getViewport({ scale });
      const pixels = zoom === 'fit' ? Math.min(window.devicePixelRatio || 1, 2) : 1;
      target.width = Math.max(1, Math.ceil(viewport.width * pixels));
      target.height = Math.max(1, Math.ceil(viewport.height * pixels));
      render = source.render({ canvas: target, canvasContext: context, viewport, transform: pixels === 1 ? undefined : [pixels, 0, 0, pixels, 0, 0] });
      await render.promise;
      if (active) {
        setReady(true);
        onRendered?.({
          page,
          scale,
          width: viewport.width,
          height: viewport.height,
          baseWidth: base.width,
          baseHeight: base.height,
        });
      }
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; render?.cancel(); };
  }, [document, page, zoom, width, attempt, onRendered]);

  function normalizedPoint(event: ReactPointerEvent<SVGSVGElement>): { x: number; y: number } | null {
    const bounds = event.currentTarget.getBoundingClientRect();
    if (bounds.width <= 0 || bounds.height <= 0) return null;
    return {
      x: clamp01((event.clientX - bounds.left) / bounds.width),
      y: clamp01((event.clientY - bounds.top) / bounds.height),
    };
  }

  function handlePointerDown(event: ReactPointerEvent<SVGSVGElement>) {
    if (!bboxMode || (typeof event.button === 'number' && event.button !== 0)) return;
    const pt = normalizedPoint(event);
    if (!pt) return;
    event.preventDefault();
    const pointerId = event.pointerId ?? 0;
    event.currentTarget.setPointerCapture?.(pointerId);
    const next = { pointerId, startX: pt.x, startY: pt.y, currentX: pt.x, currentY: pt.y };
    dragRef.current = next;
    setDrag(next);
  }

  function handlePointerMove(event: ReactPointerEvent<SVGSVGElement>) {
    const activeDrag = dragRef.current;
    const pointerId = event.pointerId ?? 0;
    if (!activeDrag || activeDrag.pointerId !== pointerId) return;
    const pt = normalizedPoint(event);
    if (!pt) return;
    const next = { ...activeDrag, currentX: pt.x, currentY: pt.y };
    dragRef.current = next;
    setDrag(next);
  }

  function handlePointerUp(event: ReactPointerEvent<SVGSVGElement>) {
    const activeDrag = dragRef.current;
    const pointerId = event.pointerId ?? 0;
    if (!activeDrag || activeDrag.pointerId !== pointerId) return;
    const pt = normalizedPoint(event);
    const endX = pt ? pt.x : activeDrag.currentX;
    const endY = pt ? pt.y : activeDrag.currentY;
    const x = Math.min(activeDrag.startX, endX);
    const y = Math.min(activeDrag.startY, endY);
    const boxWidth = Math.abs(endX - activeDrag.startX);
    const boxHeight = Math.abs(endY - activeDrag.startY);
    event.currentTarget.releasePointerCapture?.(pointerId);
    dragRef.current = null;
    setDrag(null);
    void onCompleteBboxDrag?.({ x, y, width: boxWidth, height: boxHeight });
  }

  function handlePointerCancel(event: ReactPointerEvent<SVGSVGElement>) {
    const activeDrag = dragRef.current;
    const pointerId = event.pointerId ?? 0;
    if (!activeDrag || activeDrag.pointerId !== pointerId) return;
    event.currentTarget.releasePointerCapture?.(pointerId);
    dragRef.current = null;
    setDrag(null);
  }

  const dragRect = drag
    ? {
        x: Math.min(drag.startX, drag.currentX),
        y: Math.min(drag.startY, drag.currentY),
        width: Math.abs(drag.currentX - drag.startX),
        height: Math.abs(drag.currentY - drag.startY),
      }
    : null;
  const showOverlay = ready && (bboxMode || Boolean(highlightRect));

  return <div ref={content} className="material-pdf-page" data-zoom={zoom} aria-busy={!ready && !failed}>
    {failed ? <Notice tone="error" role="alert">第 {page} 页未能显示，可重试、切换页面或下载文件。<Button size="sm" onClick={() => setAttempt(value => value + 1)}>重试此页</Button></Notice>
      : !ready ? <InlineLoading>正在呈现第 {page} 页…</InlineLoading> : null}
    <div className="material-pdf-stage" data-zoom={zoom} data-bbox-mode={bboxMode ? 'true' : undefined}>
      <canvas className="material-pdf-canvas" data-zoom={zoom} ref={canvas} hidden={!ready} role="img" aria-label={`${title}，第 ${page} 页`}/>
      {showOverlay && (
        <svg
          className="pdf-bbox-overlay"
          data-interactive={bboxMode ? 'true' : undefined}
          viewBox="0 0 1 1"
          preserveAspectRatio="none"
          aria-label={bboxMode ? `第 ${page} 页图表区域框选层` : `第 ${page} 页引用区域高亮`}
          onPointerDown={bboxMode ? handlePointerDown : undefined}
          onPointerMove={bboxMode ? handlePointerMove : undefined}
          onPointerUp={bboxMode ? handlePointerUp : undefined}
          onPointerCancel={bboxMode ? handlePointerCancel : undefined}
        >
          {highlightRect && (
            <rect
              className="pdf-bbox-highlight"
              x={highlightRect.x}
              y={highlightRect.y}
              width={highlightRect.width}
              height={highlightRect.height}
            />
          )}
          {dragRect && (dragRect.width > 0 || dragRect.height > 0) && (
            <rect
              className="pdf-bbox-draft"
              x={dragRect.x}
              y={dragRect.y}
              width={dragRect.width}
              height={dragRect.height}
            />
          )}
        </svg>
      )}
    </div>
  </div>;
}
