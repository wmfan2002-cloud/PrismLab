import { exitEntryToPortSide, portSideToExitEntry } from './geometry';
import type {
  ArrowKind,
  DiagramDocument,
  DiagramEdge,
  DiagramNode,
  DiagramPage,
  DiagramPageSummary,
  DiagramPoint,
  DiagramTemplateId,
  RoutingKind,
  ShapeKind,
} from './types';

const DEFAULT_MODEL_ATTRS: Record<string, string> = {
  dx: '1120',
  dy: '680',
  grid: '1',
  gridSize: '10',
  guides: '1',
  tooltips: '1',
  connect: '1',
  arrows: '1',
  fold: '1',
  page: '1',
  pageScale: '1',
  pageWidth: '1169',
  pageHeight: '827',
  math: '0',
  shadow: '0',
};

const STANDARD_NODE_STYLE_KEYS = new Set([
  'shape',
  'rounded',
  'ellipse',
  'rhombus',
  'swimlane',
  'container',
  'fillColor',
  'strokeColor',
  'fontColor',
  'strokeWidth',
  'dashed',
  'fontSize',
  'fontStyle',
  'align',
  'opacity',
  'startSize',
  'html',
  'whiteSpace',
]);

const STANDARD_EDGE_STYLE_KEYS = new Set([
  'edgeStyle',
  'curved',
  'orthogonal',
  'startArrow',
  'endArrow',
  'exitX',
  'exitY',
  'exitDx',
  'exitDy',
  'entryX',
  'entryY',
  'entryDx',
  'entryDy',
  'strokeColor',
  'fontColor',
  'strokeWidth',
  'dashed',
  'fontSize',
  'html',
  'rounded',
]);

let idCounter = 1;

export function createCellId(prefix = 'cell'): string {
  idCounter += 1;
  const rand = Math.random().toString(36).slice(2, 7);
  return `${prefix}-${Date.now().toString(36)}-${idCounter.toString(36)}-${rand}`;
}

export function escapeXmlAttr(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function decodeHtmlEntities(input: string): string {
  return input
    .replace(/&nbsp;/gi, ' ')
    .replace(/&quot;/gi, '"')
    .replace(/&#39;|&apos;/gi, "'")
    .replace(/&lt;/gi, '<')
    .replace(/&gt;/gi, '>')
    .replace(/&#x([0-9a-fA-F]+);/g, (_, hex: string) => {
      const code = Number.parseInt(hex, 16);
      return Number.isFinite(code) ? String.fromCodePoint(code) : '';
    })
    .replace(/&#([0-9]+);/g, (_, dec: string) => {
      const code = Number.parseInt(dec, 10);
      return Number.isFinite(code) ? String.fromCodePoint(code) : '';
    })
    .replace(/&amp;/gi, '&');
}

/**
 * Safely converts `.drawio` label strings (including simple HTML like `<br>`, `<div>`, `<p>`)
 * into clean newline-delimited plain text. NEVER uses innerHTML or dangerouslySetInnerHTML.
 */
export function extractLabelText(raw: string, isHtml: boolean): string {
  if (!raw) return '';
  if (!isHtml && !/<[a-z/!][^>]*>/i.test(raw)) {
    return raw.replace(/\r\n?/g, '\n');
  }
  let text = raw.replace(/\r\n?/g, '\n');
  // Remove any style/script blocks safely before stripping tags
  text = text.replace(/<(script|style)\b[^>]*>[\s\S]*?<\/\1>/gi, '');
  // Convert HTML block/line break markers into newlines
  text = text.replace(/<br\s*\/?>/gi, '\n');
  text = text.replace(/<\/(div|p|li|tr|h[1-6])>\s*<(div|p|li|tr|h[1-6])\b[^>]*>/gi, '\n');
  text = text.replace(/<\/(div|p|li|tr|h[1-6])>/gi, '\n');
  text = text.replace(/<(div|p|li|tr|h[1-6])\b[^>]*>/gi, '\n');
  // Strip remaining HTML tags
  text = text.replace(/<[^>]+>/g, '');
  text = decodeHtmlEntities(text);
  // Collapse leading/trailing synthetic newlines produced by outer <div>...</div>
  text = text.replace(/^\n+/, '').replace(/\n+$/, '');
  return text;
}

function encodeLabelForDrawio(label: string): { value: string; html: boolean } {
  const normalized = label.replace(/\r\n?/g, '\n');
  if (normalized.includes('\n')) {
    const htmlEscaped = normalized
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/\n/g, '<br>');
    return { value: htmlEscaped, html: true };
  }
  return { value: normalized, html: false };
}

interface ParsedStyle {
  kv: Record<string, string>;
  flags: Set<string>;
}

export function parseStyleString(style: string): ParsedStyle {
  const kv: Record<string, string> = {};
  const flags = new Set<string>();
  if (!style) return { kv, flags };

  for (const part of style.split(';')) {
    const token = part.trim();
    if (!token) continue;
    const eq = token.indexOf('=');
    if (eq === -1) {
      flags.add(token);
    } else {
      const key = token.slice(0, eq).trim();
      const val = token.slice(eq + 1).trim();
      if (key) kv[key] = val;
    }
  }
  return { kv, flags };
}

function inferShapeKind(parsed: ParsedStyle): ShapeKind {
  const shapeVal = (parsed.kv.shape ?? '').toLowerCase();
  if (parsed.flags.has('swimlane') || shapeVal === 'swimlane') return 'swimlane';
  if (shapeVal === 'cloud' || parsed.flags.has('cloud')) return 'cloud';
  if (shapeVal === 'note' || shapeVal === 'mxgraph.basic.note') return 'note';
  if (shapeVal.includes('cylinder') || parsed.flags.has('cylinder')) return 'cylinder';
  if (shapeVal === 'umlactor' || shapeVal === 'actor' || shapeVal.includes('actor')) return 'actor';
  if (parsed.flags.has('rhombus') || shapeVal === 'rhombus') return 'diamond';
  if (parsed.flags.has('ellipse') || shapeVal === 'ellipse') return 'ellipse';
  if (parsed.kv.container === '1' || parsed.flags.has('group')) return 'container';
  if (parsed.kv.rounded === '1') return 'rounded';
  return 'rectangle';
}

