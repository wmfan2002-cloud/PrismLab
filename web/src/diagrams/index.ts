// Built-in Draw.io (.drawio) Diagram Studio barrel exports.

export { DiagramStudio, type DiagramStudioProps } from './DiagramStudio';
export { DiagramListPanel, type DiagramListPanelProps } from './DiagramListPanel';
export { DiagramCanvas, type DiagramCanvasHandle, type DiagramCanvasProps } from './DiagramCanvas';
export { DiagramToolbar, type DiagramToolbarProps } from './DiagramToolbar';
export { DiagramInspector, type DiagramInspectorProps } from './DiagramInspector';
export {
  useDiagramSync,
  type UseDiagramSyncOptions,
  type UseDiagramSyncResult,
} from './useDiagramSync';

export {
  parseDrawioXml,
  serializeDrawioXml,
  decodeDiagramPayload,
  extractLabelText,
  parseStyleString,
  summarizeDocument,
  createCellId,
  createBlankDiagram,
  createArchitectureTemplate,
  createFlowchartTemplate,
  createExperimentPipelineTemplate,
  createDiagramFromTemplate,
} from './mxCodec';

export {
  GRID_SIZE,
  MIN_NODE_WIDTH,
  MIN_NODE_HEIGHT,
  snapToGrid,
  clamp,
  isContainerShape,
  normalizeHexColor,
  resolveNodeColors,
  resolveEdgeColors,
  getDefaultSizeForShape,
  buildShapeGeometry,
  getNodeLabelBox,
  estimateTextWidth,
  wrapLabelLines,
  getPortPoint,
  getPortNormal,
  getAllPorts,
  portSideToExitEntry,
  exitEntryToPortSide,
  chooseBestPorts,
  findNearestPort,
  computeEdgeRoute,
  getPageBounds,
  collectDescendantNodeIds,
  alignNodes,
  distributeNodes,
  autoLayout,
  type ResolvedNodeColors,
  type ResolvedEdgeColors,
  type NodeLabelBox,
  type EdgeRouteResult,
  type ShapeGeometrySpec,
} from './geometry';

export {
  MAX_HISTORY_ENTRIES,
  createHistory,
  pushHistory,
  replaceHistoryPresent,
  undoHistory,
  redoHistory,
  canUndo,
  canRedo,
  diffDiagramPages,
  type HistoryState,
  type PageDiffResult,
} from './history';

export {
  buildStandaloneSvg,
  exportDrawioFile,
  exportSvgFile,
  exportPngFile,
} from './export';

export {
  EMPTY_SELECTION,
  EMPTY_AGENT_HIGHLIGHT,
  SHAPE_LABELS,
  ROUTING_LABELS,
  ARROW_LABELS,
  DIAGRAM_COLOR_PRESETS,
  type ShapeKind,
  type RoutingKind,
  type ArrowKind,
  type PortSide,
  type ToolMode,
  type ThemeMode,
  type DiagramTemplateId,
  type DiagramSyncStatus,
  type AlignMode,
  type DistributeAxis,
  type LayoutDirection,
  type DiagramPoint,
  type DiagramBounds,
  type ViewportState,
  type DiagramNode,
  type DiagramEdge,
  type DiagramPage,
  type DiagramDocument,
  type DiagramPageSummary,
  type DiagramSummary,
  type DiagramReadResult,
  type DiagramWriteResult,
  type DiagramConflictInfo,
  type DiagramSyncClient,
  type SelectionState,
  type AgentHighlightState,
  type DiagramReferencePayload,
  type ColorSwatch,
} from './types';
