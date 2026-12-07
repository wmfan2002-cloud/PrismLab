import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, Check, Copy, LoaderCircle, RefreshCw } from 'lucide-react';
import { publishToast } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { useBoundaryResize } from '../ui/useBoundaryResize';
import { DiagramCanvas, type DiagramCanvasHandle } from './DiagramCanvas';
import { DiagramInspector } from './DiagramInspector';
import { DiagramToolbar } from './DiagramToolbar';
import { exportDrawioFile, exportPngFile, exportSvgFile } from './export';
import {
  alignNodes,
  autoLayout,
  collectDescendantNodeIds,
  distributeNodes,
  getDefaultSizeForShape,
  snapToGrid,
} from './geometry';
import { createCellId } from './mxCodec';
import { useDiagramSync } from './useDiagramSync';
import {
  EMPTY_SELECTION,
  SHAPE_LABELS,
  type AlignMode,
  type DiagramDocument,
  type DiagramEdge,
  type DiagramNode,
  type DiagramPage,
  type DiagramReferencePayload,
  type DiagramStudioProps,
  type DistributeAxis,
  type LayoutDirection,
  type SelectionState,
  type ShapeKind,
  type ThemeMode,
  type ToolMode,
  type ViewportState,
} from './types';

const DIAGRAM_INSPECTOR_WIDTH_KEY = 'prismlab:diagram-inspector-width';

export type { DiagramStudioProps } from './types';

function readDocumentTheme(): ThemeMode {
  if (typeof document === 'undefined') return 'light';
  return document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
}

function buildCitationPayload(
  path: string,
  page: DiagramPage,
  selectedNodes: DiagramNode[],
  selectedEdges: DiagramEdge[]
): DiagramReferencePayload {
  const cleanLabel = (raw: string, fallback: string) => {
    const oneLine = raw.replace(/\s+/g, ' ').trim();
    return oneLine || fallback;
  };

  const parts: string[] = [];
  if (selectedNodes.length > 0) {
    const names = selectedNodes
      .slice(0, 6)
      .map(n => `「${cleanLabel(n.label, SHAPE_LABELS[n.shape])}」`)
      .join('、');
    const suffix = selectedNodes.length > 6 ? ` 等 ${selectedNodes.length} 个节点` : '';
    parts.push(`节点 ${names}${suffix}`);
  }
  if (selectedEdges.length > 0) {
    const edgeNames = selectedEdges
      .slice(0, 4)
      .map(e => `「${cleanLabel(e.label, '连线')}」`)
      .join('、');
    const suffix = selectedEdges.length > 4 ? ` 等 ${selectedEdges.length} 条连线` : '';
    parts.push(`连线 ${edgeNames}${suffix}`);
  }

  const citationText =
    parts.length > 0
      ? `引用图表 \`${path}\`（页面「${page.name}」）：${parts.join('，')}`
      : `引用图表 \`${path}\`（页面「${page.name}」，共 ${page.nodes.length} 个节点、${page.edges.length} 条连线）`;

  return {
    path,
    pageId: page.id,
    pageName: page.name,
    nodes: selectedNodes.map(n => ({ id: n.id, label: n.label, shape: n.shape })),
    edges: selectedEdges.map(e => ({
      id: e.id,
      label: e.label,
      source: e.source,
      target: e.target,
    })),
    citationText,
  };
}