function parseArrowKind(raw: string | undefined, fallback: ArrowKind): ArrowKind {
  if (raw === undefined) return fallback;
  const val = raw.toLowerCase();
  if (val === 'none' || val === '0' || val === '') return 'none';
  if (val === 'classic' || val === 'classicthin' || val === 'async') return 'classic';
  if (val === 'open' || val === 'openthin' || val === 'openasync') return 'open';
  if (val === 'block' || val === 'blockthin') return 'block';
  if (val === 'diamond' || val === 'diamondthin') return 'diamond';
  if (val === 'oval' || val === 'circle') return 'oval';
  return fallback;
}

function inferRoutingKind(parsed: ParsedStyle): RoutingKind {
  if (parsed.kv.curved === '1') return 'curved';
  const es = (parsed.kv.edgeStyle ?? '').toLowerCase();
  if (
    es.includes('orthogonal') ||
    es.includes('elbow') ||
    es.includes('entityrelation') ||
    es.includes('segment') ||
    parsed.kv.orthogonal === '1'
  ) {
    return 'orthogonal';
  }
  return 'straight';
}

function parseOptionalNumber(raw?: string | null): number | undefined {
  if (raw === undefined || raw === null || raw === '') return undefined;
  const n = Number(raw);
  return Number.isFinite(n) ? n : undefined;
}

function extractExtraStyle(parsed: ParsedStyle, managedKeys: Set<string>): Record<string, string | true> {
  const extra: Record<string, string | true> = {};
  for (const flag of parsed.flags) {
    if (!managedKeys.has(flag)) {
      extra[flag] = true;
    }
  }
  for (const [k, v] of Object.entries(parsed.kv)) {
    if (!managedKeys.has(k)) {
      extra[k] = v;
    }
  }
  return extra;
}

function base64ToBytes(b64: string): Uint8Array {
  const clean = b64.replace(/\s+/g, '');
  const binary = atob(clean);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

async function decompressStreamBytes(bytes: Uint8Array, format: 'deflate-raw' | 'deflate'): Promise<string> {
  if (typeof DecompressionStream === 'undefined') {
    throw new Error('当前浏览器环境不支持 DecompressionStream，无法解压压缩格式的 .drawio 页面。');
  }
  const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream(format));
  return await new Response(stream).text();
}

/**
 * Decodes compressed desktop draw.io `<diagram>` text content:
 * base64 -> raw deflate -> URI-decoded `<mxGraphModel>...</mxGraphModel>`.
 */
export async function decodeDiagramPayload(payload: string): Promise<string> {
  const trimmed = payload.trim();
  if (!trimmed) return '';
  if (trimmed.startsWith('<')) return trimmed;

  const bytes = base64ToBytes(trimmed);
  let inflated: string;
  try {
    inflated = await decompressStreamBytes(bytes, 'deflate-raw');
  } catch {
    try {
      inflated = await decompressStreamBytes(bytes, 'deflate');
    } catch {
      // Fallback: plain UTF-8 base64 without deflate
      inflated = new TextDecoder().decode(bytes);
    }
  }

  const candidate = inflated.trim();
  if (candidate.startsWith('<')) return candidate;
  try {
    return decodeURIComponent(candidate);
  } catch {
    return candidate;
  }
}

function serializeXmlElement(el: Element): string {
  return new XMLSerializer().serializeToString(el);
}

function getDirectChildElements(el: Element, tagName?: string): Element[] {
  const out: Element[] = [];
  for (let i = 0; i < el.children.length; i++) {
    const child = el.children[i];
    if (!tagName || child.tagName === tagName) {
      out.push(child);
    }
  }
  return out;
}

