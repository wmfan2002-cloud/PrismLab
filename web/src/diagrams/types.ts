import type { FeedSource } from '../chat/feed/feedApi';

export type ShapeKind =
  | 'rectangle'
  | 'rounded'
  | 'ellipse'
  | 'diamond'
  | 'cylinder'
  | 'actor'
  | 'cloud'
  | 'container'
  | 'swimlane'
  | 'note';

export type RoutingKind = 'orthogonal' | 'curved' | 'straight';

export type ArrowKind = 'none' | 'classic' | 'open' | 'block' | 'diamond' | 'oval';

export type PortSide = 'N' | 'S' | 'E' | 'W';

export type ToolMode = 'select' | 'pan' | 'connect';

export type ThemeMode = 'light' | 'dark';

export type DiagramTemplateId = 'blank' | 'architecture' | 'flowchart' | 'experiment';

export type DiagramSyncStatus =
  | 'idle'
  | 'loading'
  | 'synced'
  | 'dirty'
  | 'saving'
  | 'agent-updated'
  | 'conflict'
  | 'error';

export type AlignMode = 'left' | 'center' | 'right' | 'top' | 'middle' | 'bottom';

export type DistributeAxis = 'horizontal' | 'vertical';

export type LayoutDirection = 'LR' | 'TB';

export interface DiagramPoint {
  x: number;
  y: number;
}

export interface DiagramBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ViewportState {
  x: number;
  y: number;
  scale: number;
}

export interface DiagramNode {
  id: string;
  label: string;
  shape: ShapeKind;
  /** Absolute canvas X coordinate. Converted to parent-relative on XML serialization. */
  x: number;
  /** Absolute canvas Y coordinate. Converted to parent-relative on XML serialization. */
  y: number;
  width: number;
  height: number;
  /** Parent cell id; defaults to '1' (the standard mxGraph layer root). */
  parent: string;
  fillColor?: string;
  strokeColor?: string;
  fontColor?: string;
  strokeWidth?: number;
  dashed?: boolean;
  fontSize?: number;
  /** Bitmask matching mxGraph: 1=bold, 2=italic, 4=underline. */
  fontStyle?: number;
  align?: 'left' | 'center' | 'right';
  /** Opacity 0..100. */
  opacity?: number;
  /** Header bar height for swimlane shapes (defaults to 30). */
  swimlaneStartSize?: number;
  /** Preserves unrecognized mxGraph style tokens losslessly. */
  extraStyle: Record<string, string | true>;
  /** Preserves custom attributes when originally wrapped in <object> or <UserObject>. */
  rawObjectAttrs?: Record<string, string>;
  rawObjectTag?: 'object' | 'UserObject';
}

export interface DiagramEdge {
  id: string;
  label: string;
  source?: string;
  target?: string;
  parent: string;
  routing: RoutingKind;
  startArrow: ArrowKind;
  endArrow: ArrowKind;
  sourcePort?: PortSide;
  targetPort?: PortSide;
  /** Intermediate control points in absolute canvas coordinates. */
  waypoints: DiagramPoint[];
  /** Floating source endpoint when source node id is unset. */
  sourcePoint?: DiagramPoint;
  /** Floating target endpoint when target node id is unset. */
  targetPoint?: DiagramPoint;
  strokeColor?: string;
  fontColor?: string;
  strokeWidth?: number;
  dashed?: boolean;
  fontSize?: number;
  extraStyle: Record<string, string | true>;
  rawObjectAttrs?: Record<string, string>;
  rawObjectTag?: 'object' | 'UserObject';
}

export interface DiagramPage {
  id: string;
  name: string;
  nodes: DiagramNode[];
  edges: DiagramEdge[];
  /** Extra layer or metadata cells beyond id='0' and id='1', stored as raw XML for lossless round-trip. */
  preservedCellsXml?: string[];
  /** Attributes from <mxGraphModel ...> (grid, gridSize, pageWidth, pageHeight, etc.). */
  modelAttrs: Record<string, string>;
  /** Untouched pages keep original <diagram> XML when available for lossless preservation. */
  dirty?: boolean;
  rawDiagramXml?: string;
}

export interface DiagramDocument {
  host: string;
  modified?: string;
  version?: string;
  pages: DiagramPage[];
  activePageId: string;
  /** Preserved top-level attributes on <mxfile>. */
  mxfileAttrs: Record<string, string>;
}

export interface DiagramPageSummary {
  id: string;
  name: string;
  nodeCount: number;
  edgeCount: number;
}

export interface DiagramSummary {
  path: string;
  name: string;
  sizeBytes?: number;
  modifiedAtMs?: number;
  etag?: string;
  pageCount?: number;
  nodeCount?: number;
  edgeCount?: number;
  pages?: DiagramPageSummary[];
}

export interface DiagramReadResult {
  path: string;
  xml: string;
  etag: string;
  modifiedAtMs?: number;
  byteLength?: number;
}

export interface DiagramWriteResult {
  path: string;
  etag: string;
  modifiedAtMs?: number;
  byteLength?: number;
}

export interface DiagramConflictInfo {
  remoteEtag?: string;
  remoteXml?: string;
  message: string;
}

/**
 * Injected API adapter for reading, saving, listing, and subscribing to workspace `.drawio` files.
 * Decouples DiagramStudio from concrete ApiClient transport wiring.
 */
