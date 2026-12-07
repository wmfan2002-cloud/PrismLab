import {
  forwardRef,
  useCallback,
  useEffect,
  useId,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from 'react';
import {
  MIN_NODE_HEIGHT,
  MIN_NODE_WIDTH,
  buildShapeGeometry,
  clamp,
  collectDescendantNodeIds,
  computeEdgeRoute,
  estimateTextWidth,
  findNearestPort,
  getAllPorts,
  getNodeLabelBox,
  getPageBounds,
  getPortPoint,
  isContainerShape,
  resolveEdgeColors,
  resolveNodeColors,
  snapToGrid,
  wrapLabelLines,
} from './geometry';
import { createCellId } from './mxCodec';
import type {
  AgentHighlightState,
  ArrowKind,
  DiagramEdge,
  DiagramNode,
  DiagramPage,
  DiagramPoint,
  PortSide,
  SelectionState,
  ThemeMode,
  ToolMode,
  ViewportState,
} from './types';

export interface DiagramCanvasHandle {
  fitToView: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  resetZoom: () => void;
  getViewportCenter: () => DiagramPoint;
}

export interface DiagramCanvasProps {
  page: DiagramPage;
  theme: ThemeMode;
  toolMode: ToolMode;
  selection: SelectionState;
  agentHighlight: AgentHighlightState;
  viewport: ViewportState;
  readOnly?: boolean;
  visible?: boolean;
  onViewportChange: (next: ViewportState) => void;
  onToolModeChange: (mode: ToolMode) => void;
  onSelectionChange: (next: SelectionState) => void;
  onMutatePage: (updater: (page: DiagramPage) => DiagramPage) => void;
  onPreviewPage: (nextPage: DiagramPage) => void;
  onCommitPage: (beforePage: DiagramPage, afterPage: DiagramPage) => void;
  onUndo: () => void;
  onRedo: () => void;
}

type ResizeHandleId = 'nw' | 'n' | 'ne' | 'e' | 'se' | 's' | 'sw' | 'w';

interface DragMoveSession {
  kind: 'move';
  pointerId: number;
  startCanvas: DiagramPoint;
  beforePage: DiagramPage;
  movingIds: Set<string>;
  origins: Map<string, DiagramPoint>;
  moved: boolean;
}

interface ResizeSession {
  kind: 'resize';
  pointerId: number;
  nodeId: string;
  handle: ResizeHandleId;
  startCanvas: DiagramPoint;
  beforePage: DiagramPage;
  origin: { x: number; y: number; width: number; height: number };
  moved: boolean;
}

interface PanSession {
  kind: 'pan';
  pointerId: number;
  startClient: DiagramPoint;
  startViewport: ViewportState;
}

interface MarqueeSession {
  kind: 'marquee';
  pointerId: number;
  startCanvas: DiagramPoint;
  currentCanvas: DiagramPoint;
  additive: boolean;
  baseSelection: SelectionState;
}

interface ConnectSession {
  kind: 'connect';
  pointerId: number;
  sourceNodeId: string;
  sourcePort: PortSide;
  startPoint: DiagramPoint;
  currentPoint: DiagramPoint;
  snapTarget: { nodeId: string; side: PortSide; point: DiagramPoint } | null;
}

type ActiveGesture =
  | DragMoveSession
  | ResizeSession
  | PanSession
  | MarqueeSession
  | ConnectSession;

interface InlineEditState {
  targetKind: 'node' | 'edge';
  id: string;
  value: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

const RESIZE_HANDLES: readonly ResizeHandleId[] = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'];
const MIN_SCALE = 0.2;
const MAX_SCALE = 3.0;

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target.closest('input, textarea, select, [contenteditable="true"]')) return true;
  return false;
}

function markerIdFor(uid: string, kind: ArrowKind, position: 'start' | 'end', color: string): string {
  const safeColor = color.replace(/[^a-zA-Z0-9]/g, '');
  return `${uid}-mk-${kind}-${position}-${safeColor}`;
}

function renderArrowMarker(
  id: string,
  kind: ArrowKind,
  position: 'start' | 'end',
  color: string
) {
  if (kind === 'none') return null;
  const isStart = position === 'start';
  switch (kind) {
    case 'classic':
      return (
        <marker
          key={id}
          id={id}
          viewBox="0 0 12 10"
          refX={isStart ? 1 : 11}
          refY={5}
          markerWidth={9}
          markerHeight={7.5}
          orient="auto"
          markerUnits="strokeWidth"
        >
          <path
            d={isStart ? 'M 11 1 L 1 5 L 11 9 L 8.2 5 Z' : 'M 1 1 L 11 5 L 1 9 L 3.8 5 Z'}
            fill={color}
          />
        </marker>
      );
    case 'block':
      return (
        <marker
          key={id}
          id={id}
          viewBox="0 0 10 10"
          refX={isStart ? 1 : 9}
          refY={5}
          markerWidth={8}
          markerHeight={8}
          orient="auto"
          markerUnits="strokeWidth"
        >
          <path
            d={isStart ? 'M 9 1 L 1 5 L 9 9 Z' : 'M 1 1 L 9 5 L 1 9 Z'}
            fill={color}
          />
        </marker>
      );
    case 'open':
      return (
        <marker
          key={id}
          id={id}
          viewBox="0 0 12 10"
          refX={isStart ? 2 : 10}
          refY={5}
          markerWidth={9}
          markerHeight={8}
          orient="auto"
          markerUnits="strokeWidth"
        >
          <path
            d={isStart ? 'M 10 1.5 L 2 5 L 10 8.5' : 'M 2 1.5 L 10 5 L 2 8.5'}
            fill="none"
            stroke={color}
            strokeWidth={1.5}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </marker>
      );
    case 'diamond':
      return (
        <marker
          key={id}
          id={id}
          viewBox="0 0 12 10"
          refX={isStart ? 1 : 11}
          refY={5}
          markerWidth={9}
          markerHeight={8}
          orient="auto"
          markerUnits="strokeWidth"
        >
          <path d="M 1 5 L 6 1 L 11 5 L 6 9 Z" fill={color} />
        </marker>
      );
    case 'oval':
      return (
        <marker
          key={id}
          id={id}
          viewBox="0 0 10 10"
          refX={5}
          refY={5}
          markerWidth={7}
          markerHeight={7}
          orient="auto"
          markerUnits="strokeWidth"
        >
          <circle cx={5} cy={5} r={3.4} fill={color} />
        </marker>
      );
  }
}

function getResizeHandlePosition(
  node: DiagramNode,
  handle: ResizeHandleId
): DiagramPoint {
  const x0 = node.x;
  const x1 = node.x + node.width / 2;
  const x2 = node.x + node.width;
  const y0 = node.y;
  const y1 = node.y + node.height / 2;
  const y2 = node.y + node.height;
  switch (handle) {
    case 'nw': return { x: x0, y: y0 };
    case 'n': return { x: x1, y: y0 };
    case 'ne': return { x: x2, y: y0 };
    case 'e': return { x: x2, y: y1 };
    case 'se': return { x: x2, y: y2 };
    case 's': return { x: x1, y: y2 };
    case 'sw': return { x: x0, y: y2 };
    case 'w': return { x: x0, y: y1 };
  }
}