function parseGraphModelElement(
  modelEl: Element,
  pageId: string,
  pageName: string,
  rawDiagramXml?: string
): DiagramPage {
  const modelAttrs: Record<string, string> = {};
  for (let i = 0; i < modelEl.attributes.length; i++) {
    const attr = modelEl.attributes[i];
    modelAttrs[attr.name] = attr.value;
  }

  const rootEl = getDirectChildElements(modelEl, 'root')[0];
  if (!rootEl) {
    return {
      id: pageId,
      name: pageName,
      nodes: [],
      edges: [],
      modelAttrs: Object.keys(modelAttrs).length ? modelAttrs : { ...DEFAULT_MODEL_ATTRS },
      dirty: false,
      rawDiagramXml,
    };
  }

  interface RawVertex {
    node: DiagramNode;
    relX: number;
    relY: number;
  }
  interface RawEdge {
    edge: DiagramEdge;
  }

  const rawVertices: RawVertex[] = [];
  const rawEdges: RawEdge[] = [];
  const preservedCellsXml: string[] = [];
  const pendingEdgeLabels: Array<{ parentId: string; label: string }> = [];

  const rootChildren = getDirectChildElements(rootEl);

  // Pre-collect edge cell IDs so relative edge-label child vertices are detected regardless of XML order.
  const edgeIds = new Set<string>();
  for (const child of rootChildren) {
    let cellEl: Element | null = null;
    let wrapperId: string | null = null;
    if (child.tagName === 'mxCell') {
      cellEl = child;
    } else if (child.tagName === 'object' || child.tagName === 'UserObject') {
      wrapperId = child.getAttribute('id');
      cellEl = getDirectChildElements(child, 'mxCell')[0] ?? null;
    }
    if (cellEl?.getAttribute('edge') === '1') {
      const edgeId = wrapperId ?? cellEl.getAttribute('id');
      if (edgeId && edgeId !== '0' && edgeId !== '1') {
        edgeIds.add(edgeId);
      }
    }
  }

  for (const child of rootChildren) {
    let cellEl: Element | null = null;
    let wrapperId: string | null = null;
    let wrapperLabel: string | null = null;
    let rawObjectAttrs: Record<string, string> | undefined;
    let rawObjectTag: 'object' | 'UserObject' | undefined;

    if (child.tagName === 'mxCell') {
      cellEl = child;
    } else if (child.tagName === 'object' || child.tagName === 'UserObject') {
      rawObjectTag = child.tagName;
      wrapperId = child.getAttribute('id');
      wrapperLabel = child.getAttribute('label');
      rawObjectAttrs = {};
      for (let i = 0; i < child.attributes.length; i++) {
        const attr = child.attributes[i];
        if (attr.name !== 'id' && attr.name !== 'label') {
          rawObjectAttrs[attr.name] = attr.value;
        }
      }
      cellEl = getDirectChildElements(child, 'mxCell')[0] ?? null;
    } else {
      preservedCellsXml.push(serializeXmlElement(child));
      continue;
    }

    if (!cellEl) {
      preservedCellsXml.push(serializeXmlElement(child));
      continue;
    }

    const id = wrapperId ?? cellEl.getAttribute('id') ?? createCellId('c');
    if (id === '0' || id === '1') {
      continue;
    }

    const isVertex = cellEl.getAttribute('vertex') === '1';
    const isEdge = cellEl.getAttribute('edge') === '1';

    if (!isVertex && !isEdge) {
      // Layer cell or custom metadata cell — preserve verbatim
      preservedCellsXml.push(serializeXmlElement(child));
      continue;
    }

    const parent = cellEl.getAttribute('parent') ?? '1';
    const styleStr = cellEl.getAttribute('style') ?? '';
    const parsedStyle = parseStyleString(styleStr);
    const isHtml = parsedStyle.kv.html === '1';
    const rawValue = wrapperLabel ?? cellEl.getAttribute('value') ?? '';
    const label = extractLabelText(rawValue, isHtml);
    const geomEl = getDirectChildElements(cellEl, 'mxGeometry')[0] ?? null;

    if (isVertex && !isEdge) {
      const isRelativeGeom = geomEl?.getAttribute('relative') === '1';
      const isEdgeLabel =
        parsedStyle.flags.has('edgeLabel') ||
        parsedStyle.kv.edgeLabel === '1' ||
        (edgeIds.has(parent) && isRelativeGeom);

      if (isEdgeLabel) {
        // Official draw.io edgeLabel child cell: preserve verbatim (keeping relative="1" geometry intact)
        // and surface its text on the parent edge when the edge itself has no direct label.
        preservedCellsXml.push(serializeXmlElement(child));
        if (label.trim()) {
          pendingEdgeLabels.push({ parentId: parent, label });
        }
        continue;
      }

      const relX = parseOptionalNumber(geomEl?.getAttribute('x')) ?? 0;
      const relY = parseOptionalNumber(geomEl?.getAttribute('y')) ?? 0;
      const width = Math.max(24, parseOptionalNumber(geomEl?.getAttribute('width')) ?? 140);
      const height = Math.max(20, parseOptionalNumber(geomEl?.getAttribute('height')) ?? 60);
      const shape = inferShapeKind(parsedStyle);

      const alignRaw = parsedStyle.kv.align;
      const align =
        alignRaw === 'left' || alignRaw === 'center' || alignRaw === 'right'
          ? alignRaw
          : undefined;

      const node: DiagramNode = {
        id,
        label,
        shape,
        x: relX,
        y: relY,
        width,
        height,
        parent,
        fillColor: parsedStyle.kv.fillColor,
        strokeColor: parsedStyle.kv.strokeColor,
        fontColor: parsedStyle.kv.fontColor,
        strokeWidth: parseOptionalNumber(parsedStyle.kv.strokeWidth),
        dashed: parsedStyle.kv.dashed === '1',
        fontSize: parseOptionalNumber(parsedStyle.kv.fontSize),
        fontStyle: parseOptionalNumber(parsedStyle.kv.fontStyle),
        align,
        opacity: parseOptionalNumber(parsedStyle.kv.opacity),
        swimlaneStartSize: parseOptionalNumber(parsedStyle.kv.startSize),
        extraStyle: extractExtraStyle(parsedStyle, STANDARD_NODE_STYLE_KEYS),
        ...(rawObjectTag ? { rawObjectTag, rawObjectAttrs } : {}),
      };
      rawVertices.push({ node, relX, relY });
    } else if (isEdge) {
      const source = cellEl.getAttribute('source') ?? undefined;
      const target = cellEl.getAttribute('target') ?? undefined;
      const routing = inferRoutingKind(parsedStyle);
      const startArrow = parseArrowKind(parsedStyle.kv.startArrow, 'none');
      const endArrow = parseArrowKind(parsedStyle.kv.endArrow, 'classic');

      const sourcePort = exitEntryToPortSide(
        parseOptionalNumber(parsedStyle.kv.exitX),
        parseOptionalNumber(parsedStyle.kv.exitY)
      );
      const targetPort = exitEntryToPortSide(
        parseOptionalNumber(parsedStyle.kv.entryX),
        parseOptionalNumber(parsedStyle.kv.entryY)
      );

      const waypoints: DiagramPoint[] = [];
      let sourcePoint: DiagramPoint | undefined;
      let targetPoint: DiagramPoint | undefined;

      if (geomEl) {
        for (const gChild of getDirectChildElements(geomEl)) {
          if (gChild.tagName === 'mxPoint') {
            const role = gChild.getAttribute('as');
            const px = parseOptionalNumber(gChild.getAttribute('x'));
            const py = parseOptionalNumber(gChild.getAttribute('y'));
            if (px !== undefined && py !== undefined) {
              if (role === 'sourcePoint') sourcePoint = { x: px, y: py };
              else if (role === 'targetPoint') targetPoint = { x: px, y: py };
            }
          } else if (gChild.tagName === 'Array' && gChild.getAttribute('as') === 'points') {
            for (const ptEl of getDirectChildElements(gChild, 'mxPoint')) {
              const px = parseOptionalNumber(ptEl.getAttribute('x'));
              const py = parseOptionalNumber(ptEl.getAttribute('y'));
              if (px !== undefined && py !== undefined) {
                waypoints.push({ x: px, y: py });
              }
            }
          }
        }
      }

      const edge: DiagramEdge = {
        id,
        label,
        source,
        target,
        parent,
        routing,
        startArrow,
        endArrow,
        sourcePort,
        targetPort,
        waypoints,
        sourcePoint,
        targetPoint,
        strokeColor: parsedStyle.kv.strokeColor,
        fontColor: parsedStyle.kv.fontColor,
        strokeWidth: parseOptionalNumber(parsedStyle.kv.strokeWidth),
        dashed: parsedStyle.kv.dashed === '1',
        fontSize: parseOptionalNumber(parsedStyle.kv.fontSize),
        extraStyle: extractExtraStyle(parsedStyle, STANDARD_EDGE_STYLE_KEYS),
        ...(rawObjectTag ? { rawObjectTag, rawObjectAttrs } : {}),
      };
      rawEdges.push({ edge });
    }
  }

  if (pendingEdgeLabels.length > 0) {
    const edgeById = new Map(rawEdges.map(item => [item.edge.id, item.edge]));
    for (const { parentId, label } of pendingEdgeLabels) {
      const targetEdge = edgeById.get(parentId);
      if (targetEdge && !targetEdge.label.trim()) {
        targetEdge.label = label;
      }
    }
  }

  // Walk parent chains to resolve absolute canvas coordinates for all nested vertices
  const rawById = new Map<string, RawVertex>(rawVertices.map(v => [v.node.id, v]));
  const absOffsetCache = new Map<string, DiagramPoint>();

  const getAbsolutePos = (id: string, visiting = new Set<string>()): DiagramPoint => {
    const cached = absOffsetCache.get(id);
    if (cached) return cached;
    const item = rawById.get(id);
    if (!item) return { x: 0, y: 0 };
    if (visiting.has(id)) return { x: item.relX, y: item.relY };
    visiting.add(id);
    const parentPos = rawById.has(item.node.parent)
      ? getAbsolutePos(item.node.parent, visiting)
      : { x: 0, y: 0 };
    const abs = { x: parentPos.x + item.relX, y: parentPos.y + item.relY };
    absOffsetCache.set(id, abs);
    return abs;
  };

  const nodes: DiagramNode[] = rawVertices.map(item => {
    const abs = getAbsolutePos(item.node.id);
    return {
      ...item.node,
      x: abs.x,
      y: abs.y,
    };
  });

  // Shift edge points if the edge itself is nested inside a vertex parent
  const edges: DiagramEdge[] = rawEdges.map(({ edge }) => {
    const offset = rawById.has(edge.parent) ? getAbsolutePos(edge.parent) : { x: 0, y: 0 };
    if (offset.x === 0 && offset.y === 0) return edge;
    return {
      ...edge,
      waypoints: edge.waypoints.map(pt => ({ x: pt.x + offset.x, y: pt.y + offset.y })),
      sourcePoint: edge.sourcePoint
        ? { x: edge.sourcePoint.x + offset.x, y: edge.sourcePoint.y + offset.y }
        : undefined,
      targetPoint: edge.targetPoint
        ? { x: edge.targetPoint.x + offset.x, y: edge.targetPoint.y + offset.y }
        : undefined,
    };
  });

  return {
    id: pageId,
    name: pageName,
    nodes,
    edges,
    preservedCellsXml: preservedCellsXml.length > 0 ? preservedCellsXml : undefined,
    modelAttrs: Object.keys(modelAttrs).length ? modelAttrs : { ...DEFAULT_MODEL_ATTRS },
    dirty: false,
    rawDiagramXml,
  };
}