export interface DiagramSyncClient {
  listDiagrams?(projectId: string, signal?: AbortSignal): Promise<DiagramSummary[]>;
  readDiagram(
    projectId: string,
    path: string,
    signal?: AbortSignal,
    ifNoneMatch?: string | null
  ): Promise<DiagramReadResult | null>;
  writeDiagram(
    projectId: string,
    path: string,
    xml: string,
    options?: {
      expectedEtag?: string;
      force?: boolean;
      mustNotExist?: boolean;
      must_not_exist?: boolean;
      signal?: AbortSignal;
    }
  ): Promise<DiagramWriteResult>;
  createDiagram?(
    projectId: string,
    path: string,
    xml: string,
    signal?: AbortSignal
  ): Promise<DiagramWriteResult>;
  deleteDiagram?(
    projectId: string,
    path: string,
    expectedEtag?: string | null
  ): Promise<void>;
  renameDiagram?(
    projectId: string,
    path: string,
    newPath: string,
    expectedEtag?: string | null
  ): Promise<DiagramSummary | { path: string; etag?: string }>;
  registerAsMaterial?(
    projectId: string,
    path: string,
    options?: { title?: string; summary?: string }
  ): Promise<{ materialId?: string; message?: string }>;
  /** Optional PrismLab FeedSource for live push invalidation when an Agent edits a diagram. */
  feedSource?: FeedSource;
}

export interface DiagramStudioProps {
  projectId: string;
  path: string;
  client?: DiagramSyncClient;
  /** Optional raw `.drawio` XML for read-only snapshots (e.g. MaterialPreview) or offline usage. */
  initialXml?: string;
  readOnly?: boolean;
  /** Whether the Studio surface is currently visible (defaults to `true`). Suppresses global shortcuts when hidden. */
  visible?: boolean;
  /** Hints whether the host has expanded the Studio to full width. */
  expanded?: boolean;
  /** Incrementing trigger that reloads the active diagram cleanly from the server without remounting Studio. */
  reloadTrigger?: number;
  /** Optional ref populated with a flush callback so host navigation can await pending autosaves. */
  onFlushRef?: { current: (() => Promise<void>) | null };
  onToggleExpand?: () => void;
  onCiteSelection?: (payload: DiagramReferencePayload) => void;
  onRegisterMaterial?: (path: string) => Promise<void> | void;
  onClose?: () => void;
  className?: string;
}

export interface SelectionState {
  nodeIds: string[];
  edgeIds: string[];
}

export interface AgentHighlightState {
  addedIds: Set<string>;
  updatedIds: Set<string>;
}

export interface DiagramReferencePayload {
  path: string;
  pageId: string;
  pageName: string;
  nodes: Array<{ id: string; label: string; shape: ShapeKind }>;
  edges: Array<{ id: string; label: string; source?: string; target?: string }>;
  citationText: string;
}

export interface ColorSwatch {
  id: string;
  label: string;
  fill: string;
  stroke: string;
  font: string;
}

export const EMPTY_SELECTION: SelectionState = {
  nodeIds: [],
  edgeIds: [],
};

export const EMPTY_AGENT_HIGHLIGHT: AgentHighlightState = {
  addedIds: new Set<string>(),
  updatedIds: new Set<string>(),
};

export const SHAPE_LABELS: Record<ShapeKind, string> = {
  rectangle: '矩形',
  rounded: '圆角矩形',
  ellipse: '椭圆',
  diamond: '菱形判定',
  cylinder: '数据库 / 存储',
  actor: '角色 / 用户',
  cloud: '云服务',
  container: '分组容器',
  swimlane: '泳道',
  note: '注释卡片',
};

export const ROUTING_LABELS: Record<RoutingKind, string> = {
  orthogonal: '正交折线',
  curved: '平滑曲线',
  straight: '直线',
};

export const ARROW_LABELS: Record<ArrowKind, string> = {
  none: '无箭头',
  classic: '经典箭头',
  open: '开放箭头',
  block: '实心三角',
  diamond: '菱形',
  oval: '圆点',
};

export const DIAGRAM_COLOR_PRESETS: readonly ColorSwatch[] = [
  { id: 'slate', label: '中性灰蓝', fill: '#f8fafc', stroke: '#64748b', font: '#1e293b' },
  { id: 'blue', label: '研究蓝', fill: '#eff6ff', stroke: '#3b82f6', font: '#1e3a8a' },
  { id: 'emerald', label: '青绿', fill: '#ecfdf5', stroke: '#10b981', font: '#065f46' },
  { id: 'amber', label: '琥珀黄', fill: '#fffbeb', stroke: '#f59e0b', font: '#78350f' },
  { id: 'rose', label: '珊瑚红', fill: '#fef2f2', stroke: '#ef4444', font: '#7f1d1d' },
  { id: 'violet', label: '靛紫', fill: '#f5f3ff', stroke: '#8b5cf6', font: '#4c1d95' },
  { id: 'cyan', label: '天青', fill: '#ecfeff', stroke: '#06b6d4', font: '#155e75' },
  { id: 'paper', label: '纯白墨线', fill: '#ffffff', stroke: '#334155', font: '#0f172a' },
];