export function DiagramStudio({
  projectId,
  path,
  client,
  initialXml,
  readOnly = false,
  visible = true,
  expanded = false,
  reloadTrigger,
  onFlushRef,
  onToggleExpand,
  onCiteSelection,
  onRegisterMaterial,
  onClose,
  className,
}: DiagramStudioProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<DiagramCanvasHandle>(null);

  const [theme, setTheme] = useState<ThemeMode>(readDocumentTheme);
  const [isWide, setIsWide] = useState<boolean>(expanded);
  const [viewMode, setViewMode] = useState<'canvas' | 'xml'>('canvas');
  const [toolMode, setToolMode] = useState<ToolMode>('select');
  const [selection, setSelection] = useState<SelectionState>(EMPTY_SELECTION);
  const [viewport, setViewport] = useState<ViewportState>({ x: 40, y: 40, scale: 1 });
  const [xmlDraft, setXmlDraft] = useState<string>('');
  const [xmlError, setXmlError] = useState<string | null>(null);
  const [xmlCopied, setXmlCopied] = useState(false);
  const xmlCopyTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);
  const [registeringMaterial, setRegisteringMaterial] = useState(false);
  const autoFitKeyRef = useRef<string>('');

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (xmlCopyTimerRef.current !== null) {
        window.clearTimeout(xmlCopyTimerRef.current);
        xmlCopyTimerRef.current = null;
      }
    };
  }, []);

  const sync = useDiagramSync({
    projectId,
    path,
    client,
    initialXml,
    readOnly,
  });

  // Imperative reload trigger from host without remounting DiagramStudio.
  const lastReloadTriggerRef = useRef<number | undefined>(reloadTrigger);
  useEffect(() => {
    if (reloadTrigger === undefined) return;
    if (lastReloadTriggerRef.current === reloadTrigger) return;
    lastReloadTriggerRef.current = reloadTrigger;
    void sync.reload();
  }, [reloadTrigger, sync.reload]);

  // Track PrismLab light/dark theme live
  useEffect(() => {
    setTheme(readDocumentTheme());
    if (typeof MutationObserver === 'undefined') return;
    const observer = new MutationObserver(() => {
      setTheme(readDocumentTheme());
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });
    return () => observer.disconnect();
  }, []);

  // Adapt inspector dock layout automatically based on container width
  useEffect(() => {
    if (expanded) {
      setIsWide(true);
      return;
    }
    const el = rootRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const updateWidth = () => {
      setIsWide(el.clientWidth >= 820);
    };
    updateWidth();
    const ro = new ResizeObserver(updateWidth);
    ro.observe(el);
    return () => ro.disconnect();
  }, [expanded]);

  // Expose flushSave to host navigation refs so back/close can await pending edits
  useEffect(() => {
    if (!onFlushRef) return;
    onFlushRef.current = sync.flushSave;
    return () => {
      if (onFlushRef.current === sync.flushSave) {
        onFlushRef.current = null;
      }
    };
  }, [onFlushRef, sync.flushSave]);

  const handleClose = useCallback(() => {
    if (!onClose) return;
    void sync.flushSave();
    onClose();
  }, [onClose, sync]);

  // Reset selection when switching diagram file or page
  useEffect(() => {
    setSelection(EMPTY_SELECTION);
  }, [path, sync.activePage?.id]);

  // Auto-fit once when a file or page first loads in canvas view
  useEffect(() => {
    if (!visible || viewMode !== 'canvas' || !sync.activePage) return;
    const key = `${path}::${sync.activePage.id}`;
    if (autoFitKeyRef.current === key) return;
    autoFitKeyRef.current = key;
    const frame = window.requestAnimationFrame(() => {
      canvasRef.current?.fitToView();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [path, sync.activePage, viewMode, visible]);

  // Keep XML editor draft synced when entering XML mode or when external XML refreshes
  useEffect(() => {
    if (viewMode === 'xml') {
      setXmlDraft(sync.rawXml);
      setXmlError(null);
    }
  }, [sync.rawXml, viewMode]);

  const activePage = sync.activePage;

  const updateActivePage = useCallback(
    (updater: (page: DiagramPage) => DiagramPage) => {
      sync.mutateDocument(curr => ({
        ...curr,
        pages: curr.pages.map(p => (p.id === curr.activePageId ? updater(p) : p)),
      }));
    },
    [sync]
  );

  const previewActivePage = useCallback(
    (nextPage: DiagramPage) => {
      if (!sync.doc) return;
      sync.replaceLiveDocument({
        ...sync.doc,
        pages: sync.doc.pages.map(p => (p.id === nextPage.id ? nextPage : p)),
      });
    },
    [sync]
  );

  const commitActivePage = useCallback(
    (beforePage: DiagramPage, afterPage: DiagramPage) => {
      if (!sync.doc) return;
      const beforeDoc: DiagramDocument = {
        ...sync.doc,
        pages: sync.doc.pages.map(p => (p.id === beforePage.id ? beforePage : p)),
      };
      const afterDoc: DiagramDocument = {
        ...sync.doc,
        pages: sync.doc.pages.map(p => (p.id === afterPage.id ? afterPage : p)),
      };
      sync.commitLiveDocument(beforeDoc, afterDoc);
    },
    [sync]
  );

  const handleAddPage = useCallback(() => {
    if (readOnly || !sync.doc) return;
    const newId = createCellId('page');
    const newName = `页面 ${sync.doc.pages.length + 1}`;
    sync.mutateDocument(curr => ({
      ...curr,
      activePageId: newId,
      pages: [
        ...curr.pages,
        {
          id: newId,
          name: newName,
          nodes: [],
          edges: [],
          modelAttrs: { ...(curr.pages[0]?.modelAttrs ?? {}) },
          dirty: true,
        },
      ],
    }));
    setSelection(EMPTY_SELECTION);
  }, [readOnly, sync]);

  const handleRenamePage = useCallback(
    (pageId: string, name: string) => {
      if (readOnly) return;
      sync.mutateDocument(curr => ({
        ...curr,
        pages: curr.pages.map(p => (p.id === pageId ? { ...p, name, dirty: true } : p)),
      }));
    },
    [readOnly, sync]
  );

  const handleDeletePage = useCallback(
    (pageId: string) => {
      if (readOnly || !sync.doc || sync.doc.pages.length <= 1) return;
      sync.mutateDocument(curr => {
        const remaining = curr.pages.filter(p => p.id !== pageId);
        if (remaining.length === 0) return curr;
        const nextActive = curr.activePageId === pageId ? remaining[0].id : curr.activePageId;
        return {
          ...curr,
          pages: remaining,
          activePageId: nextActive,
        };
      });
      setSelection(EMPTY_SELECTION);
    },
    [readOnly, sync]
  );

  const handleInsertShape = useCallback(
    (shape: ShapeKind) => {
      if (readOnly || !activePage) return;
      const center = canvasRef.current?.getViewportCenter() ?? { x: 240, y: 180 };
      const size = getDefaultSizeForShape(shape);
      const stagger = (activePage.nodes.length % 5) * 16;
      const newNode: DiagramNode = {
        id: createCellId('n'),
        label: SHAPE_LABELS[shape],
        shape,
        x: snapToGrid(center.x - size.width / 2 + stagger),
        y: snapToGrid(center.y - size.height / 2 + stagger),
        width: size.width,
        height: size.height,
        parent: '1',
        fillColor:
          shape === 'note'
            ? '#fffbeb'
            : shape === 'container'
              ? '#f8fafc'
              : shape === 'swimlane'
                ? '#ffffff'
                : '#eff6ff',
        strokeColor:
          shape === 'note'
            ? '#f59e0b'
            : shape === 'container' || shape === 'swimlane'
              ? '#64748b'
              : '#3b82f6',
        fontColor: shape === 'note' ? '#78350f' : '#1e293b',
        strokeWidth: 1.5,
        dashed: shape === 'container',
        fontSize: 13,
        swimlaneStartSize: shape === 'swimlane' ? 30 : undefined,
        extraStyle: {},
      };

      updateActivePage(curr => ({
        ...curr,
        nodes: [...curr.nodes, newNode],
        dirty: true,
      }));
      setSelection({ nodeIds: [newNode.id], edgeIds: [] });
      setToolMode('select');
    },
    [activePage, readOnly, updateActivePage]
  );

  const handleAutoLayout = useCallback(
    (direction: LayoutDirection) => {
      if (readOnly || !activePage) return;
      updateActivePage(curr => autoLayout(curr, direction));
      window.requestAnimationFrame(() => {
        canvasRef.current?.fitToView();
      });
    },
    [activePage, readOnly, updateActivePage]
  );

  const selectedNodes = useMemo(() => {
    if (!activePage || selection.nodeIds.length === 0) return [];
    const set = new Set(selection.nodeIds);
    return activePage.nodes.filter(n => set.has(n.id));
  }, [activePage, selection.nodeIds]);

  const selectedEdges = useMemo(() => {
    if (!activePage || selection.edgeIds.length === 0) return [];
    const set = new Set(selection.edgeIds);
    return activePage.edges.filter(e => set.has(e.id));
  }, [activePage, selection.edgeIds]);

  const handleUpdateSelectedNodes = useCallback(
    (patch: Partial<DiagramNode>) => {
      if (readOnly || selection.nodeIds.length === 0) return;
      const set = new Set(selection.nodeIds);
      updateActivePage(curr => ({
        ...curr,
        nodes: curr.nodes.map(n => (set.has(n.id) ? { ...n, ...patch } : n)),
        dirty: true,
      }));
    },
    [readOnly, selection.nodeIds, updateActivePage]
  );

  const handleUpdateSelectedEdges = useCallback(
    (patch: Partial<DiagramEdge>) => {
      if (readOnly || selection.edgeIds.length === 0) return;
      const set = new Set(selection.edgeIds);
      updateActivePage(curr => ({
        ...curr,
        edges: curr.edges.map(e => (set.has(e.id) ? { ...e, ...patch } : e)),
        dirty: true,
      }));
    },
    [readOnly, selection.edgeIds, updateActivePage]
  );

  const handleLayerAction = useCallback(
    (direction: 'forward' | 'backward') => {
      if (readOnly || selection.nodeIds.length === 0) return;
      const set = new Set(selection.nodeIds);
      updateActivePage(curr => {
        const nextNodes = [...curr.nodes];
        if (direction === 'forward') {
          for (let i = nextNodes.length - 2; i >= 0; i--) {
            if (set.has(nextNodes[i].id) && !set.has(nextNodes[i + 1].id)) {
              const tmp = nextNodes[i];
              nextNodes[i] = nextNodes[i + 1];
              nextNodes[i + 1] = tmp;
            }
          }
        } else {
          for (let i = 1; i < nextNodes.length; i++) {
            if (set.has(nextNodes[i].id) && !set.has(nextNodes[i - 1].id)) {
              const tmp = nextNodes[i];
              nextNodes[i] = nextNodes[i - 1];
              nextNodes[i - 1] = tmp;
            }
          }
        }
        return { ...curr, nodes: nextNodes, dirty: true };
      });
    },
    [readOnly, selection.nodeIds, updateActivePage]
  );

  const handleAlignNodes = useCallback(
    (mode: AlignMode) => {
      if (readOnly || selection.nodeIds.length < 2) return;
      updateActivePage(curr => ({
        ...curr,
        nodes: alignNodes(curr.nodes, selection.nodeIds, mode),
        dirty: true,
      }));
    },
    [readOnly, selection.nodeIds, updateActivePage]
  );

  const handleDistributeNodes = useCallback(
    (axis: DistributeAxis) => {
      if (readOnly || selection.nodeIds.length < 3) return;
      updateActivePage(curr => ({
        ...curr,
        nodes: distributeNodes(curr.nodes, selection.nodeIds, axis),
        dirty: true,
      }));
    },
    [readOnly, selection.nodeIds, updateActivePage]
  );

  const handleDeleteSelection = useCallback(() => {
    if (readOnly || !activePage) return;
    if (selection.nodeIds.length === 0 && selection.edgeIds.length === 0) return;
    const delNodes = collectDescendantNodeIds(activePage.nodes, selection.nodeIds);
    const delEdges = new Set(selection.edgeIds);
    updateActivePage(curr => ({
      ...curr,
      nodes: curr.nodes.filter(n => !delNodes.has(n.id)),
      edges: curr.edges.filter(
        e =>
          !delEdges.has(e.id) &&
          (!e.source || !delNodes.has(e.source)) &&
          (!e.target || !delNodes.has(e.target))
      ),
      dirty: true,
    }));
    setSelection(EMPTY_SELECTION);
  }, [activePage, readOnly, selection, updateActivePage]);

  const handleCite = useCallback(() => {
    if (!onCiteSelection || !activePage) return;
    const payload = buildCitationPayload(path, activePage, selectedNodes, selectedEdges);
    onCiteSelection(payload);
    publishToast({ message: '已将图表引用插入对话输入框', tone: 'success', durationMs: 2400 });
  }, [activePage, onCiteSelection, path, selectedEdges, selectedNodes]);

  const canRegisterMaterial = Boolean(onRegisterMaterial || client?.registerAsMaterial);

  const handleRegisterMaterial = useCallback(async () => {
    if (!canRegisterMaterial || registeringMaterial) return;
    setRegisteringMaterial(true);
    try {
      if (onRegisterMaterial) {
        await onRegisterMaterial(path);
      } else if (client?.registerAsMaterial) {
        const res = await client.registerAsMaterial(projectId, path);
        publishToast({
          message: res.message || '已将此图表登记为项目资料',
          tone: 'success',
        });
      }
    } catch {
      publishToast({
        message: '登记资料失败，请重试。',
        tone: 'error',
      });
    } finally {
      setRegisteringMaterial(false);
    }
  }, [canRegisterMaterial, client, onRegisterMaterial, path, projectId, registeringMaterial]);

  const handleExportDrawio = useCallback(() => {
    if (!sync.doc) return;
    exportDrawioFile(sync.doc, path);
    publishToast({ message: '已导出标准 .drawio 文件', tone: 'info', durationMs: 2400 });
  }, [path, sync.doc]);

  const handleExportSvg = useCallback(() => {
    if (!activePage) return;
    exportSvgFile(activePage, `${path}-${activePage.name}`, theme);
    publishToast({ message: '已导出 .svg 矢量图', tone: 'info', durationMs: 2400 });
  }, [activePage, path, theme]);

  const handleExportPng = useCallback(async () => {
    if (!activePage) return;
    try {
      await exportPngFile(activePage, `${path}-${activePage.name}`, theme, 2);
      publishToast({ message: '已导出 2× 高清 .png 图像', tone: 'info', durationMs: 2400 });
    } catch {
      publishToast({
        message: 'PNG 导出失败，请重试。',
        tone: 'error',
      });
    }
  }, [activePage, path, theme]);

  const handleApplyXml = useCallback(async () => {
    setXmlError(null);
    try {
      await sync.applyRawXml(xmlDraft);
      setViewMode('canvas');
      publishToast({ message: 'XML 已应用并同步到画布', tone: 'success', durationMs: 2400 });
    } catch (err) {
      setXmlError(err instanceof Error ? err.message : 'XML 格式无效，未能解析。');
    }
  }, [sync, xmlDraft]);

  const handleCopyXml = useCallback(async () => {
    try {
      await navigator.clipboard.writeText(xmlDraft || sync.rawXml);
      if (!mountedRef.current) return;
      setXmlCopied(true);
      if (xmlCopyTimerRef.current !== null) {
        window.clearTimeout(xmlCopyTimerRef.current);
      }
      xmlCopyTimerRef.current = window.setTimeout(() => {
        xmlCopyTimerRef.current = null;
        setXmlCopied(false);
      }, 1600);
    } catch {
      publishToast({ message: '无法写入剪贴板，请手动全选复制。', tone: 'error' });
    }
  }, [sync.rawXml, xmlDraft]);

  const selectionCount = selection.nodeIds.length + selection.edgeIds.length;
  const inspectorOpen = isWide && viewMode === 'canvas' && !!activePage && selectionCount > 0;
  const inspectorResize = useBoundaryResize({
    storageKey: DIAGRAM_INSPECTOR_WIDTH_KEY,
    defaultWidth: 256,
    min: 208,
    max: 432,
    step: 16,
    edge: 'left',
    disabled: !inspectorOpen,
  });
  const rootClasses = ['ds-studio', className ?? ''].filter(Boolean).join(' ');

  return (
    <section
      ref={rootRef}
      className={rootClasses}
      data-layout={isWide ? 'wide' : 'compact'}
      data-theme={theme}
      data-inspector-width={inspectorResize.width}
      data-inspector-resizing={inspectorResize.dragging ? 'true' : undefined}
      aria-label={`Draw.io 图表工作台：${path}`}
    >
      <DiagramToolbar
        pages={sync.doc?.pages ?? []}
        activePageId={activePage?.id ?? ''}
        viewMode={viewMode}
        toolMode={toolMode}
        syncStatus={sync.status}
        zoomScale={viewport.scale}
        selectionCount={selectionCount}
        canUndo={sync.canUndo}
        canRedo={sync.canRedo}
        readOnly={readOnly}
        expanded={expanded}
        registeringMaterial={registeringMaterial}
        onSelectPage={sync.setActivePageId}
        onAddPage={handleAddPage}
        onRenamePage={handleRenamePage}
        onDeletePage={handleDeletePage}
        onViewModeChange={setViewMode}
        onToolModeChange={setToolMode}
        onInsertShape={handleInsertShape}
        onUndo={sync.undo}
        onRedo={sync.redo}
        onAutoLayout={handleAutoLayout}
        onZoomIn={() => canvasRef.current?.zoomIn()}
        onZoomOut={() => canvasRef.current?.zoomOut()}
        onResetZoom={() => canvasRef.current?.resetZoom()}
        onFitToView={() => canvasRef.current?.fitToView()}
        onCiteSelection={onCiteSelection ? handleCite : undefined}
        onRegisterMaterial={canRegisterMaterial ? handleRegisterMaterial : undefined}
        onExportDrawio={handleExportDrawio}
        onExportSvg={handleExportSvg}
        onExportPng={() => void handleExportPng()}
        onToggleExpand={onToggleExpand}
        onClose={onClose ? handleClose : undefined}
      />

      {/* Non-destructive remote conflict banner */}
      {sync.conflict && (
        <div className="ds-banner ds-banner-warning" role="alert">
          <div className="ds-banner-text">
            <AlertTriangle size={15} aria-hidden="true" />
            <span>图表已在别处更新，已暂停自动保存。</span>
          </div>
          <div className="ds-banner-actions">
            <button
              type="button"
              className="ds-banner-btn ds-banner-btn-primary"
              onClick={() => void sync.acceptRemote()}
            >
              载入最新版本
            </button>
            <button
              type="button"
              className="ds-banner-btn"
              onClick={() => void sync.overwriteWithLocal()}
            >
              用本地覆盖
            </button>
          </div>
        </div>
      )}

      {/* Load / save error notice */}
      {sync.error && !sync.conflict && (
        <ErrorNotice
          compact
          tone="error"
          role="alert"
          className="ds-notice"
          summary="图表同步失败，请重试。"
          detail={sync.error}
          action={(
            <button
              type="button"
              className="ds-banner-btn"
              onClick={() => void (sync.doc ? sync.saveNow() : sync.reload())}
            >
              <RefreshCw size={12} aria-hidden="true" />
              <span>重试</span>
            </button>
          )}
        />
      )}

      {/* Main workspace body */}
      <div className="ds-workspace">
        {sync.status === 'loading' && !activePage ? (
          <div className="ds-loading-state" role="status">
            <LoaderCircle size={18} className="ds-spin" aria-hidden="true" />
            <span>正在解析 .drawio 图表…</span>
          </div>
        ) : viewMode === 'xml' ? (
          <div className="ds-xml-pane">
            <div className="ds-xml-toolbar">
              <span className="ds-xml-hint">标准 draw.io mxfile XML</span>
              <div className="ds-xml-actions">
                <button type="button" className="ds-mini-btn" onClick={() => void handleCopyXml()}>
                  {xmlCopied ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
                  <span>{xmlCopied ? '已复制' : '复制 XML'}</span>
                </button>
                {!readOnly && (
                  <button
                    type="button"
                    className="ds-mini-btn ds-mini-btn-accent"
                    onClick={() => void handleApplyXml()}
                  >
                    应用 XML 到画布
                  </button>
                )}
              </div>
            </div>
            {xmlError && (
              <ErrorNotice compact tone="error" role="alert" className="ds-notice" summary="XML 没有应用，请检查格式。" detail={xmlError}/>
            )}
            <textarea
              className="ds-xml-editor"
              value={xmlDraft}
              readOnly={readOnly}
              spellCheck={false}
              aria-label=".drawio XML 源码"
              onChange={e => {
                setXmlDraft(e.target.value);
                if (xmlError) setXmlError(null);
              }}
            />
          </div>
        ) : activePage ? (
          <>
            <div className="ds-canvas-stage">
              <DiagramCanvas
                ref={canvasRef}
                page={activePage}
                theme={theme}
                toolMode={toolMode}
                selection={selection}
                agentHighlight={sync.agentHighlight}
                viewport={viewport}
                readOnly={readOnly}
                visible={visible}
                onViewportChange={setViewport}
                onToolModeChange={setToolMode}
                onSelectionChange={setSelection}
                onMutatePage={updateActivePage}
                onPreviewPage={previewActivePage}
                onCommitPage={commitActivePage}
                onUndo={sync.undo}
                onRedo={sync.redo}
              />

              {activePage.nodes.length === 0 && activePage.edges.length === 0 && (
                <div className="ds-empty-canvas-hint">
                  <span>{readOnly ? '此页暂无图形。' : '空白画布，用「图形」添加节点。'}</span>
                </div>
              )}
            </div>

            {selectionCount > 0 && (
              <>
                {isWide && (
                  <div
                    className="ds-inspector-resizer"
                    aria-label="调整元素属性面板宽度"
                    title="调整面板宽度"
                    data-dragging={inspectorResize.dragging ? 'true' : undefined}
                    {...inspectorResize.handleProps}
                  />
                )}
                <DiagramInspector
                  selectedNodes={selectedNodes}
                  selectedEdges={selectedEdges}
                  readOnly={readOnly}
                  onUpdateNodes={handleUpdateSelectedNodes}
                  onUpdateEdges={handleUpdateSelectedEdges}
                  onLayerAction={handleLayerAction}
                  onAlignNodes={handleAlignNodes}
                  onDistributeNodes={handleDistributeNodes}
                  onDeleteSelection={handleDeleteSelection}
                  onClearSelection={() => setSelection(EMPTY_SELECTION)}
                  onCiteSelection={onCiteSelection ? handleCite : undefined}
                />
              </>
            )}
          </>
        ) : (
          <div className="ds-loading-state">
            <span>未能加载此图表。</span>
          </div>
        )}
      </div>

      {/* Subtle status footer */}
      {activePage && viewMode === 'canvas' && (
        <footer className="ds-statusbar">
          <span className="ds-status-counts">
            {activePage.nodes.length} 节点 · {activePage.edges.length} 连线
            {selectionCount > 0 ? ` · 已选 ${selectionCount}` : ''}
          </span>
          <span className="ds-status-shortcuts">
            {readOnly
              ? '滚轮缩放 · 空格平移 · 0 适应画布'
              : '双击编辑 · 拖拽连线 · 空格平移'}
          </span>
        </footer>
      )}
    </section>
  );
}