function parseXmlDocument(xml: string): Document {
  const parser = new DOMParser();
  const doc = parser.parseFromString(xml, 'application/xml');
  const parserError = doc.querySelector('parsererror');
  if (parserError) {
    const detail = parserError.textContent?.trim().slice(0, 160) ?? 'XML 语法无效';
    throw new Error(`无法解析 .drawio XML：${detail}`);
  }
  return doc;
}

/**
 * Parses a standard `.drawio` XML document (supports multi-page `<mxfile>`,
 * uncompressed `<mxGraphModel>`, and compressed desktop draw.io `<diagram>` payloads).
 */
export async function parseDrawioXml(xml: string): Promise<DiagramDocument> {
  const trimmed = xml.trim();
  if (!trimmed) {
    return createBlankDiagram();
  }

  const xmlDoc = parseXmlDocument(trimmed);
  const root = xmlDoc.documentElement;

  if (root.tagName === 'mxGraphModel') {
    const page = parseGraphModelElement(root, 'page-1', '页面 1');
    return {
      host: 'PrismLab',
      modified: new Date().toISOString(),
      version: '24.7.0',
      pages: [page],
      activePageId: page.id,
      mxfileAttrs: {},
    };
  }

  if (root.tagName !== 'mxfile') {
    throw new Error(`不支持的根元素 <${root.tagName}>，需要标准 draw.io <mxfile> 或 <mxGraphModel>。`);
  }

  const mxfileAttrs: Record<string, string> = {};
  for (let i = 0; i < root.attributes.length; i++) {
    const attr = root.attributes[i];
    mxfileAttrs[attr.name] = attr.value;
  }

  const diagramEls = getDirectChildElements(root, 'diagram');
  const pages: DiagramPage[] = [];

  for (let i = 0; i < diagramEls.length; i++) {
    const diagramEl = diagramEls[i];
    const pageId = diagramEl.getAttribute('id') || `page-${i + 1}`;
    const pageName = diagramEl.getAttribute('name') || `页面 ${i + 1}`;
    const rawDiagramXml = serializeXmlElement(diagramEl);

    const directModel = getDirectChildElements(diagramEl, 'mxGraphModel')[0];
    if (directModel) {
      pages.push(parseGraphModelElement(directModel, pageId, pageName, rawDiagramXml));
    } else {
      const encoded = diagramEl.textContent?.trim() ?? '';
      if (!encoded) {
        pages.push({
          id: pageId,
          name: pageName,
          nodes: [],
          edges: [],
          modelAttrs: { ...DEFAULT_MODEL_ATTRS },
          dirty: false,
          rawDiagramXml,
        });
      } else {
        const decodedXml = await decodeDiagramPayload(encoded);
        const subDoc = parseXmlDocument(decodedXml);
        const subModel =
          subDoc.documentElement.tagName === 'mxGraphModel'
            ? subDoc.documentElement
            : subDoc.querySelector('mxGraphModel');
        if (!subModel) {
          throw new Error(`页面「${pageName}」解压后缺少 <mxGraphModel> 定义。`);
        }
        pages.push(parseGraphModelElement(subModel, pageId, pageName, rawDiagramXml));
      }
    }
  }

  if (pages.length === 0) {
    pages.push({
      id: 'page-1',
      name: '页面 1',
      nodes: [],
      edges: [],
      modelAttrs: { ...DEFAULT_MODEL_ATTRS },
      dirty: true,
    });
  }

  return {
    host: mxfileAttrs.host || 'PrismLab',
    modified: mxfileAttrs.modified,
    version: mxfileAttrs.version || '24.7.0',
    pages,
    activePageId: pages[0].id,
    mxfileAttrs,
  };
}