export const DiagramCanvas = forwardRef<DiagramCanvasHandle, DiagramCanvasProps>(
  function DiagramCanvas(
    {
      page,
      theme,
      toolMode,
      selection,
      agentHighlight,
      viewport,
      readOnly = false,
      visible = true,
      onViewportChange,
      onToolModeChange,
      onSelectionChange,
      onMutatePage,
      onPreviewPage,
      onCommitPage,
      onUndo,
      onRedo,
    },
    ref
  ) {
    const rawId = useId();
    const uid = useMemo(() => rawId.replace(/[^a-zA-Z0-9_-]/g, ''), [rawId]);
    const containerRef = useRef<HTMLDivElement>(null);
    const svgRef = useRef<SVGSVGElement>(null);
    const inlineTextareaRef = useRef<HTMLTextAreaElement>(null);

    const [hoveredNodeId, setHoveredNodeId] = useState<string | null>(null);
    const [spacePressed, setSpacePressed] = useState(false);
    const [isPanning, setIsPanning] = useState(false);
    const [marqueeBox, setMarqueeBox] = useState<{ x: number; y: number; width: number; height: number } | null>(null);
    const [connectPreview, setConnectPreview] = useState<{
      from: DiagramPoint;
      to: DiagramPoint;
      snapTarget: { nodeId: string; side: PortSide; point: DiagramPoint } | null;
    } | null>(null);
    const [inlineEdit, setInlineEdit] = useState<InlineEditState | null>(null);

    const gestureRef = useRef<ActiveGesture | null>(null);
    const composingRef = useRef(false);
    const pageRef = useRef(page);
    pageRef.current = page;
    const viewportRef = useRef(viewport);
    viewportRef.current = viewport;
    const selectionRef = useRef(selection);
    selectionRef.current = selection;

    const selectedNodeSet = useMemo(() => new Set(selection.nodeIds), [selection.nodeIds]);
    const selectedEdgeSet = useMemo(() => new Set(selection.edgeIds), [selection.edgeIds]);
    const nodeMap = useMemo(() => new Map(page.nodes.map(n => [n.id, n])), [page.nodes]);

    const clientToCanvas = useCallback((clientX: number, clientY: number): DiagramPoint => {
      const svg = svgRef.current;
      if (!svg) return { x: clientX, y: clientY };
      const rect = svg.getBoundingClientRect();
      const vp = viewportRef.current;
      return {
        x: (clientX - rect.left - vp.x) / vp.scale,
        y: (clientY - rect.top - vp.y) / vp.scale,
      };
    }, []);

    const fitToView = useCallback(() => {
      const svg = svgRef.current;
      if (!svg) return;
      const rect = svg.getBoundingClientRect();
      if (rect.width < 10 || rect.height < 10) return;

      const bounds = getPageBounds(pageRef.current);
      if (!bounds) {
        onViewportChange({ x: Math.round(rect.width / 2 - 200), y: Math.round(rect.height / 2 - 140), scale: 1 });
        return;
      }

      const padding = 44;
      const availW = Math.max(80, rect.width - padding * 2);
      const availH = Math.max(80, rect.height - padding * 2);
      const nextScale = clamp(Math.min(availW / bounds.width, availH / bounds.height, 1.15), MIN_SCALE, MAX_SCALE);
      const cx = bounds.x + bounds.width / 2;
      const cy = bounds.y + bounds.height / 2;
      onViewportChange({
        x: Math.round(rect.width / 2 - cx * nextScale),
        y: Math.round(rect.height / 2 - cy * nextScale),
        scale: +nextScale.toFixed(3),
      });
    }, [onViewportChange]);

    const zoomByFactor = useCallback(
      (factor: number, anchorClient?: DiagramPoint) => {
        const svg = svgRef.current;
        const vp = viewportRef.current;
        const nextScale = clamp(+(vp.scale * factor).toFixed(3), MIN_SCALE, MAX_SCALE);
        if (!svg) {
          onViewportChange({ ...vp, scale: nextScale });
          return;
        }
        const rect = svg.getBoundingClientRect();
        const localX = anchorClient ? anchorClient.x - rect.left : rect.width / 2;
        const localY = anchorClient ? anchorClient.y - rect.top : rect.height / 2;
        const canvasX = (localX - vp.x) / vp.scale;
        const canvasY = (localY - vp.y) / vp.scale;
        onViewportChange({
          x: Math.round(localX - canvasX * nextScale),
          y: Math.round(localY - canvasY * nextScale),
          scale: nextScale,
        });
      },
      [onViewportChange]
    );

    const getViewportCenter = useCallback((): DiagramPoint => {
      const svg = svgRef.current;
      const vp = viewportRef.current;
      if (!svg) return { x: 240, y: 180 };
      const rect = svg.getBoundingClientRect();
      return {
        x: snapToGrid((rect.width / 2 - vp.x) / vp.scale),
        y: snapToGrid((rect.height / 2 - vp.y) / vp.scale),
      };
    }, []);

    useImperativeHandle(
      ref,
      () => ({
        fitToView,
        zoomIn: () => zoomByFactor(1.2),
        zoomOut: () => zoomByFactor(1 / 1.2),
        resetZoom: () => {
          const svg = svgRef.current;
          const vp = viewportRef.current;
          if (!svg) {
            onViewportChange({ ...vp, scale: 1 });
            return;
          }
          const rect = svg.getBoundingClientRect();
          const cx = (rect.width / 2 - vp.x) / vp.scale;
          const cy = (rect.height / 2 - vp.y) / vp.scale;
          onViewportChange({
            x: Math.round(rect.width / 2 - cx),
            y: Math.round(rect.height / 2 - cy),
            scale: 1,
          });
        },
        getViewportCenter,
      }),
      [fitToView, getViewportCenter, onViewportChange, zoomByFactor]
    );

    // Non-passive wheel zoom-to-cursor
    useEffect(() => {
      const svg = svgRef.current;
      if (!svg) return;
      const handleWheel = (event: WheelEvent) => {
        event.preventDefault();
        const factor = Math.exp(-event.deltaY * 0.0014);
        zoomByFactor(factor, { x: event.clientX, y: event.clientY });
      };
      svg.addEventListener('wheel', handleWheel, { passive: false });
      return () => svg.removeEventListener('wheel', handleWheel);
    }, [zoomByFactor]);

    // Auto-focus inline textarea when opened
    useEffect(() => {
      if (!inlineEdit) return;
      const el = inlineTextareaRef.current;
      if (el) {
        el.focus();
        el.select();
      }
    }, [inlineEdit?.id, inlineEdit?.targetKind]);

    const commitInlineEdit = useCallback(() => {
      if (!inlineEdit) return;
      const { targetKind, id, value } = inlineEdit;
      setInlineEdit(null);
      if (readOnly) return;
      onMutatePage(curr => {
        if (targetKind === 'node') {
          const existing = curr.nodes.find(n => n.id === id);
          if (!existing || existing.label === value) return curr;
          return {
            ...curr,
            nodes: curr.nodes.map(n => (n.id === id ? { ...n, label: value } : n)),
            dirty: true,
          };
        }
        const existingEdge = curr.edges.find(e => e.id === id);
        if (!existingEdge || existingEdge.label === value) return curr;
        return {
          ...curr,
          edges: curr.edges.map(e => (e.id === id ? { ...e, label: value } : e)),
          dirty: true,
        };
      });
    }, [inlineEdit, onMutatePage, readOnly]);

    const startNodeInlineEdit = useCallback(
      (node: DiagramNode) => {
        if (readOnly) return;
        const box = getNodeLabelBox(node);
        const editW = Math.max(96, box.width);
        const editH = Math.max(36, Math.min(node.height, Math.max(box.height, 44)));
        const editX = node.x + box.x + (box.width - editW) / 2;
        const editY =
          box.valign === 'top'
            ? node.y + box.y
            : box.valign === 'bottom'
              ? node.y + box.y
              : node.y + box.y + (box.height - editH) / 2;
        setInlineEdit({
          targetKind: 'node',
          id: node.id,
          value: node.label,
          x: editX,
          y: editY,
          width: editW,
          height: editH,
        });
      },
      [readOnly]
    );

    const startEdgeInlineEdit = useCallback(
      (edge: DiagramEdge, midpoint: DiagramPoint) => {
        if (readOnly) return;
        const editW = 148;
        const editH = 38;
        setInlineEdit({
          targetKind: 'edge',
          id: edge.id,
          value: edge.label,
          x: midpoint.x - editW / 2,
          y: midpoint.y - editH / 2,
          width: editW,
          height: editH,
        });
      },
      [readOnly]
    );

    const deleteSelection = useCallback(() => {
      if (readOnly) return;
      const sel = selectionRef.current;
      if (sel.nodeIds.length === 0 && sel.edgeIds.length === 0) return;
      const delNodes = collectDescendantNodeIds(pageRef.current.nodes, sel.nodeIds);
      const delEdges = new Set(sel.edgeIds);
      onMutatePage(curr => ({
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
      onSelectionChange({ nodeIds: [], edgeIds: [] });
    }, [onMutatePage, onSelectionChange, readOnly]);

    const duplicateSelection = useCallback(() => {
      if (readOnly) return;
      const sel = selectionRef.current;
      if (sel.nodeIds.length === 0) return;
      const curr = pageRef.current;
      const toCloneIds = collectDescendantNodeIds(curr.nodes, sel.nodeIds);
      const idRemap = new Map<string, string>();
      for (const id of toCloneIds) {
        idRemap.set(id, createCellId('n'));
      }

      const clonedNodes: DiagramNode[] = curr.nodes
        .filter(n => toCloneIds.has(n.id))
        .map(n => ({
          ...n,
          id: idRemap.get(n.id)!,
          parent: idRemap.get(n.parent) ?? n.parent,
          x: n.x + 20,
          y: n.y + 20,
          extraStyle: { ...n.extraStyle },
        }));

      const clonedEdges: DiagramEdge[] = curr.edges
        .filter(e => e.source && e.target && toCloneIds.has(e.source) && toCloneIds.has(e.target))
        .map(e => ({
          ...e,
          id: createCellId('e'),
          source: idRemap.get(e.source!)!,
          target: idRemap.get(e.target!)!,
          parent: idRemap.get(e.parent) ?? e.parent,
          waypoints: e.waypoints.map(wp => ({ x: wp.x + 20, y: wp.y + 20 })),
          extraStyle: { ...e.extraStyle },
        }));

      onMutatePage(p => ({
        ...p,
        nodes: [...p.nodes, ...clonedNodes],
        edges: [...p.edges, ...clonedEdges],
        dirty: true,
      }));
      onSelectionChange({
        nodeIds: sel.nodeIds.map(id => idRemap.get(id)!).filter(Boolean),
        edgeIds: clonedEdges.map(e => e.id),
      });
    }, [onMutatePage, onSelectionChange, readOnly]);

    // Global space-bar pan tracking & canvas keyboard shortcuts
    useEffect(() => {
      if (!visible) {
        setSpacePressed(false);
        return;
      }

      const onKeyDown = (event: KeyboardEvent) => {
        if (!visible) return;
        if (event.defaultPrevented || event.isComposing || composingRef.current) return;
        if (isTypingTarget(event.target)) return;

        // Only handle shortcuts when visible and focus is strictly inside the canvas container
        const container = containerRef.current;
        if (!container || container.closest('[hidden], [inert]')) return;
        const activeEl = document.activeElement;
        if (!activeEl || !container.contains(activeEl)) return;

        const mod = event.ctrlKey || event.metaKey;

        if (event.code === 'Space' && !mod) {
          event.preventDefault();
          setSpacePressed(true);
          return;
        }

        if (mod && event.key.toLowerCase() === 'z') {
          if (readOnly) return;
          event.preventDefault();
          if (event.shiftKey) onRedo();
          else onUndo();
          return;
        }
        if (mod && event.key.toLowerCase() === 'y') {
          if (readOnly) return;
          event.preventDefault();
          onRedo();
          return;
        }
        if (mod && event.key.toLowerCase() === 'd') {
          if (readOnly) return;
          event.preventDefault();
          duplicateSelection();
          return;
        }
        if (mod && event.key.toLowerCase() === 'a') {
          event.preventDefault();
          onSelectionChange({
            nodeIds: pageRef.current.nodes.map(n => n.id),
            edgeIds: [],
          });
          return;
        }

        if (mod || event.altKey) return;

        switch (event.key) {
          case 'v':
          case 'V':
            event.preventDefault();
            onToolModeChange('select');
            break;
          case 'h':
          case 'H':
            event.preventDefault();
            onToolModeChange('pan');
            break;
          case 'c':
          case 'C':
            if (!readOnly) {
              event.preventDefault();
              onToolModeChange('connect');
            }
            break;
          case '0':
            event.preventDefault();
            fitToView();
            break;
          case '=':
          case '+':
            event.preventDefault();
            zoomByFactor(1.2);
            break;
          case '-':
            event.preventDefault();
            zoomByFactor(1 / 1.2);
            break;
          case 'Delete':
          case 'Backspace':
            if (!readOnly) {
              event.preventDefault();
              deleteSelection();
            }
            break;
          case 'ArrowUp':
          case 'ArrowDown':
          case 'ArrowLeft':
          case 'ArrowRight': {
            if (readOnly || selectionRef.current.nodeIds.length === 0) break;
            event.preventDefault();
            const step = event.shiftKey ? 1 : 10;
            const dx = event.key === 'ArrowLeft' ? -step : event.key === 'ArrowRight' ? step : 0;
            const dy = event.key === 'ArrowUp' ? -step : event.key === 'ArrowDown' ? step : 0;
            const moving = collectDescendantNodeIds(pageRef.current.nodes, selectionRef.current.nodeIds);
            onMutatePage(curr => ({
              ...curr,
              nodes: curr.nodes.map(n => (moving.has(n.id) ? { ...n, x: n.x + dx, y: n.y + dy } : n)),
              dirty: true,
            }));
            break;
          }
        }
      };

      const onKeyUp = (event: KeyboardEvent) => {
        if (event.code === 'Space') {
          setSpacePressed(false);
        }
      };

      const onWindowBlur = () => setSpacePressed(false);

      window.addEventListener('keydown', onKeyDown);
      window.addEventListener('keyup', onKeyUp);
      window.addEventListener('blur', onWindowBlur);
      return () => {
        window.removeEventListener('keydown', onKeyDown);
        window.removeEventListener('keyup', onKeyUp);
        window.removeEventListener('blur', onWindowBlur);
      };
    }, [
      deleteSelection,
      duplicateSelection,
      fitToView,
      onMutatePage,
      onRedo,
      onSelectionChange,
      onToolModeChange,
      onUndo,
      readOnly,
      visible,
      zoomByFactor,
    ]);

    const captureSvgPointer = (pointerId: number) => {
      try {
        svgRef.current?.setPointerCapture(pointerId);
      } catch {
        // Ignore if pointer already released or synthetic event in tests
      }
    };

    const releaseSvgPointer = (pointerId: number) => {
      try {
        if (svgRef.current?.hasPointerCapture(pointerId)) {
          svgRef.current.releasePointerCapture(pointerId);
        }
      } catch {
        // Ignore
      }
    };

    const startPan = (event: ReactPointerEvent<SVGElement>) => {
      captureSvgPointer(event.pointerId);
      setIsPanning(true);
      gestureRef.current = {
        kind: 'pan',
        pointerId: event.pointerId,
        startClient: { x: event.clientX, y: event.clientY },
        startViewport: viewportRef.current,
      };
    };

    const startConnect = (
      event: ReactPointerEvent<SVGElement>,
      sourceNode: DiagramNode,
      sourcePort: PortSide
    ) => {
      containerRef.current?.focus({ preventScroll: true });
      if (readOnly) return;
      event.stopPropagation();
      captureSvgPointer(event.pointerId);
      const startPoint = getPortPoint(sourceNode, sourcePort);
      const cursor = clientToCanvas(event.clientX, event.clientY);
      gestureRef.current = {
        kind: 'connect',
        pointerId: event.pointerId,
        sourceNodeId: sourceNode.id,
        sourcePort,
        startPoint,
        currentPoint: cursor,
        snapTarget: null,
      };
      setConnectPreview({ from: startPoint, to: cursor, snapTarget: null });
    };

    const handleCanvasPointerDown = (event: ReactPointerEvent<SVGSVGElement>) => {
      containerRef.current?.focus({ preventScroll: true });
      if (inlineEdit) {
        commitInlineEdit();
      }

      // Middle mouse button or Space-drag or Pan mode always pans
      if (event.button === 1 || spacePressed || toolMode === 'pan') {
        event.preventDefault();
        startPan(event);
        return;
      }

      if (event.button !== 0) return;

      // Background click: start marquee selection in select mode
      const startCanvas = clientToCanvas(event.clientX, event.clientY);
      if (!event.shiftKey) {
        onSelectionChange({ nodeIds: [], edgeIds: [] });
      }
      if (toolMode === 'select') {
        captureSvgPointer(event.pointerId);
        gestureRef.current = {
          kind: 'marquee',
          pointerId: event.pointerId,
          startCanvas,
          currentCanvas: startCanvas,
          additive: event.shiftKey,
          baseSelection: event.shiftKey ? selectionRef.current : { nodeIds: [], edgeIds: [] },
        };
        setMarqueeBox({ x: startCanvas.x, y: startCanvas.y, width: 0, height: 0 });
      }
    };

    const handleNodePointerDown = (event: ReactPointerEvent<SVGGElement>, node: DiagramNode) => {
      containerRef.current?.focus({ preventScroll: true });
      if (inlineEdit) commitInlineEdit();

      if (event.button === 1 || spacePressed || toolMode === 'pan') {
        event.preventDefault();
        event.stopPropagation();
        startPan(event);
        return;
      }
      if (event.button !== 0) return;
      event.stopPropagation();

      if (toolMode === 'connect' && !readOnly) {
        const pt = clientToCanvas(event.clientX, event.clientY);
        const ports = getAllPorts(node).sort(
          (a, b) => Math.hypot(a.x - pt.x, a.y - pt.y) - Math.hypot(b.x - pt.x, b.y - pt.y)
        );
        startConnect(event, node, ports[0].side);
        return;
      }

      let nextNodeIds: string[];
      if (event.shiftKey) {
        if (selectedNodeSet.has(node.id)) {
          nextNodeIds = selection.nodeIds.filter(id => id !== node.id);
        } else {
          nextNodeIds = [...selection.nodeIds, node.id];
        }
        onSelectionChange({ nodeIds: nextNodeIds, edgeIds: selection.edgeIds });
      } else if (selectedNodeSet.has(node.id)) {
        nextNodeIds = selection.nodeIds;
      } else {
        nextNodeIds = [node.id];
        onSelectionChange({ nodeIds: nextNodeIds, edgeIds: [] });
      }

      if (readOnly || nextNodeIds.length === 0 || !nextNodeIds.includes(node.id)) return;

      const movingIds = collectDescendantNodeIds(pageRef.current.nodes, nextNodeIds);
      const origins = new Map<string, DiagramPoint>();
      for (const n of pageRef.current.nodes) {
        if (movingIds.has(n.id)) {
          origins.set(n.id, { x: n.x, y: n.y });
        }
      }

      captureSvgPointer(event.pointerId);
      gestureRef.current = {
        kind: 'move',
        pointerId: event.pointerId,
        startCanvas: clientToCanvas(event.clientX, event.clientY),
        beforePage: pageRef.current,
        movingIds,
        origins,
        moved: false,
      };
    };

    const handleEdgePointerDown = (event: ReactPointerEvent<SVGGElement>, edge: DiagramEdge) => {
      containerRef.current?.focus({ preventScroll: true });
      if (inlineEdit) commitInlineEdit();
      if (event.button === 1 || spacePressed || toolMode === 'pan') {
        event.preventDefault();
        event.stopPropagation();
        startPan(event);
        return;
      }
      if (event.button !== 0) return;
      event.stopPropagation();

      if (event.shiftKey) {
        const exists = selectedEdgeSet.has(edge.id);
        onSelectionChange({
          nodeIds: selection.nodeIds,
          edgeIds: exists
            ? selection.edgeIds.filter(id => id !== edge.id)
            : [...selection.edgeIds, edge.id],
        });
      } else {
        onSelectionChange({ nodeIds: [], edgeIds: [edge.id] });
      }
    };

    const handleResizePointerDown = (
      event: ReactPointerEvent<SVGRectElement>,
      node: DiagramNode,
      handle: ResizeHandleId
    ) => {
      containerRef.current?.focus({ preventScroll: true });
      if (readOnly || event.button !== 0) return;
      event.stopPropagation();
      captureSvgPointer(event.pointerId);
      gestureRef.current = {
        kind: 'resize',
        pointerId: event.pointerId,
        nodeId: node.id,
        handle,
        startCanvas: clientToCanvas(event.clientX, event.clientY),
        beforePage: pageRef.current,
        origin: { x: node.x, y: node.y, width: node.width, height: node.height },
        moved: false,
      };
    };

    const handleSvgPointerMove = (event: ReactPointerEvent<SVGSVGElement>) => {
      const gesture = gestureRef.current;
      if (!gesture || gesture.pointerId !== event.pointerId) return;

      if (gesture.kind === 'pan') {
        const dx = event.clientX - gesture.startClient.x;
        const dy = event.clientY - gesture.startClient.y;
        onViewportChange({
          ...gesture.startViewport,
          x: Math.round(gesture.startViewport.x + dx),
          y: Math.round(gesture.startViewport.y + dy),
        });
        return;
      }

      const pt = clientToCanvas(event.clientX, event.clientY);
      const snapEnabled = !event.altKey;

      if (gesture.kind === 'move') {
        const rawDx = pt.x - gesture.startCanvas.x;
        const rawDy = pt.y - gesture.startCanvas.y;
        if (!gesture.moved && Math.hypot(rawDx, rawDy) < 2) return;
        gesture.moved = true;

        const dx = snapEnabled ? snapToGrid(rawDx) : Math.round(rawDx);
        const dy = snapEnabled ? snapToGrid(rawDy) : Math.round(rawDy);

        const nextPage: DiagramPage = {
          ...gesture.beforePage,
          nodes: gesture.beforePage.nodes.map(n => {
            const orig = gesture.origins.get(n.id);
            if (!orig) return n;
            return {
              ...n,
              x: snapEnabled ? snapToGrid(orig.x + dx) : orig.x + dx,
              y: snapEnabled ? snapToGrid(orig.y + dy) : orig.y + dy,
            };
          }),
          dirty: true,
        };
        onPreviewPage(nextPage);
        return;
      }

      if (gesture.kind === 'resize') {
        const rawDx = pt.x - gesture.startCanvas.x;
        const rawDy = pt.y - gesture.startCanvas.y;
        if (!gesture.moved && Math.hypot(rawDx, rawDy) < 2) return;
        gesture.moved = true;

        const { origin, handle } = gesture;
        let left = origin.x;
        let top = origin.y;
        let right = origin.x + origin.width;
        let bottom = origin.y + origin.height;

        if (handle.includes('w')) {
          const nextLeft = snapToGrid(origin.x + rawDx, 10, snapEnabled);
          left = Math.min(nextLeft, right - MIN_NODE_WIDTH);
        }
        if (handle.includes('e')) {
          const nextRight = snapToGrid(origin.x + origin.width + rawDx, 10, snapEnabled);
          right = Math.max(nextRight, left + MIN_NODE_WIDTH);
        }
        if (handle.includes('n')) {
          const nextTop = snapToGrid(origin.y + rawDy, 10, snapEnabled);
          top = Math.min(nextTop, bottom - MIN_NODE_HEIGHT);
        }
        if (handle.includes('s')) {
          const nextBottom = snapToGrid(origin.y + origin.height + rawDy, 10, snapEnabled);
          bottom = Math.max(nextBottom, top + MIN_NODE_HEIGHT);
        }

        const nextPage: DiagramPage = {
          ...gesture.beforePage,
          nodes: gesture.beforePage.nodes.map(n =>
            n.id === gesture.nodeId
              ? { ...n, x: left, y: top, width: right - left, height: bottom - top }
              : n
          ),
          dirty: true,
        };
        onPreviewPage(nextPage);
        return;
      }

      if (gesture.kind === 'marquee') {
        gesture.currentCanvas = pt;
        const x = Math.min(gesture.startCanvas.x, pt.x);
        const y = Math.min(gesture.startCanvas.y, pt.y);
        const width = Math.abs(pt.x - gesture.startCanvas.x);
        const height = Math.abs(pt.y - gesture.startCanvas.y);
        setMarqueeBox({ x, y, width, height });

        const hitNodes = pageRef.current.nodes
          .filter(
            n =>
              n.x + n.width >= x &&
              n.x <= x + width &&
              n.y + n.height >= y &&
              n.y <= y + height
          )
          .map(n => n.id);
        const hitNodeSet = new Set(hitNodes);
        const hitEdges = pageRef.current.edges
          .filter(e => e.source && e.target && hitNodeSet.has(e.source) && hitNodeSet.has(e.target))
          .map(e => e.id);

        if (gesture.additive) {
          onSelectionChange({
            nodeIds: Array.from(new Set([...gesture.baseSelection.nodeIds, ...hitNodes])),
            edgeIds: Array.from(new Set([...gesture.baseSelection.edgeIds, ...hitEdges])),
          });
        } else {
          onSelectionChange({ nodeIds: hitNodes, edgeIds: hitEdges });
        }
        return;
      }

      if (gesture.kind === 'connect') {
        const snap = findNearestPort(pageRef.current.nodes, pt, 34, gesture.sourceNodeId);
        gesture.currentPoint = snap ? snap.point : pt;
        gesture.snapTarget = snap
          ? { nodeId: snap.node.id, side: snap.side, point: snap.point }
          : null;
        setConnectPreview({
          from: gesture.startPoint,
          to: gesture.currentPoint,
          snapTarget: gesture.snapTarget,
        });
      }
    };

    const finishGesture = (event: ReactPointerEvent<SVGSVGElement>) => {
      const gesture = gestureRef.current;
      if (!gesture || gesture.pointerId !== event.pointerId) return;
      gestureRef.current = null;
      releaseSvgPointer(event.pointerId);

      if (gesture.kind === 'pan') {
        setIsPanning(false);
        return;
      }

      if (gesture.kind === 'move' || gesture.kind === 'resize') {
        if (gesture.moved) {
          onCommitPage(gesture.beforePage, pageRef.current);
        }
        return;
      }

      if (gesture.kind === 'marquee') {
        setMarqueeBox(null);
        return;
      }

      if (gesture.kind === 'connect') {
        setConnectPreview(null);
        if (gesture.snapTarget && !readOnly) {
          const newEdge: DiagramEdge = {
            id: createCellId('e'),
            label: '',
            source: gesture.sourceNodeId,
            target: gesture.snapTarget.nodeId,
            parent: '1',
            routing: 'orthogonal',
            startArrow: 'none',
            endArrow: 'classic',
            sourcePort: gesture.sourcePort,
            targetPort: gesture.snapTarget.side,
            waypoints: [],
            strokeColor: '#64748b',
            strokeWidth: 1.5,
            dashed: false,
            fontSize: 12,
            extraStyle: {},
          };
          onMutatePage(curr => ({
            ...curr,
            edges: [...curr.edges, newEdge],
            dirty: true,
          }));
          onSelectionChange({ nodeIds: [], edgeIds: [newEdge.id] });
        }
      }
    };

    // Prepare layered node lists and routed edges + unique arrow markers
    const containerNodes = useMemo(
      () => page.nodes.filter(n => isContainerShape(n.shape)),
      [page.nodes]
    );
    const regularNodes = useMemo(
      () => page.nodes.filter(n => !isContainerShape(n.shape)),
      [page.nodes]
    );

    const { routedEdges, markerDefs } = useMemo(() => {
      const markers = new Map<string, { kind: ArrowKind; position: 'start' | 'end'; color: string }>();
      const list = page.edges
        .map(edge => {
          const route = computeEdgeRoute(edge, nodeMap);
          if (!route) return null;
          const colors = resolveEdgeColors(edge, theme);
          const isSelected = selectedEdgeSet.has(edge.id);
          const stroke = isSelected ? (theme === 'dark' ? '#60a5fa' : '#3b82f6') : colors.stroke;

          if (edge.startArrow !== 'none') {
            const id = markerIdFor(uid, edge.startArrow, 'start', stroke);
            if (!markers.has(id)) {
              markers.set(id, { kind: edge.startArrow, position: 'start', color: stroke });
            }
          }
          if (edge.endArrow !== 'none') {
            const id = markerIdFor(uid, edge.endArrow, 'end', stroke);
            if (!markers.has(id)) {
              markers.set(id, { kind: edge.endArrow, position: 'end', color: stroke });
            }
          }
          return { edge, route, colors, stroke, isSelected };
        })
        .filter((item): item is NonNullable<typeof item> => item !== null);
      return { routedEdges: list, markerDefs: Array.from(markers.entries()) };
    }, [nodeMap, page.edges, selectedEdgeSet, theme, uid]);

    const singleSelectedNode =
      selection.nodeIds.length === 1 && selection.edgeIds.length === 0
        ? nodeMap.get(selection.nodeIds[0]) ?? null
        : null;

    const gridStep = Math.max(8, 20 * viewport.scale);
    const gridOffsetX = ((viewport.x % gridStep) + gridStep) % gridStep;
    const gridOffsetY = ((viewport.y % gridStep) + gridStep) % gridStep;
    const dotRadius = clamp(1.05 * Math.sqrt(viewport.scale), 0.65, 1.5);
    const gridPatternId = `${uid}-dot-grid`;

    const renderNodeGroup = (node: DiagramNode) => {
      const colors = resolveNodeColors(node, theme);
      const spec = buildShapeGeometry(node.shape, node.width, node.height, node.swimlaneStartSize);
      const isSelected = selectedNodeSet.has(node.id);
      const isHovered = hoveredNodeId === node.id;
      const isAdded = agentHighlight.addedIds.has(node.id);
      const isUpdated = agentHighlight.updatedIds.has(node.id);
      const isEditingThis = inlineEdit?.targetKind === 'node' && inlineEdit.id === node.id;
      const sw = node.strokeWidth ?? 1.5;
      const dash = node.dashed ? '6 4' : undefined;
      const opacity = node.opacity !== undefined && node.opacity < 100 ? node.opacity / 100 : undefined;

      const box = getNodeLabelBox(node);
      const fontSize = node.fontSize ?? 13;
      const fontWeight =
        (node.fontStyle ?? 0) & 1 || node.shape === 'swimlane' || node.shape === 'container'
          ? 600
          : 500;
      const fontStyle = (node.fontStyle ?? 0) & 2 ? 'italic' : 'normal';
      const lines = isEditingThis ? [] : wrapLabelLines(node.label, box.width, fontSize);
      const lineHeight = Math.round(fontSize * 1.35);
      const totalTextH = lines.length * lineHeight;
      const startY =
        box.valign === 'top' || box.valign === 'bottom'
          ? box.y + fontSize
          : box.y + (box.height - totalTextH) / 2 + fontSize * 0.85;
      const align = node.align ?? (node.shape === 'container' ? 'left' : 'center');
      const anchor = align === 'left' ? 'start' : align === 'right' ? 'end' : 'middle';
      const textX =
        align === 'left'
          ? box.x + 2
          : align === 'right'
            ? box.x + box.width - 2
            : box.x + box.width / 2;

      const groupClasses = [
        'ds-node',
        isSelected ? 'ds-node-selected' : '',
        isAdded ? 'ds-cell-agent-added' : '',
        !isAdded && isUpdated ? 'ds-cell-agent-updated' : '',
      ]
        .filter(Boolean)
        .join(' ');

      const showPorts =
        !readOnly &&
        (isHovered || isSelected || toolMode === 'connect' || connectPreview !== null);

      return (
        <g
          key={node.id}
          className={groupClasses}
          transform={`translate(${node.x} ${node.y})`}
          opacity={opacity}
          onPointerDown={e => handleNodePointerDown(e, node)}
          onDoubleClick={e => {
            e.stopPropagation();
            startNodeInlineEdit(node);
          }}
          onPointerEnter={() => setHoveredNodeId(node.id)}
          onPointerLeave={() => setHoveredNodeId(curr => (curr === node.id ? null : curr))}
          data-node-id={node.id}
        >
          {/* Invisible hit target for shapes like UML Actor so dragging anywhere in box works cleanly */}
          {node.shape === 'actor' && (
            <rect
              x={0}
              y={0}
              width={node.width}
              height={node.height}
              fill="transparent"
              stroke="none"
            />
          )}

          {spec.kind === 'rect' && (
            <rect
              className="ds-node-shape"
              x={0}
              y={0}
              width={node.width}
              height={node.height}
              rx={spec.rx ?? 0}
              ry={spec.rx ?? 0}
              fill={colors.fill}
              stroke={colors.stroke}
              strokeWidth={sw}
              strokeDasharray={dash}
            />
          )}

          {spec.kind === 'ellipse' && (
            <ellipse
              className="ds-node-shape"
              cx={node.width / 2}
              cy={node.height / 2}
              rx={node.width / 2}
              ry={node.height / 2}
              fill={colors.fill}
              stroke={colors.stroke}
              strokeWidth={sw}
              strokeDasharray={dash}
            />
          )}

          {spec.kind === 'cylinder' && spec.cylinder && (
            <>
              <path
                className="ds-node-shape"
                d={spec.cylinder.bodyD}
                fill={colors.fill}
                stroke={colors.stroke}
                strokeWidth={sw}
                strokeDasharray={dash}
              />
              <ellipse
                cx={spec.cylinder.topCx}
                cy={spec.cylinder.topCy}
                rx={spec.cylinder.topRx}
                ry={spec.cylinder.topRy}
                fill={colors.headerFill}
                stroke={colors.stroke}
                strokeWidth={sw}
                strokeDasharray={dash}
              />
            </>
          )}

          {spec.kind === 'actor' && spec.actor && (
            <>
              <circle
                cx={spec.actor.headCx}
                cy={spec.actor.headCy}
                r={spec.actor.headR}
                fill={colors.fill}
                stroke={colors.stroke}
                strokeWidth={sw}
              />
              <path
                d={spec.actor.bodyD}
                fill="none"
                stroke={colors.stroke}
                strokeWidth={sw}
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeDasharray={dash}
              />
            </>
          )}

          {spec.kind === 'swimlane' && spec.swimlane && (
            <>
              <rect
                className="ds-node-shape"
                x={0}
                y={0}
                width={node.width}
                height={node.height}
                rx={spec.rx ?? 6}
                ry={spec.rx ?? 6}
                fill={colors.fill}
                stroke={colors.stroke}
                strokeWidth={sw}
                strokeDasharray={dash}
              />
              <path d={spec.swimlane.headerPathD} fill={colors.headerFill} stroke="none" />
              <path
                d={spec.swimlane.dividerD}
                fill="none"
                stroke={colors.stroke}
                strokeWidth={sw}
              />
            </>
          )}

          {spec.kind === 'note' && spec.d && (
            <>
              <path
                className="ds-node-shape"
                d={spec.d}
                fill={colors.fill}
                stroke={colors.stroke}
                strokeWidth={sw}
                strokeLinejoin="round"
                strokeDasharray={dash}
              />
              {(spec.secondaryPaths ?? []).map((sec, i) => (
                <path
                  key={i}
                  d={sec.d}
                  fill={colors.headerFill}
                  stroke={colors.stroke}
                  strokeWidth={sw}
                  strokeLinejoin="round"
                />
              ))}
            </>
          )}

          {spec.kind === 'path' && spec.d && (
            <path
              className="ds-node-shape"
              d={spec.d}
              fill={colors.fill}
              stroke={colors.stroke}
              strokeWidth={sw}
              strokeLinejoin="round"
              strokeDasharray={dash}
            />
          )}

          {/* Selection halo */}
          {isSelected && (
            <rect
              className="ds-selection-ring"
              x={-3}
              y={-3}
              width={node.width + 6}
              height={node.height + 6}
              rx={node.shape === 'ellipse' ? 12 : 6}
              fill="none"
            />
          )}

          {/* Safe multiline label via <text><tspan> */}
          {lines.length > 0 && (
            <text
              className="ds-node-label"
              x={textX}
              y={startY}
              fill={colors.font}
              fontSize={fontSize}
              fontWeight={fontWeight}
              fontStyle={fontStyle}
              textAnchor={anchor}
            >
              {lines.map((line, idx) => (
                <tspan key={idx} x={textX} dy={idx === 0 ? 0 : lineHeight}>
                  {line || ' '}
                </tspan>
              ))}
            </text>
          )}

          {/* 4 cardinal connection ports */}
          {showPorts &&
            getAllPorts(node).map(port => {
              const localX = port.x - node.x;
              const localY = port.y - node.y;
              const isSnapTarget =
                connectPreview?.snapTarget?.nodeId === node.id &&
                connectPreview.snapTarget.side === port.side;
              return (
                <g
                  key={port.side}
                  className={isSnapTarget ? 'ds-port ds-port-snap' : 'ds-port'}
                  onPointerDown={e => startConnect(e, node, port.side)}
                  data-port={port.side}
                >
                  <circle cx={localX} cy={localY} r={9} className="ds-port-hit" />
                  <circle cx={localX} cy={localY} r={isSnapTarget ? 5.5 : 4} className="ds-port-dot" />
                </g>
              );
            })}
        </g>
      );
    };

    const handleInlineKeyDown = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
      event.stopPropagation();
      if (event.nativeEvent.isComposing || composingRef.current) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        setInlineEdit(null);
        containerRef.current?.focus({ preventScroll: true });
      } else if (event.key === 'Enter' && !event.shiftKey) {
        event.preventDefault();
        commitInlineEdit();
        containerRef.current?.focus({ preventScroll: true });
      }
    };

    const handleContainerKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!visible || event.nativeEvent.isComposing || composingRef.current) return;
      if (event.key !== 'Escape') return;
      const hasActiveAction =
        inlineEdit !== null ||
        gestureRef.current !== null ||
        marqueeBox !== null ||
        connectPreview !== null ||
        selectionRef.current.nodeIds.length > 0 ||
        selectionRef.current.edgeIds.length > 0;
      if (!hasActiveAction) return;

      event.preventDefault();
      event.stopPropagation();
      setInlineEdit(null);
      setConnectPreview(null);
      setMarqueeBox(null);
      if (gestureRef.current) {
        const activeGesture = gestureRef.current;
        gestureRef.current = null;
        releaseSvgPointer(activeGesture.pointerId);
        if (activeGesture.kind === 'move' || activeGesture.kind === 'resize') {
          onPreviewPage(activeGesture.beforePage);
        } else if (activeGesture.kind === 'pan') {
          setIsPanning(false);
        }
      }
      if (selectionRef.current.nodeIds.length > 0 || selectionRef.current.edgeIds.length > 0) {
        onSelectionChange({ nodeIds: [], edgeIds: [] });
      }
    };

    const handleContainerPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
      if (isTypingTarget(event.target)) return;
      containerRef.current?.focus({ preventScroll: true });
    };

    return (
      <div
        ref={containerRef}
        className="ds-canvas-wrap"
        tabIndex={0}
        role="region"
        aria-label={`图表画布：${page.name}`}
        data-shortcut-scope="canvas"
        data-mode={toolMode}
        data-space-pan={spacePressed ? 'true' : undefined}
        data-panning={isPanning ? 'true' : undefined}
        data-readonly={readOnly ? 'true' : undefined}
        onKeyDown={handleContainerKeyDown}
        onPointerDown={handleContainerPointerDown}
      >
        <svg
          ref={svgRef}
          className="ds-svg"
          width="100%"
          height="100%"
          onPointerDown={handleCanvasPointerDown}
          onPointerMove={handleSvgPointerMove}
          onPointerUp={finishGesture}
          onPointerCancel={finishGesture}
        >
          <defs>
            <pattern
              id={gridPatternId}
              width={gridStep}
              height={gridStep}
              patternUnits="userSpaceOnUse"
              x={gridOffsetX}
              y={gridOffsetY}
            >
              <circle
                cx={gridStep / 2}
                cy={gridStep / 2}
                r={dotRadius}
                className="ds-grid-dot"
              />
            </pattern>
            {markerDefs.map(([id, spec]) =>
              renderArrowMarker(id, spec.kind, spec.position, spec.color)
            )}
          </defs>

          {/* Infinite dot-grid background */}
          <rect x={0} y={0} width="100%" height="100%" fill={`url(#${gridPatternId})`} />

          {/* Main transformed scene viewport */}
          <g transform={`translate(${viewport.x} ${viewport.y}) scale(${viewport.scale})`}>
            {/* Layer 1: Containers & Swimlanes */}
            {containerNodes.map(renderNodeGroup)}

            {/* Layer 2: Edge paths */}
            {routedEdges.map(({ edge, route, stroke, isSelected }) => {
              const isAdded = agentHighlight.addedIds.has(edge.id);
              const isUpdated = agentHighlight.updatedIds.has(edge.id);
              const sw = edge.strokeWidth ?? 1.5;
              const dash = edge.dashed ? '6 4' : undefined;
              const startMarker =
                edge.startArrow !== 'none'
                  ? `url(#${markerIdFor(uid, edge.startArrow, 'start', stroke)})`
                  : undefined;
              const endMarker =
                edge.endArrow !== 'none'
                  ? `url(#${markerIdFor(uid, edge.endArrow, 'end', stroke)})`
                  : undefined;

              const edgeClasses = [
                'ds-edge',
                isSelected ? 'ds-edge-selected' : '',
                isAdded ? 'ds-cell-agent-added' : '',
                !isAdded && isUpdated ? 'ds-cell-agent-updated' : '',
              ]
                .filter(Boolean)
                .join(' ');

              return (
                <g
                  key={edge.id}
                  className={edgeClasses}
                  onPointerDown={e => handleEdgePointerDown(e, edge)}
                  onDoubleClick={e => {
                    e.stopPropagation();
                    startEdgeInlineEdit(edge, route.labelPoint);
                  }}
                  data-edge-id={edge.id}
                >
                  {/* Generous invisible hit area for effortless edge selection */}
                  <path d={route.pathD} fill="none" stroke="transparent" strokeWidth={14} />

                  {isSelected && (
                    <path
                      className="ds-edge-halo"
                      d={route.pathD}
                      fill="none"
                      strokeWidth={sw + 5}
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  )}

                  <path
                    className="ds-edge-path"
                    d={route.pathD}
                    fill="none"
                    stroke={stroke}
                    strokeWidth={sw}
                    strokeDasharray={dash}
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    markerStart={startMarker}
                    markerEnd={endMarker}
                  />
                </g>
              );
            })}

            {/* Layer 3: Regular Nodes */}
            {regularNodes.map(renderNodeGroup)}

            {/* Layer 3.5: Edge Labels rendered above nodes so pills never clip under adjacent boxes */}
            {routedEdges.map(({ edge, route, colors, stroke, isSelected }) => {
              const isEditingThis = inlineEdit?.targetKind === 'edge' && inlineEdit.id === edge.id;
              const labelLines =
                !isEditingThis && edge.label.trim()
                  ? edge.label.replace(/\r\n?/g, '\n').split('\n')
                  : [];
              if (labelLines.length === 0) return null;
              const fontSize = edge.fontSize ?? 12;
              const lineHeight = Math.round(fontSize * 1.35);
              const maxLineW = Math.max(...labelLines.map(l => estimateTextWidth(l, fontSize)), 24);
              const pillW = Math.ceil(maxLineW + 18);
              const pillH = Math.ceil(labelLines.length * lineHeight + 8);
              return (
                <g
                  key={`${edge.id}-label`}
                  className="ds-edge-label-group"
                  onPointerDown={e => handleEdgePointerDown(e, edge)}
                  onDoubleClick={e => {
                    e.stopPropagation();
                    startEdgeInlineEdit(edge, route.labelPoint);
                  }}
                >
                  <rect
                    x={route.labelPoint.x - pillW / 2}
                    y={route.labelPoint.y - pillH / 2}
                    width={pillW}
                    height={pillH}
                    rx={6}
                    ry={6}
                    fill={colors.labelBg}
                    stroke={isSelected ? stroke : colors.labelBorder}
                    strokeWidth={1}
                  />
                  <text
                    x={route.labelPoint.x}
                    y={
                      route.labelPoint.y -
                      ((labelLines.length - 1) * lineHeight) / 2 +
                      fontSize * 0.35
                    }
                    fill={colors.font}
                    fontSize={fontSize}
                    fontWeight={500}
                    textAnchor="middle"
                  >
                    {labelLines.map((line, idx) => (
                      <tspan key={idx} x={route.labelPoint.x} dy={idx === 0 ? 0 : lineHeight}>
                        {line || ' '}
                      </tspan>
                    ))}
                  </text>
                </g>
              );
            })}

            {/* Layer 4: 8 Resize Handles on single selected node */}
            {!readOnly && singleSelectedNode && (
              <g className="ds-resize-group">
                {RESIZE_HANDLES.map(handle => {
                  const pos = getResizeHandlePosition(singleSelectedNode, handle);
                  return (
                    <rect
                      key={handle}
                      className={`ds-resize-handle ds-resize-${handle}`}
                      x={pos.x - 4.5}
                      y={pos.y - 4.5}
                      width={9}
                      height={9}
                      rx={2}
                      onPointerDown={e => handleResizePointerDown(e, singleSelectedNode, handle)}
                      data-resize-handle={handle}
                    />
                  );
                })}
              </g>
            )}

            {/* Layer 5: Live Drag-to-Connect Preview */}
            {connectPreview && (
              <g className="ds-connect-preview">
                <path
                  d={`M ${connectPreview.from.x} ${connectPreview.from.y} L ${connectPreview.to.x} ${connectPreview.to.y}`}
                  fill="none"
                  strokeDasharray="6 4"
                  strokeWidth={2}
                />
                <circle cx={connectPreview.to.x} cy={connectPreview.to.y} r={4.5} />
              </g>
            )}

            {/* Layer 6: Marquee Selection Box */}
            {marqueeBox && (
              <rect
                className="ds-marquee"
                x={marqueeBox.x}
                y={marqueeBox.y}
                width={marqueeBox.width}
                height={marqueeBox.height}
                rx={3}
              />
            )}

            {/* Layer 7: Transient Inline Text Editor (<foreignObject> strictly styled via CSS) */}
            {inlineEdit && (
              <foreignObject
                x={inlineEdit.x}
                y={inlineEdit.y}
                width={inlineEdit.width}
                height={inlineEdit.height}
                className="ds-inline-fo"
              >
                <textarea
                  ref={inlineTextareaRef}
                  className="ds-inline-input"
                  value={inlineEdit.value}
                  aria-label="编辑标签文字"
                  onChange={e =>
                    setInlineEdit(prev => (prev ? { ...prev, value: e.target.value } : null))
                  }
                  onCompositionStart={() => {
                    composingRef.current = true;
                  }}
                  onCompositionEnd={() => {
                    composingRef.current = false;
                  }}
                  onKeyDown={handleInlineKeyDown}
                  onBlur={commitInlineEdit}
                  onPointerDown={e => e.stopPropagation()}
                />
              </foreignObject>
            )}
          </g>
        </svg>
      </div>
    );
  }
);