function buildNodeStyleString(node: DiagramNode, htmlLabel: boolean): string {
  const tokens: string[] = [];

  switch (node.shape) {
    case 'rectangle':
      tokens.push('rounded=0');
      break;
    case 'rounded':
      tokens.push('rounded=1');
      break;
    case 'ellipse':
      tokens.push('ellipse');
      break;
    case 'diamond':
      tokens.push('rhombus');
      break;
    case 'cylinder':
      tokens.push('shape=cylinder3', 'boundedLbl=1', 'backgroundOutline=1', 'size=14');
      break;
    case 'actor':
      tokens.push('shape=umlActor', 'verticalLabelPosition=bottom', 'verticalAlign=top');
      break;
    case 'cloud':
      tokens.push('ellipse', 'shape=cloud');
      break;
    case 'container':
      tokens.push('rounded=1', 'container=1', 'collapsible=0', 'verticalAlign=top');
      break;
    case 'swimlane':
      tokens.push('swimlane', 'whiteSpace=wrap', `startSize=${Math.round(node.swimlaneStartSize ?? 30)}`);
      break;
    case 'note':
      tokens.push('shape=note', 'size=16');
      break;
  }

  if (!tokens.includes('whiteSpace=wrap')) {
    tokens.push('whiteSpace=wrap');
  }
  tokens.push(`html=${htmlLabel ? '1' : '0'}`);

  if (node.fillColor) tokens.push(`fillColor=${node.fillColor}`);
  if (node.strokeColor) tokens.push(`strokeColor=${node.strokeColor}`);
  if (node.fontColor) tokens.push(`fontColor=${node.fontColor}`);
  if (node.strokeWidth !== undefined && node.strokeWidth !== 1.5) {
    tokens.push(`strokeWidth=${node.strokeWidth}`);
  } else if (node.strokeWidth !== undefined) {
    tokens.push(`strokeWidth=${node.strokeWidth}`);
  }
  if (node.dashed) tokens.push('dashed=1');
  if (node.fontSize !== undefined) tokens.push(`fontSize=${node.fontSize}`);
  if (node.fontStyle !== undefined && node.fontStyle !== 0) tokens.push(`fontStyle=${node.fontStyle}`);
  if (node.align) tokens.push(`align=${node.align}`);
  if (node.opacity !== undefined && node.opacity !== 100) tokens.push(`opacity=${node.opacity}`);

  // Append unknown style tokens losslessly without duplicating managed keys
  const emittedKeys = new Set(tokens.map(t => (t.includes('=') ? t.slice(0, t.indexOf('=')) : t)));
  for (const [key, val] of Object.entries(node.extraStyle)) {
    if (emittedKeys.has(key)) continue;
    tokens.push(val === true ? key : `${key}=${val}`);
  }

  return `${tokens.join(';')};`;
}

function buildEdgeStyleString(edge: DiagramEdge, htmlLabel: boolean): string {
  const tokens: string[] = [];

  if (edge.routing === 'orthogonal') {
    tokens.push('edgeStyle=orthogonalEdgeStyle', 'rounded=1', 'orthogonalLoop=1', 'jettySize=auto');
  } else if (edge.routing === 'curved') {
    tokens.push('edgeStyle=orthogonalEdgeStyle', 'curved=1', 'rounded=0');
  } else {
    tokens.push('edgeStyle=none', 'rounded=0');
  }

  tokens.push(`html=${htmlLabel ? '1' : '0'}`);
  tokens.push(`startArrow=${edge.startArrow}`);
  tokens.push(`endArrow=${edge.endArrow}`);

  if (edge.sourcePort) {
    const exit = portSideToExitEntry(edge.sourcePort);
    tokens.push(`exitX=${exit.x}`, `exitY=${exit.y}`, 'exitDx=0', 'exitDy=0');
  }
  if (edge.targetPort) {
    const entry = portSideToExitEntry(edge.targetPort);
    tokens.push(`entryX=${entry.x}`, `entryY=${entry.y}`, 'entryDx=0', 'entryDy=0');
  }

  if (edge.strokeColor) tokens.push(`strokeColor=${edge.strokeColor}`);
  if (edge.fontColor) tokens.push(`fontColor=${edge.fontColor}`);
  if (edge.strokeWidth !== undefined) tokens.push(`strokeWidth=${edge.strokeWidth}`);
  if (edge.dashed) tokens.push('dashed=1');
  if (edge.fontSize !== undefined) tokens.push(`fontSize=${edge.fontSize}`);

  const emittedKeys = new Set(tokens.map(t => (t.includes('=') ? t.slice(0, t.indexOf('=')) : t)));
  for (const [key, val] of Object.entries(edge.extraStyle)) {
    if (emittedKeys.has(key)) continue;
    tokens.push(val === true ? key : `${key}=${val}`);
  }

  return `${tokens.join(';')};`;
}

function formatAttrMap(attrs: Record<string, string>): string {
  return Object.entries(attrs)
    .map(([k, v]) => `${k}="${escapeXmlAttr(v)}"`)
    .join(' ');
}

function orderNodesParentsFirst(nodes: DiagramNode[]): DiagramNode[] {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const depthMemo = new Map<string, number>();

  const depthOf = (id: string, visiting = new Set<string>()): number => {
    const cached = depthMemo.get(id);
    if (cached !== undefined) return cached;
    const node = byId.get(id);
    if (!node || !byId.has(node.parent) || visiting.has(id)) {
      depthMemo.set(id, 0);
      return 0;
    }
    visiting.add(id);
    const d = depthOf(node.parent, visiting) + 1;
    depthMemo.set(id, d);
    return d;
  };

  return [...nodes].sort((a, b) => depthOf(a.id) - depthOf(b.id));
}

function serializePageXml(page: DiagramPage): string {
  if (!page.dirty && page.rawDiagramXml) {
    return `  ${page.rawDiagramXml}`;
  }

  const modelAttrs = { ...DEFAULT_MODEL_ATTRS, ...page.modelAttrs };
  const lines: string[] = [];
  lines.push(`  <diagram id="${escapeXmlAttr(page.id)}" name="${escapeXmlAttr(page.name)}">`);
  lines.push(`    <mxGraphModel ${formatAttrMap(modelAttrs)}>`);
  lines.push('      <root>');
  lines.push('        <mxCell id="0" />');
  lines.push('        <mxCell id="1" parent="0" />');

  const edgeIdSet = new Set(page.edges.map(edge => edge.id));
  const leadingPreservedXml: string[] = [];
  const trailingEdgeChildXml: string[] = [];
  if (page.preservedCellsXml && page.preservedCellsXml.length > 0) {
    for (const raw of page.preservedCellsXml) {
      const parentMatch = /\bparent="([^"]+)"/.exec(raw);
      const isEdgeChild =
        (parentMatch !== null && edgeIdSet.has(parentMatch[1])) ||
        /\bedgeLabel\b/.test(raw);
      if (isEdgeChild) {
        trailingEdgeChildXml.push(raw);
      } else {
        leadingPreservedXml.push(raw);
      }
    }
  }

  for (const raw of leadingPreservedXml) {
    lines.push(`        ${raw}`);
  }

  const orderedNodes = orderNodesParentsFirst(page.nodes);
  const nodeById = new Map(orderedNodes.map(n => [n.id, n]));

  for (const node of orderedNodes) {
    const parentNode = nodeById.get(node.parent);
    const relX = Math.round((parentNode ? node.x - parentNode.x : node.x) * 100) / 100;
    const relY = Math.round((parentNode ? node.y - parentNode.y : node.y) * 100) / 100;
    const w = Math.round(node.width * 100) / 100;
    const h = Math.round(node.height * 100) / 100;
    const encoded = encodeLabelForDrawio(node.label);
    const style = buildNodeStyleString(node, encoded.html);
    const parentAttr = node.parent || '1';

    if (node.rawObjectTag) {
      const extraAttrs = node.rawObjectAttrs ? ` ${formatAttrMap(node.rawObjectAttrs)}` : '';
      lines.push(
        `        <${node.rawObjectTag} id="${escapeXmlAttr(node.id)}" label="${escapeXmlAttr(encoded.value)}"${extraAttrs}>`
      );
      lines.push(
        `          <mxCell style="${escapeXmlAttr(style)}" vertex="1" parent="${escapeXmlAttr(parentAttr)}">`
      );
      lines.push(
        `            <mxGeometry x="${relX}" y="${relY}" width="${w}" height="${h}" as="geometry" />`
      );
      lines.push('          </mxCell>');
      lines.push(`        </${node.rawObjectTag}>`);
    } else {
      lines.push(
        `        <mxCell id="${escapeXmlAttr(node.id)}" value="${escapeXmlAttr(encoded.value)}" style="${escapeXmlAttr(style)}" vertex="1" parent="${escapeXmlAttr(parentAttr)}">`
      );
      lines.push(
        `          <mxGeometry x="${relX}" y="${relY}" width="${w}" height="${h}" as="geometry" />`
      );
      lines.push('        </mxCell>');
    }
  }

  for (const edge of page.edges) {
    const parentNode = nodeById.get(edge.parent);
    const offsetX = parentNode ? parentNode.x : 0;
    const offsetY = parentNode ? parentNode.y : 0;
    const encoded = encodeLabelForDrawio(edge.label);
    const style = buildEdgeStyleString(edge, encoded.html);
    const parentAttr = edge.parent || '1';
    const srcAttr = edge.source ? ` source="${escapeXmlAttr(edge.source)}"` : '';
    const tgtAttr = edge.target ? ` target="${escapeXmlAttr(edge.target)}"` : '';

    const hasInnerGeom =
      edge.waypoints.length > 0 || edge.sourcePoint !== undefined || edge.targetPoint !== undefined;

    const pushGeom = (indent: string) => {
      if (!hasInnerGeom) {
        lines.push(`${indent}<mxGeometry relative="1" as="geometry" />`);
        return;
      }
      lines.push(`${indent}<mxGeometry relative="1" as="geometry">`);
      if (edge.sourcePoint) {
        lines.push(
          `${indent}  <mxPoint x="${Math.round(edge.sourcePoint.x - offsetX)}" y="${Math.round(edge.sourcePoint.y - offsetY)}" as="sourcePoint" />`
        );
      }
      if (edge.targetPoint) {
        lines.push(
          `${indent}  <mxPoint x="${Math.round(edge.targetPoint.x - offsetX)}" y="${Math.round(edge.targetPoint.y - offsetY)}" as="targetPoint" />`
        );
      }
      if (edge.waypoints.length > 0) {
        lines.push(`${indent}  <Array as="points">`);
        for (const wp of edge.waypoints) {
          lines.push(
            `${indent}    <mxPoint x="${Math.round(wp.x - offsetX)}" y="${Math.round(wp.y - offsetY)}" />`
          );
        }
        lines.push(`${indent}  </Array>`);
      }
      lines.push(`${indent}</mxGeometry>`);
    };

    if (edge.rawObjectTag) {
      const extraAttrs = edge.rawObjectAttrs ? ` ${formatAttrMap(edge.rawObjectAttrs)}` : '';
      lines.push(
        `        <${edge.rawObjectTag} id="${escapeXmlAttr(edge.id)}" label="${escapeXmlAttr(encoded.value)}"${extraAttrs}>`
      );
      lines.push(
        `          <mxCell style="${escapeXmlAttr(style)}" edge="1" parent="${escapeXmlAttr(parentAttr)}"${srcAttr}${tgtAttr}>`
      );
      pushGeom('            ');
      lines.push('          </mxCell>');
      lines.push(`        </${edge.rawObjectTag}>`);
    } else {
      lines.push(
        `        <mxCell id="${escapeXmlAttr(edge.id)}" value="${escapeXmlAttr(encoded.value)}" style="${escapeXmlAttr(style)}" edge="1" parent="${escapeXmlAttr(parentAttr)}"${srcAttr}${tgtAttr}>`
      );
      pushGeom('          ');
      lines.push('        </mxCell>');
    }
  }

  for (const raw of trailingEdgeChildXml) {
    lines.push(`        ${raw}`);
  }

  lines.push('      </root>');
  lines.push('    </mxGraphModel>');
  lines.push('  </diagram>');
  return lines.join('\n');
}

/**
 * Serializes a `DiagramDocument` into clean, indented, standards-compliant `<mxfile>` XML
 * 100% openable in official draw.io / diagrams.net.
 */
export function serializeDrawioXml(doc: DiagramDocument): string {
  const attrs: Record<string, string> = {
    ...doc.mxfileAttrs,
    host: doc.host || 'PrismLab',
    modified: new Date().toISOString(),
    version: doc.version || '24.7.0',
  };

  const pagesXml = doc.pages.map(page => serializePageXml(page)).join('\n');
  return `<mxfile ${formatAttrMap(attrs)}>\n${pagesXml}\n</mxfile>\n`;
}

export function summarizeDocument(doc: DiagramDocument): {
  pageCount: number;
  nodeCount: number;
  edgeCount: number;
  pages: DiagramPageSummary[];
} {
  let nodeCount = 0;
  let edgeCount = 0;
  const pages: DiagramPageSummary[] = doc.pages.map(page => {
    nodeCount += page.nodes.length;
    edgeCount += page.edges.length;
    return {
      id: page.id,
      name: page.name,
      nodeCount: page.nodes.length,
      edgeCount: page.edges.length,
    };
  });
  return {
    pageCount: doc.pages.length,
    nodeCount,
    edgeCount,
    pages,
  };
}

// ---------------------------------------------------------------------------
// Curated Built-in Starter Templates
// ---------------------------------------------------------------------------

function makeNode(
  id: string,
  label: string,
  shape: ShapeKind,
  x: number,
  y: number,
  width: number,
  height: number,
  options: Partial<DiagramNode> = {}
): DiagramNode {
  return {
    id,
    label,
    shape,
    x,
    y,
    width,
    height,
    parent: options.parent ?? '1',
    fillColor: options.fillColor,
    strokeColor: options.strokeColor,
    fontColor: options.fontColor,
    strokeWidth: options.strokeWidth ?? 1.5,
    dashed: options.dashed ?? false,
    fontSize: options.fontSize ?? 13,
    fontStyle: options.fontStyle,
    align: options.align,
    swimlaneStartSize: options.swimlaneStartSize,
    extraStyle: options.extraStyle ?? {},
  };
}

function makeEdge(
  id: string,
  source: string,
  target: string,
  label = '',
  options: Partial<DiagramEdge> = {}
): DiagramEdge {
  return {
    id,
    label,
    source,
    target,
    parent: options.parent ?? '1',
    routing: options.routing ?? 'orthogonal',
    startArrow: options.startArrow ?? 'none',
    endArrow: options.endArrow ?? 'classic',
    sourcePort: options.sourcePort,
    targetPort: options.targetPort,
    waypoints: options.waypoints ?? [],
    strokeColor: options.strokeColor ?? '#64748b',
    fontColor: options.fontColor,
    strokeWidth: options.strokeWidth ?? 1.5,
    dashed: options.dashed ?? false,
    fontSize: options.fontSize ?? 12,
    extraStyle: options.extraStyle ?? {},
  };
}

export function createBlankDiagram(pageName = '主画布'): DiagramDocument {
  const pageId = 'page-1';
  return {
    host: 'PrismLab',
    modified: new Date().toISOString(),
    version: '24.7.0',
    activePageId: pageId,
    mxfileAttrs: {},
    pages: [
      {
        id: pageId,
        name: pageName,
        nodes: [],
        edges: [],
        modelAttrs: { ...DEFAULT_MODEL_ATTRS },
        dirty: true,
      },
    ],
  };
}

export function createArchitectureTemplate(pageName = '系统架构'): DiagramDocument {
  const pageId = 'arch-page-1';
  const nodes: DiagramNode[] = [
    makeNode('arch-user', '研究者 / 客户端', 'actor', 60, 170, 72, 100, {
      fillColor: '#eff6ff',
      strokeColor: '#3b82f6',
      fontColor: '#1e3a8a',
    }),
    makeNode('arch-gateway', '协作工作台 & API 网关\n任务规划 · 权限校验', 'rounded', 210, 180, 190, 76, {
      fillColor: '#eff6ff',
      strokeColor: '#3b82f6',
      fontColor: '#1e3a8a',
    }),
    makeNode('arch-pool', '多 Agent 执行层', 'container', 470, 70, 260, 290, {
      fillColor: '#f8fafc',
      strokeColor: '#64748b',
      fontColor: '#1e293b',
      dashed: true,
    }),
    makeNode('arch-w1', '调研与文献分析\nWorker A', 'rounded', 505, 118, 190, 62, {
      parent: 'arch-pool',
      fillColor: '#ecfdf5',
      strokeColor: '#10b981',
      fontColor: '#065f46',
    }),
    makeNode('arch-w2', '代码与实验实现\nWorker B', 'rounded', 505, 200, 190, 62, {
      parent: 'arch-pool',
      fillColor: '#f5f3ff',
      strokeColor: '#8b5cf6',
      fontColor: '#4c1d95',
    }),
    makeNode('arch-w3', '独立审查与验证\nReviewer', 'rounded', 505, 280, 190, 56, {
      parent: 'arch-pool',
      fillColor: '#fffbeb',
      strokeColor: '#f59e0b',
      fontColor: '#78350f',
    }),
    makeNode('arch-db', '工作区产物\n& 实验台账', 'cylinder', 810, 110, 130, 96, {
      fillColor: '#ecfeff',
      strokeColor: '#06b6d4',
      fontColor: '#155e75',
    }),
    makeNode('arch-llm', '外部模型与 MCP\n推理服务', 'cloud', 800, 250, 160, 96, {
      fillColor: '#ffffff',
      strokeColor: '#334155',
      fontColor: '#0f172a',
    }),
  ];

  const edges: DiagramEdge[] = [
    makeEdge('arch-e1', 'arch-user', 'arch-gateway', '目标与确认', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('arch-e2', 'arch-gateway', 'arch-w1', '派发', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('arch-e3', 'arch-gateway', 'arch-w2', '派发', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('arch-e4', 'arch-w2', 'arch-w3', '提交审查', { sourcePort: 'S', targetPort: 'N' }),
    makeEdge('arch-e5', 'arch-w1', 'arch-db', '写入资料', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('arch-e6', 'arch-w2', 'arch-db', '指标与图表', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('arch-e7', 'arch-w2', 'arch-llm', '工具调用', { sourcePort: 'E', targetPort: 'W', dashed: true }),
  ];

  return {
    host: 'PrismLab',
    modified: new Date().toISOString(),
    version: '24.7.0',
    activePageId: pageId,
    mxfileAttrs: {},
    pages: [
      {
        id: pageId,
        name: pageName,
        nodes,
        edges,
        modelAttrs: { ...DEFAULT_MODEL_ATTRS },
        dirty: true,
      },
    ],
  };
}

export function createFlowchartTemplate(pageName = '算法流程'): DiagramDocument {
  const pageId = 'flow-page-1';
  const nodes: DiagramNode[] = [
    makeNode('fl-start', '输入数据集与参数', 'ellipse', 320, 40, 170, 56, {
      fillColor: '#eff6ff',
      strokeColor: '#3b82f6',
      fontColor: '#1e3a8a',
    }),
    makeNode('fl-prep', '特征清洗与归一化', 'rounded', 320, 140, 170, 58, {
      fillColor: '#f8fafc',
      strokeColor: '#64748b',
      fontColor: '#1e293b',
    }),
    makeNode('fl-cond', '验证集收敛？', 'diamond', 330, 244, 150, 88, {
      fillColor: '#fffbeb',
      strokeColor: '#f59e0b',
      fontColor: '#78350f',
    }),
    makeNode('fl-tune', '调整学习率与正则化', 'rounded', 90, 258, 170, 60, {
      fillColor: '#fef2f2',
      strokeColor: '#ef4444',
      fontColor: '#7f1d1d',
    }),
    makeNode('fl-eval', '测试集评估与显著性检验', 'rounded', 320, 384, 170, 60, {
      fillColor: '#ecfdf5',
      strokeColor: '#10b981',
      fontColor: '#065f46',
    }),
    makeNode('fl-note', '记录超参、随机种子与\n消融实验对照结论', 'note', 550, 372, 180, 84, {
      fillColor: '#fffbeb',
      strokeColor: '#f59e0b',
      fontColor: '#78350f',
    }),
  ];

  const edges: DiagramEdge[] = [
    makeEdge('fl-e1', 'fl-start', 'fl-prep', '', { sourcePort: 'S', targetPort: 'N' }),
    makeEdge('fl-e2', 'fl-prep', 'fl-cond', '训练迭代', { sourcePort: 'S', targetPort: 'N' }),
    makeEdge('fl-e3', 'fl-cond', 'fl-tune', '否', { sourcePort: 'W', targetPort: 'E' }),
    makeEdge('fl-e4', 'fl-tune', 'fl-prep', '重试', { sourcePort: 'N', targetPort: 'W' }),
    makeEdge('fl-e5', 'fl-cond', 'fl-eval', '是', { sourcePort: 'S', targetPort: 'N' }),
    makeEdge('fl-e6', 'fl-eval', 'fl-note', '归档证据', {
      sourcePort: 'E',
      targetPort: 'W',
      dashed: true,
      endArrow: 'open',
    }),
  ];

  return {
    host: 'PrismLab',
    modified: new Date().toISOString(),
    version: '24.7.0',
    activePageId: pageId,
    mxfileAttrs: {},
    pages: [
      {
        id: pageId,
        name: pageName,
        nodes,
        edges,
        modelAttrs: { ...DEFAULT_MODEL_ATTRS },
        dirty: true,
      },
    ],
  };
}

export function createExperimentPipelineTemplate(pageName = '实验流水线'): DiagramDocument {
  const pageId = 'exp-page-1';
  const nodes: DiagramNode[] = [
    makeNode('exp-lane-1', '1. 数据与基准准备', 'swimlane', 40, 50, 240, 310, {
      fillColor: '#f8fafc',
      strokeColor: '#64748b',
      fontColor: '#1e293b',
      swimlaneStartSize: 32,
    }),
    makeNode('exp-data', '原始语料 / 基准集', 'cylinder', 90, 110, 140, 84, {
      parent: 'exp-lane-1',
      fillColor: '#ecfeff',
      strokeColor: '#06b6d4',
      fontColor: '#155e75',
    }),
    makeNode('exp-split', '划分 Train / Val / Test', 'rounded', 75, 240, 170, 58, {
      parent: 'exp-lane-1',
      fillColor: '#ffffff',
      strokeColor: '#64748b',
      fontColor: '#1e293b',
    }),

    makeNode('exp-lane-2', '2. 模型对照与消融', 'swimlane', 320, 50, 260, 310, {
      fillColor: '#eff6ff',
      strokeColor: '#3b82f6',
      fontColor: '#1e3a8a',
      swimlaneStartSize: 32,
    }),
    makeNode('exp-base', 'Baseline 对照实验', 'rounded', 360, 118, 180, 62, {
      parent: 'exp-lane-2',
      fillColor: '#ffffff',
      strokeColor: '#3b82f6',
      fontColor: '#1e3a8a',
    }),
    makeNode('exp-ours', '改进方法 (Ours)\n+ 消融变体', 'rounded', 360, 236, 180, 68, {
      parent: 'exp-lane-2',
      fillColor: '#f5f3ff',
      strokeColor: '#8b5cf6',
      fontColor: '#4c1d95',
    }),

    makeNode('exp-lane-3', '3. 评估与论文结论', 'swimlane', 620, 50, 240, 310, {
      fillColor: '#ecfdf5',
      strokeColor: '#10b981',
      fontColor: '#065f46',
      swimlaneStartSize: 32,
    }),
    makeNode('exp-metric', '自动指标 & 误差分析', 'rounded', 655, 122, 170, 60, {
      parent: 'exp-lane-3',
      fillColor: '#ffffff',
      strokeColor: '#10b981',
      fontColor: '#065f46',
    }),
    makeNode('exp-report', '实验台账与论文图表\n登记为项目资料', 'note', 655, 232, 170, 76, {
      parent: 'exp-lane-3',
      fillColor: '#fffbeb',
      strokeColor: '#f59e0b',
      fontColor: '#78350f',
    }),
  ];

  const edges: DiagramEdge[] = [
    makeEdge('exp-e1', 'exp-data', 'exp-split', '', { sourcePort: 'S', targetPort: 'N' }),
    makeEdge('exp-e2', 'exp-split', 'exp-base', '统一切分', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('exp-e3', 'exp-split', 'exp-ours', '', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('exp-e4', 'exp-base', 'exp-metric', '基线指标', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('exp-e5', 'exp-ours', 'exp-metric', '对比提升', { sourcePort: 'E', targetPort: 'W' }),
    makeEdge('exp-e6', 'exp-metric', 'exp-report', '可复现证据', { sourcePort: 'S', targetPort: 'N' }),
  ];

  return {
    host: 'PrismLab',
    modified: new Date().toISOString(),
    version: '24.7.0',
    activePageId: pageId,
    mxfileAttrs: {},
    pages: [
      {
        id: pageId,
        name: pageName,
        nodes,
        edges,
        modelAttrs: { ...DEFAULT_MODEL_ATTRS },
        dirty: true,
      },
    ],
  };
}

export function createDiagramFromTemplate(templateId: DiagramTemplateId, title?: string): DiagramDocument {
  switch (templateId) {
    case 'architecture':
      return createArchitectureTemplate(title || '系统架构');
    case 'flowchart':
      return createFlowchartTemplate(title || '算法流程');
    case 'experiment':
      return createExperimentPipelineTemplate(title || '实验流水线');
    case 'blank':
    default:
      return createBlankDiagram(title || '主画布');
  }
}
