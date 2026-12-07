import type {
  AlignMode,
  DiagramBounds,
  DiagramEdge,
  DiagramNode,
  DiagramPage,
  DiagramPoint,
  DistributeAxis,
  LayoutDirection,
  PortSide,
  ShapeKind,
  ThemeMode,
} from './types';

export const GRID_SIZE = 10;
export const MIN_NODE_WIDTH = 48;
export const MIN_NODE_HEIGHT = 32;

export interface ResolvedNodeColors {
  fill: string;
  stroke: string;
  font: string;
  headerFill: string;
}

export interface ResolvedEdgeColors {
  stroke: string;
  font: string;
  labelBg: string;
  labelBorder: string;
}

export interface NodeLabelBox {
  x: number;
  y: number;
  width: number;
  height: number;
  valign: 'top' | 'middle' | 'bottom';
}

export interface EdgeRouteResult {
  pathD: string;
  points: DiagramPoint[];
  labelPoint: DiagramPoint;
  startAngle: number;
  endAngle: number;
  sourcePoint: DiagramPoint;
  targetPoint: DiagramPoint;
  sourcePort: PortSide;
  targetPort: PortSide;
}

export function snapToGrid(value: number, grid = GRID_SIZE, enabled = true): number {
  if (!enabled || grid <= 0) {
    return Math.round(value);
  }
  return Math.round(value / grid) * grid;
}

export function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

export function isContainerShape(shape: ShapeKind): boolean {
  return shape === 'container' || shape === 'swimlane';
}

export function normalizeHexColor(value?: string): string | undefined {
  if (!value) return undefined;
  const trimmed = value.trim();
  if (!trimmed || trimmed.toLowerCase() === 'default') return undefined;
  if (trimmed.toLowerCase() === 'none') return 'none';
  if (/^#[0-9a-fA-F]{3}$/.test(trimmed)) {
    const [, r, g, b] = trimmed;
    return `#${r}${r}${g}${g}${b}${b}`.toLowerCase();
  }
  if (/^#[0-9a-fA-F]{6}$/.test(trimmed)) {
    return trimmed.toLowerCase();
  }
  if (/^[0-9a-fA-F]{6}$/.test(trimmed)) {
    return `#${trimmed.toLowerCase()}`;
  }
  return trimmed;
}

function parseHexRgb(hex: string): [number, number, number] | null {
  const norm = normalizeHexColor(hex);
  if (!norm || !norm.startsWith('#') || norm.length !== 7) return null;
  const r = Number.parseInt(norm.slice(1, 3), 16);
  const g = Number.parseInt(norm.slice(3, 5), 16);
  const b = Number.parseInt(norm.slice(5, 7), 16);
  if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b)) return null;
  return [r, g, b];
}

function relativeLuminance(hex: string): number | null {
  const rgb = parseHexRgb(hex);
  if (!rgb) return null;
  const [r, g, b] = rgb.map(channel => {
    const s = channel / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function mixHex(hexA: string, hexB: string, ratio: number): string {
  const a = parseHexRgb(hexA);
  const b = parseHexRgb(hexB);
  if (!a || !b) return hexA;
  const t = clamp(ratio, 0, 1);
  const r = Math.round(a[0] * (1 - t) + b[0] * t);
  const g = Math.round(a[1] * (1 - t) + b[1] * t);
  const bl = Math.round(a[2] * (1 - t) + b[2] * t);
  return `#${r.toString(16).padStart(2, '0')}${g.toString(16).padStart(2, '0')}${bl.toString(16).padStart(2, '0')}`;
}

export function resolveNodeColors(node: DiagramNode, theme: ThemeMode): ResolvedNodeColors {
  const isDark = theme === 'dark';
  const defaultFill =
    node.shape === 'note'
      ? isDark
        ? '#2c2617'
        : '#fffbeb'
      : node.shape === 'container'
        ? isDark
          ? '#181c23'
          : '#f8fafc'
        : node.shape === 'swimlane'
          ? isDark
            ? '#171a21'
            : '#ffffff'
          : isDark
            ? '#1e222b'
            : '#ffffff';
  const defaultStroke =
    node.shape === 'note'
      ? isDark
        ? '#b45309'
        : '#f59e0b'
      : isDark
        ? '#4c5567'
        : '#64748b';
  const defaultFont = isDark ? '#e7e8eb' : '#1a1d24';

  const fill = normalizeHexColor(node.fillColor) ?? defaultFill;
  const stroke = normalizeHexColor(node.strokeColor) ?? defaultStroke;

  let font = normalizeHexColor(node.fontColor);
  if (!font) {
    if (fill === 'none' || node.shape === 'actor') {
      font = defaultFont;
    } else {
      const lum = relativeLuminance(fill);
      if (lum !== null) {
        font = lum > 0.42 ? '#1a1d24' : '#f1f5f9';
      } else {
        font = defaultFont;
      }
    }
  }

  let headerFill: string;
  if (fill === 'none') {
    headerFill = isDark ? '#252a35' : '#eceef2';
  } else {
    const lum = relativeLuminance(fill);
    if (lum !== null && lum > 0.5) {
      headerFill = mixHex(fill, stroke !== 'none' ? stroke : '#64748b', 0.14);
    } else {
      headerFill = mixHex(fill, '#ffffff', 0.1);
    }
  }

  return { fill, stroke, font, headerFill };
}

export function resolveEdgeColors(edge: DiagramEdge, theme: ThemeMode): ResolvedEdgeColors {
  const isDark = theme === 'dark';
  const stroke = normalizeHexColor(edge.strokeColor) ?? (isDark ? '#8b95a7' : '#475569');
  const font = normalizeHexColor(edge.fontColor) ?? (isDark ? '#e2e8f0' : '#1e293b');
  return {
    stroke: stroke === 'none' ? (isDark ? '#8b95a7' : '#475569') : stroke,
    font: font === 'none' ? (isDark ? '#e2e8f0' : '#1e293b') : font,
    labelBg: isDark ? '#1b1f27' : '#ffffff',
    labelBorder: isDark ? '#323846' : '#dce1e9',
  };
}

export function getDefaultSizeForShape(shape: ShapeKind): { width: number; height: number } {
  switch (shape) {
    case 'rectangle':
      return { width: 150, height: 60 };
    case 'rounded':
      return { width: 150, height: 60 };
    case 'ellipse':
      return { width: 120, height: 70 };
    case 'diamond':
      return { width: 130, height: 84 };
    case 'cylinder':
      return { width: 110, height: 90 };
    case 'actor':
      return { width: 64, height: 96 };
    case 'cloud':
      return { width: 160, height: 96 };
    case 'container':
      return { width: 280, height: 190 };
    case 'swimlane':
      return { width: 260, height: 220 };
    case 'note':
      return { width: 160, height: 90 };
  }
}

export interface ShapeGeometrySpec {
  /** Primary filled/stroked path or primitive instructions in node-local [0..w, 0..h] coordinates. */
  kind: 'rect' | 'ellipse' | 'path' | 'cylinder' | 'actor' | 'swimlane' | 'note';
  rx?: number;
  d?: string;
  /** Secondary decorative stroke/fill paths (e.g. cylinder top rim, note dog-ear, swimlane header). */
  secondaryPaths?: Array<{ d: string; fill?: 'header' | 'none' | 'fold'; stroke?: boolean }>;
  /** For UML actor figure. */
  actor?: {
    headCx: number;
    headCy: number;
    headR: number;
    bodyD: string;
  };
  /** For 3D cylinder. */
  cylinder?: {
    bodyD: string;
    topCx: number;
    topCy: number;
    topRx: number;
    topRy: number;
  };
  /** For swimlane header. */
  swimlane?: {
    headerHeight: number;
    headerPathD: string;
    dividerD: string;
  };
}

export function buildShapeGeometry(
  shape: ShapeKind,
  width: number,
  height: number,
  swimlaneStartSize = 30
): ShapeGeometrySpec {
  const w = Math.max(12, width);
  const h = Math.max(12, height);

  switch (shape) {
    case 'rectangle':
      return { kind: 'rect', rx: 2 };

    case 'rounded':
      return { kind: 'rect', rx: Math.min(12, Math.round(w / 6), Math.round(h / 3)) };

    case 'container':
      return { kind: 'rect', rx: 8 };

    case 'ellipse':
      return { kind: 'ellipse' };

    case 'diamond':
      return {
        kind: 'path',
        d: `M ${w / 2} 0 L ${w} ${h / 2} L ${w / 2} ${h} L 0 ${h / 2} Z`,
      };

    case 'cylinder': {
      const ry = clamp(Math.round(h * 0.14), 7, 18);
      const rx = w / 2;
      const bodyD = [
        `M 0 ${ry}`,
        `A ${rx} ${ry} 0 0 1 ${w} ${ry}`,
        `L ${w} ${h - ry}`,
        `A ${rx} ${ry} 0 0 1 0 ${h - ry}`,
        `Z`,
      ].join(' ');
      return {
        kind: 'cylinder',
        cylinder: {
          bodyD,
          topCx: rx,
          topCy: ry,
          topRx: rx,
          topRy: ry,
        },
      };
    }

    case 'actor': {
      // Reserve bottom ~26% for actor label; draw clean stick figure in upper portion.
      const figureH = Math.max(36, h - 24);
      const cx = w / 2;
      const headR = clamp(Math.min(w * 0.18, figureH * 0.16), 5, 14);
      const headCy = headR + 4;
      const neckY = headCy + headR;
      const armY = neckY + figureH * 0.16;
      const hipY = neckY + figureH * 0.44;
      const footY = Math.min(figureH - 2, neckY + figureH * 0.76);
      const armSpan = clamp(Math.min(w * 0.36, figureH * 0.34), 10, 28);
      const legSpan = clamp(Math.min(w * 0.3, figureH * 0.28), 8, 22);
      const bodyD = [
        `M ${cx} ${neckY} L ${cx} ${hipY}`,
        `M ${cx - armSpan} ${armY} L ${cx + armSpan} ${armY}`,
        `M ${cx} ${hipY} L ${cx - legSpan} ${footY}`,
        `M ${cx} ${hipY} L ${cx + legSpan} ${footY}`,
      ].join(' ');
      return {
        kind: 'actor',
        actor: {
          headCx: cx,
          headCy,
          headR,
          bodyD,
        },
      };
    }

    case 'cloud': {
      // Normalized cloud curve in [0..1] scaled smoothly to [0..w, 0..h]
      const x = (t: number) => +(t * w).toFixed(2);
      const y = (t: number) => +(t * h).toFixed(2);
      const d = [
        `M ${x(0.25)} ${y(0.25)}`,
        `C ${x(0.05)} ${y(0.25)} ${x(0.0)} ${y(0.5)} ${x(0.16)} ${y(0.55)}`,
        `C ${x(0.0)} ${y(0.66)} ${x(0.18)} ${y(0.9)} ${x(0.31)} ${y(0.8)}`,
        `C ${x(0.4)} ${y(1.0)} ${x(0.7)} ${y(1.0)} ${x(0.8)} ${y(0.8)}`,
        `C ${x(1.0)} ${y(0.8)} ${x(1.0)} ${y(0.6)} ${x(0.875)} ${y(0.5)}`,
        `C ${x(1.0)} ${y(0.3)} ${x(0.8)} ${y(0.1)} ${x(0.625)} ${y(0.2)}`,
        `C ${x(0.5)} ${y(0.05)} ${x(0.3)} ${y(0.05)} ${x(0.25)} ${y(0.25)}`,
        `Z`,
      ].join(' ');
      return { kind: 'path', d };
    }

    case 'swimlane': {
      const headerHeight = clamp(Math.round(swimlaneStartSize || 30), 22, Math.max(24, Math.floor(h * 0.45)));
      const r = 6;
      const headerPathD = [
        `M 0 ${headerHeight}`,
        `L 0 ${r}`,
        `Q 0 0 ${r} 0`,
        `L ${w - r} 0`,
        `Q ${w} 0 ${w} ${r}`,
        `L ${w} ${headerHeight}`,
        `Z`,
      ].join(' ');
      const dividerD = `M 0 ${headerHeight} L ${w} ${headerHeight}`;
      return {
        kind: 'swimlane',
        rx: r,
        swimlane: {
          headerHeight,
          headerPathD,
          dividerD,
        },
      };
    }

    case 'note': {
      const fold = clamp(Math.round(Math.min(w * 0.18, h * 0.24, 18)), 8, 18);
      const d = `M 0 0 L ${w - fold} 0 L ${w} ${fold} L ${w} ${h} L 0 ${h} Z`;
      const foldD = `M ${w - fold} 0 L ${w - fold} ${fold} L ${w} ${fold} Z`;
      return {
        kind: 'note',
        d,
        secondaryPaths: [{ d: foldD, fill: 'fold', stroke: true }],
      };
    }
  }
}

export function getNodeLabelBox(node: DiagramNode): NodeLabelBox {
  const { width: w, height: h, shape } = node;
  switch (shape) {
    case 'swimlane': {
      const headerH = clamp(Math.round(node.swimlaneStartSize ?? 30), 22, Math.max(24, Math.floor(h * 0.45)));
      return { x: 8, y: 0, width: Math.max(20, w - 16), height: headerH, valign: 'middle' };
    }
    case 'container':
      return { x: 10, y: 6, width: Math.max(20, w - 20), height: 24, valign: 'top' };
    case 'actor':
      return { x: -16, y: Math.max(20, h - 22), width: w + 32, height: 24, valign: 'bottom' };
    case 'cylinder': {
      const ry = clamp(Math.round(h * 0.14), 7, 18);
      return { x: 8, y: ry * 1.8, width: Math.max(20, w - 16), height: Math.max(20, h - ry * 2.4), valign: 'middle' };
    }
    case 'diamond':
      return { x: w * 0.16, y: h * 0.18, width: Math.max(20, w * 0.68), height: Math.max(20, h * 0.64), valign: 'middle' };
    case 'cloud':
      return { x: w * 0.16, y: h * 0.2, width: Math.max(20, w * 0.68), height: Math.max(20, h * 0.6), valign: 'middle' };
    case 'note':
      return { x: 10, y: 10, width: Math.max(20, w - 24), height: Math.max(20, h - 18), valign: 'middle' };
    default:
      return { x: 8, y: 4, width: Math.max(20, w - 16), height: Math.max(16, h - 8), valign: 'middle' };
  }
}

/**
 * Estimates character width (in px) for CJK vs Latin glyphs so SVG `<tspan>` labels wrap cleanly.
 */
function estimateCharWidth(ch: string, fontSize: number): number {
  const code = ch.charCodeAt(0);
  if (
    (code >= 0x2e80 && code <= 0x9fff) ||
    (code >= 0xac00 && code <= 0xd7af) ||
    (code >= 0xf900 && code <= 0xfaff) ||
    (code >= 0xff00 && code <= 0xffef)
  ) {
    return fontSize * 1.02;
  }
  if (ch === ' ') return fontSize * 0.34;
  if ('ilI1|.,:;\'!'.includes(ch)) return fontSize * 0.34;
  if ('mwMW@#%'.includes(ch)) return fontSize * 0.84;
  return fontSize * 0.58;
}

export function estimateTextWidth(text: string, fontSize: number): number {
  let width = 0;
  for (const ch of text) {
    width += estimateCharWidth(ch, fontSize);
  }
  return width;
}

export function wrapLabelLines(label: string, maxWidth: number, fontSize = 13): string[] {
  const clean = label.replace(/\r\n?/g, '\n');
  if (!clean.trim()) return [];
  const limit = Math.max(fontSize * 2.5, maxWidth);
  const rawParagraphs = clean.split('\n');
  const lines: string[] = [];

  for (const para of rawParagraphs) {
    if (para === '') {
      lines.push('');
      continue;
    }
    let current = '';
    let currentWidth = 0;

    // Split keeping spaces attached or individual CJK chars cleanly
    const tokens = para.match(/[\u2e80-\u9fff\uac00-\ud7af\uff00-\uffef]|[^\s\u2e80-\u9fff\uac00-\ud7af\uff00-\uffef]+|\s+/g) ?? [para];

    for (const token of tokens) {
      const tokenWidth = estimateTextWidth(token, fontSize);
      if (current && currentWidth + tokenWidth > limit) {
        lines.push(current.trimEnd());
        const trimmed = token.trimStart();
        if (!trimmed) {
          current = '';
          currentWidth = 0;
          continue;
        }
        // If single token itself exceeds limit, split by character
        if (estimateTextWidth(trimmed, fontSize) > limit) {
          let chunk = '';
          let chunkW = 0;
          for (const ch of trimmed) {
            const cw = estimateCharWidth(ch, fontSize);
            if (chunk && chunkW + cw > limit) {
              lines.push(chunk);
              chunk = ch;
              chunkW = cw;
            } else {
              chunk += ch;
              chunkW += cw;
            }
          }
          current = chunk;
          currentWidth = chunkW;
        } else {
          current = trimmed;
          currentWidth = estimateTextWidth(trimmed, fontSize);
        }
      } else {
        current += token;
        currentWidth += tokenWidth;
      }
    }
    if (current || para === '') {
      lines.push(current.trimEnd());
    }
  }

  return lines;
}

export function getPortPoint(node: DiagramNode, side: PortSide): DiagramPoint {
  switch (side) {
    case 'N':
      return { x: node.x + node.width / 2, y: node.y };
    case 'S':
      return { x: node.x + node.width / 2, y: node.y + node.height };
    case 'E':
      return { x: node.x + node.width, y: node.y + node.height / 2 };
    case 'W':
      return { x: node.x, y: node.y + node.height / 2 };
  }
}

export function getPortNormal(side: PortSide): DiagramPoint {
  switch (side) {
    case 'N':
      return { x: 0, y: -1 };
    case 'S':
      return { x: 0, y: 1 };
    case 'E':
      return { x: 1, y: 0 };
    case 'W':
      return { x: -1, y: 0 };
  }
}

export function getAllPorts(node: DiagramNode): Array<{ side: PortSide; x: number; y: number }> {
  return (['N', 'E', 'S', 'W'] as const).map(side => ({
    side,
    ...getPortPoint(node, side),
  }));
}

export function portSideToExitEntry(side: PortSide): { x: number; y: number } {
  switch (side) {
    case 'N':
      return { x: 0.5, y: 0 };
    case 'S':
      return { x: 0.5, y: 1 };
    case 'E':
      return { x: 1, y: 0.5 };
    case 'W':
      return { x: 0, y: 0.5 };
  }
}

export function exitEntryToPortSide(x?: number, y?: number): PortSide | undefined {
  if (x === undefined || y === undefined || Number.isNaN(x) || Number.isNaN(y)) return undefined;
  const distances: Array<{ side: PortSide; d: number }> = [
    { side: 'N', d: Math.hypot(x - 0.5, y - 0) },
    { side: 'S', d: Math.hypot(x - 0.5, y - 1) },
    { side: 'E', d: Math.hypot(x - 1, y - 0.5) },
    { side: 'W', d: Math.hypot(x - 0, y - 0.5) },
  ];
  distances.sort((a, b) => a.d - b.d);
  return distances[0].d <= 0.35 ? distances[0].side : undefined;
}

export function chooseBestPorts(
  source: DiagramNode,
  target: DiagramNode,
  preferredSource?: PortSide,
  preferredTarget?: PortSide
): { sourcePort: PortSide; targetPort: PortSide } {
  if (preferredSource && preferredTarget) {
    return { sourcePort: preferredSource, targetPort: preferredTarget };
  }

  const scx = source.x + source.width / 2;
  const scy = source.y + source.height / 2;
  const tcx = target.x + target.width / 2;
  const tcy = target.y + target.height / 2;
  const dx = tcx - scx;
  const dy = tcy - scy;

  let autoSource: PortSide;
  let autoTarget: PortSide;

  if (Math.abs(dx) >= Math.abs(dy)) {
    if (dx >= 0) {
      autoSource = 'E';
      autoTarget = 'W';
    } else {
      autoSource = 'W';
      autoTarget = 'E';
    }
  } else if (dy >= 0) {
    autoSource = 'S';
    autoTarget = 'N';
  } else {
    autoSource = 'N';
    autoTarget = 'S';
  }

  return {
    sourcePort: preferredSource ?? autoSource,
    targetPort: preferredTarget ?? autoTarget,
  };
}

export function findNearestPort(
  nodes: DiagramNode[],
  point: DiagramPoint,
  maxDistance = 32,
  excludeNodeId?: string
): { node: DiagramNode; side: PortSide; point: DiagramPoint; distance: number } | null {
  let best: { node: DiagramNode; side: PortSide; point: DiagramPoint; distance: number } | null = null;
  for (let i = nodes.length - 1; i >= 0; i--) {
    const node = nodes[i];
    if (excludeNodeId && node.id === excludeNodeId) continue;
    for (const port of getAllPorts(node)) {
      const dist = Math.hypot(port.x - point.x, port.y - point.y);
      if (dist <= maxDistance && (!best || dist < best.distance)) {
        best = { node, side: port.side, point: { x: port.x, y: port.y }, distance: dist };
      }
    }
    // Also allow snapping if cursor is directly inside a node body
    if (
      !best &&
      point.x >= node.x &&
      point.x <= node.x + node.width &&
      point.y >= node.y &&
      point.y <= node.y + node.height
    ) {
      const ports = getAllPorts(node).sort(
        (a, b) => Math.hypot(a.x - point.x, a.y - point.y) - Math.hypot(b.x - point.x, b.y - point.y)
      );
      const nearest = ports[0];
      best = {
        node,
        side: nearest.side,
        point: { x: nearest.x, y: nearest.y },
        distance: Math.hypot(nearest.x - point.x, nearest.y - point.y),
      };
    }
  }
  return best;
}

function simplifyOrthogonalPoints(pts: DiagramPoint[]): DiagramPoint[] {
  if (pts.length <= 2) return pts;
  const deduped: DiagramPoint[] = [pts[0]];
  for (let i = 1; i < pts.length; i++) {
    const prev = deduped[deduped.length - 1];
    if (Math.hypot(pts[i].x - prev.x, pts[i].y - prev.y) > 0.5) {
      deduped.push(pts[i]);
    }
  }
  if (deduped.length <= 2) return deduped;
  const simplified: DiagramPoint[] = [deduped[0]];
  for (let i = 1; i < deduped.length - 1; i++) {
    const a = simplified[simplified.length - 1];
    const b = deduped[i];
    const c = deduped[i + 1];
    const collinearX = Math.abs(a.x - b.x) < 0.5 && Math.abs(b.x - c.x) < 0.5;
    const collinearY = Math.abs(a.y - b.y) < 0.5 && Math.abs(b.y - c.y) < 0.5;
    if (!collinearX && !collinearY) {
      simplified.push(b);
    }
  }
  simplified.push(deduped[deduped.length - 1]);
  return simplified;
}

function buildRoundedPolylinePath(points: DiagramPoint[], radius = 8): string {
  if (points.length === 0) return '';
  if (points.length === 1) return `M ${points[0].x} ${points[0].y}`;
  if (points.length === 2 || radius <= 0) {
    return points.map((p, i) => `${i === 0 ? 'M' : 'L'} ${+p.x.toFixed(2)} ${+p.y.toFixed(2)}`).join(' ');
  }

  const cmds: string[] = [`M ${+points[0].x.toFixed(2)} ${+points[0].y.toFixed(2)}`];
  for (let i = 1; i < points.length - 1; i++) {
    const prev = points[i - 1];
    const curr = points[i];
    const next = points[i + 1];

    const v1x = curr.x - prev.x;
    const v1y = curr.y - prev.y;
    const len1 = Math.hypot(v1x, v1y);

    const v2x = next.x - curr.x;
    const v2y = next.y - curr.y;
    const len2 = Math.hypot(v2x, v2y);

    if (len1 < 0.5 || len2 < 0.5) {
      cmds.push(`L ${+curr.x.toFixed(2)} ${+curr.y.toFixed(2)}`);
      continue;
    }

    const r = Math.min(radius, len1 / 2, len2 / 2);
    const p1x = curr.x - (v1x / len1) * r;
    const p1y = curr.y - (v1y / len1) * r;
    const p2x = curr.x + (v2x / len2) * r;
    const p2y = curr.y + (v2y / len2) * r;

    cmds.push(`L ${+p1x.toFixed(2)} ${+p1y.toFixed(2)}`);
    cmds.push(`Q ${+curr.x.toFixed(2)} ${+curr.y.toFixed(2)} ${+p2x.toFixed(2)} ${+p2y.toFixed(2)}`);
  }

  const last = points[points.length - 1];
  cmds.push(`L ${+last.x.toFixed(2)} ${+last.y.toFixed(2)}`);
  return cmds.join(' ');
}

function midpointAlongPolyline(points: DiagramPoint[]): DiagramPoint {
  if (points.length === 0) return { x: 0, y: 0 };
  if (points.length === 1) return points[0];
  let total = 0;
  const lengths: number[] = [];
  for (let i = 0; i < points.length - 1; i++) {
    const len = Math.hypot(points[i + 1].x - points[i].x, points[i + 1].y - points[i].y);
    lengths.push(len);
    total += len;
  }
  if (total < 0.001) return points[0];
  let targetDist = total / 2;
  for (let i = 0; i < lengths.length; i++) {
    if (targetDist <= lengths[i] || i === lengths.length - 1) {
      const t = lengths[i] > 0 ? targetDist / lengths[i] : 0;
      return {
        x: points[i].x + (points[i + 1].x - points[i].x) * t,
        y: points[i].y + (points[i + 1].y - points[i].y) * t,
      };
    }
    targetDist -= lengths[i];
  }
  return points[Math.floor(points.length / 2)];
}

function computeOrthogonalPoints(
  sp: DiagramPoint,
  tp: DiagramPoint,
  sourcePort: PortSide,
  targetPort: PortSide,
  sourceNode?: DiagramNode,
  targetNode?: DiagramNode,
  waypoints: DiagramPoint[] = []
): DiagramPoint[] {
  // Self-loop routing
  if (sourceNode && targetNode && sourceNode.id === targetNode.id) {
    const loopGap = 28;
    const p1 = getPortPoint(sourceNode, 'E');
    const p2 = { x: p1.x + loopGap, y: p1.y };
    const p3 = { x: p1.x + loopGap, y: sourceNode.y - loopGap };
    const p4 = { x: sourceNode.x + sourceNode.width / 2, y: sourceNode.y - loopGap };
    const p5 = getPortPoint(sourceNode, 'N');
    return simplifyOrthogonalPoints([p1, p2, p3, p4, p5]);
  }

  // Respect explicit waypoints if provided
  if (waypoints.length > 0) {
    const pts: DiagramPoint[] = [sp];
    let prev = sp;
    let prevHoriz = sourcePort === 'E' || sourcePort === 'W';
    for (const wp of waypoints) {
      if (Math.abs(prev.x - wp.x) > 1 && Math.abs(prev.y - wp.y) > 1) {
        pts.push(prevHoriz ? { x: wp.x, y: prev.y } : { x: prev.x, y: wp.y });
      }
      pts.push(wp);
      prev = wp;
      prevHoriz = !prevHoriz;
    }
    if (Math.abs(prev.x - tp.x) > 1 && Math.abs(prev.y - tp.y) > 1) {
      const targetHoriz = targetPort === 'E' || targetPort === 'W';
      pts.push(targetHoriz ? { x: prev.x, y: tp.y } : { x: tp.x, y: prev.y });
    }
    pts.push(tp);
    return simplifyOrthogonalPoints(pts);
  }

  const stub = 22;
  const sn = getPortNormal(sourcePort);
  const tn = getPortNormal(targetPort);
  const s1: DiagramPoint = { x: sp.x + sn.x * stub, y: sp.y + sn.y * stub };
  const t1: DiagramPoint = { x: tp.x + tn.x * stub, y: tp.y + tn.y * stub };

  const sHoriz = sourcePort === 'E' || sourcePort === 'W';
  const tHoriz = targetPort === 'E' || targetPort === 'W';

  const pts: DiagramPoint[] = [sp, s1];

  if (sHoriz && tHoriz) {
    const facingForward =
      (sourcePort === 'E' && targetPort === 'W' && t1.x >= s1.x) ||
      (sourcePort === 'W' && targetPort === 'E' && t1.x <= s1.x);

    if (facingForward) {
      const midX = (s1.x + t1.x) / 2;
      pts.push({ x: midX, y: s1.y }, { x: midX, y: t1.y });
    } else if (sourcePort === targetPort) {
      const outerX =
        sourcePort === 'E' ? Math.max(s1.x, t1.x) : Math.min(s1.x, t1.x);
      pts.push({ x: outerX, y: s1.y }, { x: outerX, y: t1.y });
    } else {
      // Target is behind source: route cleanly above or below both bounding boxes
      const topClear = Math.min(
        sourceNode ? sourceNode.y : sp.y,
        targetNode ? targetNode.y : tp.y
      ) - stub;
      const bottomClear = Math.max(
        sourceNode ? sourceNode.y + sourceNode.height : sp.y,
        targetNode ? targetNode.y + targetNode.height : tp.y
      ) + stub;
      const midY = Math.abs(s1.y - topClear) + Math.abs(t1.y - topClear) <=
        Math.abs(s1.y - bottomClear) + Math.abs(t1.y - bottomClear)
        ? topClear
        : bottomClear;
      pts.push({ x: s1.x, y: midY }, { x: t1.x, y: midY });
    }
  } else if (!sHoriz && !tHoriz) {
    const facingForward =
      (sourcePort === 'S' && targetPort === 'N' && t1.y >= s1.y) ||
      (sourcePort === 'N' && targetPort === 'S' && t1.y <= s1.y);

    if (facingForward) {
      const midY = (s1.y + t1.y) / 2;
      pts.push({ x: s1.x, y: midY }, { x: t1.x, y: midY });
    } else if (sourcePort === targetPort) {
      const outerY =
        sourcePort === 'S' ? Math.max(s1.y, t1.y) : Math.min(s1.y, t1.y);
      pts.push({ x: s1.x, y: outerY }, { x: t1.x, y: outerY });
    } else {
      // Target is vertically behind source: route left or right around boxes
      const leftClear = Math.min(
        sourceNode ? sourceNode.x : sp.x,
        targetNode ? targetNode.x : tp.x
      ) - stub;
      const rightClear = Math.max(
        sourceNode ? sourceNode.x + sourceNode.width : sp.x,
        targetNode ? targetNode.x + targetNode.width : tp.x
      ) + stub;
      const midX = Math.abs(s1.x - leftClear) + Math.abs(t1.x - leftClear) <=
        Math.abs(s1.x - rightClear) + Math.abs(t1.x - rightClear)
        ? leftClear
        : rightClear;
      pts.push({ x: midX, y: s1.y }, { x: midX, y: t1.y });
    }
  } else if (sHoriz && !tHoriz) {
    // Source horizontal, target vertical
    const sPastT = sourcePort === 'E' ? t1.x >= s1.x : t1.x <= s1.x;
    const tPastS = targetPort === 'N' ? s1.y <= t1.y : s1.y >= t1.y;
    if (sPastT && tPastS) {
      pts.push({ x: t1.x, y: s1.y });
    } else {
      const midY = (s1.y + t1.y) / 2;
      pts.push({ x: s1.x, y: midY }, { x: t1.x, y: midY });
    }
  } else {
    // Source vertical, target horizontal
    const sPastT = sourcePort === 'S' ? t1.y >= s1.y : t1.y <= s1.y;
    const tPastS = targetPort === 'W' ? s1.x <= t1.x : s1.x >= t1.x;
    if (sPastT && tPastS) {
      pts.push({ x: s1.x, y: t1.y });
    } else {
      const midX = (s1.x + t1.x) / 2;
      pts.push({ x: midX, y: s1.y }, { x: midX, y: t1.y });
    }
  }

  pts.push(t1, tp);
  return simplifyOrthogonalPoints(pts);
}

export function computeEdgeRoute(
  edge: DiagramEdge,
  nodeMap: Map<string, DiagramNode>
): EdgeRouteResult | null {
  const sourceNode = edge.source ? nodeMap.get(edge.source) : undefined;
  const targetNode = edge.target ? nodeMap.get(edge.target) : undefined;

  let sourcePort: PortSide = edge.sourcePort ?? 'E';
  let targetPort: PortSide = edge.targetPort ?? 'W';

  if (sourceNode && targetNode) {
    const chosen = chooseBestPorts(sourceNode, targetNode, edge.sourcePort, edge.targetPort);
    sourcePort = chosen.sourcePort;
    targetPort = chosen.targetPort;
  } else if (sourceNode && edge.targetPoint) {
    const fakeTarget: DiagramNode = {
      ...sourceNode,
      id: '__pt__',
      x: edge.targetPoint.x,
      y: edge.targetPoint.y,
      width: 1,
      height: 1,
    };
    const chosen = chooseBestPorts(sourceNode, fakeTarget, edge.sourcePort, edge.targetPort);
    sourcePort = chosen.sourcePort;
    targetPort = chosen.targetPort;
  } else if (targetNode && edge.sourcePoint) {
    const fakeSource: DiagramNode = {
      ...targetNode,
      id: '__pt__',
      x: edge.sourcePoint.x,
      y: edge.sourcePoint.y,
      width: 1,
      height: 1,
    };
    const chosen = chooseBestPorts(fakeSource, targetNode, edge.sourcePort, edge.targetPort);
    sourcePort = chosen.sourcePort;
    targetPort = chosen.targetPort;
  }

  const sp = sourceNode ? getPortPoint(sourceNode, sourcePort) : edge.sourcePoint;
  const tp = targetNode ? getPortPoint(targetNode, targetPort) : edge.targetPoint;

  if (!sp || !tp) return null;

  if (edge.routing === 'curved') {
    if (sourceNode && targetNode && sourceNode.id === targetNode.id) {
      const p1 = getPortPoint(sourceNode, 'E');
      const p2 = getPortPoint(sourceNode, 'N');
      const c1 = { x: p1.x + 56, y: p1.y - 12 };
      const c2 = { x: p2.x + 12, y: p2.y - 56 };
      const pathD = `M ${+p1.x.toFixed(2)} ${+p1.y.toFixed(2)} C ${+c1.x.toFixed(2)} ${+c1.y.toFixed(2)} ${+c2.x.toFixed(2)} ${+c2.y.toFixed(2)} ${+p2.x.toFixed(2)} ${+p2.y.toFixed(2)}`;
      const labelPoint = {
        x: 0.125 * p1.x + 0.375 * c1.x + 0.375 * c2.x + 0.125 * p2.x,
        y: 0.125 * p1.y + 0.375 * c1.y + 0.375 * c2.y + 0.125 * p2.y,
      };
      return {
        pathD,
        points: [p1, c1, c2, p2],
        labelPoint,
        startAngle: Math.atan2(c1.y - p1.y, c1.x - p1.x),
        endAngle: Math.atan2(p2.y - c2.y, p2.x - c2.x),
        sourcePoint: p1,
        targetPoint: p2,
        sourcePort: 'E',
        targetPort: 'N',
      };
    }

    if (edge.waypoints.length > 0) {
      const allPts = [sp, ...edge.waypoints, tp];
      const cmds = [`M ${+allPts[0].x.toFixed(2)} ${+allPts[0].y.toFixed(2)}`];
      for (let i = 1; i < allPts.length - 1; i++) {
        const curr = allPts[i];
        const next = allPts[i + 1];
        const mx = (curr.x + next.x) / 2;
        const my = (curr.y + next.y) / 2;
        cmds.push(`Q ${+curr.x.toFixed(2)} ${+curr.y.toFixed(2)} ${+mx.toFixed(2)} ${+my.toFixed(2)}`);
      }
      const last = allPts[allPts.length - 1];
      cmds.push(`L ${+last.x.toFixed(2)} ${+last.y.toFixed(2)}`);
      const prevLast = allPts[allPts.length - 2];
      return {
        pathD: cmds.join(' '),
        points: allPts,
        labelPoint: midpointAlongPolyline(allPts),
        startAngle: Math.atan2(allPts[1].y - sp.y, allPts[1].x - sp.x),
        endAngle: Math.atan2(tp.y - prevLast.y, tp.x - prevLast.x),
        sourcePoint: sp,
        targetPoint: tp,
        sourcePort,
        targetPort,
      };
    }

    const dist = Math.hypot(tp.x - sp.x, tp.y - sp.y);
    const offset = clamp(dist * 0.42, 32, 160);
    const sn = getPortNormal(sourcePort);
    const tn = getPortNormal(targetPort);
    const c1 = { x: sp.x + sn.x * offset, y: sp.y + sn.y * offset };
    const c2 = { x: tp.x + tn.x * offset, y: tp.y + tn.y * offset };
    const pathD = `M ${+sp.x.toFixed(2)} ${+sp.y.toFixed(2)} C ${+c1.x.toFixed(2)} ${+c1.y.toFixed(2)} ${+c2.x.toFixed(2)} ${+c2.y.toFixed(2)} ${+tp.x.toFixed(2)} ${+tp.y.toFixed(2)}`;
    // Exact cubic Bézier midpoint at t = 0.5
    const labelPoint = {
      x: 0.125 * sp.x + 0.375 * c1.x + 0.375 * c2.x + 0.125 * tp.x,
      y: 0.125 * sp.y + 0.375 * c1.y + 0.375 * c2.y + 0.125 * tp.y,
    };
    return {
      pathD,
      points: [sp, c1, c2, tp],
      labelPoint,
      startAngle: Math.atan2(c1.y - sp.y, c1.x - sp.x),
      endAngle: Math.atan2(tp.y - c2.y, tp.x - c2.x),
      sourcePoint: sp,
      targetPoint: tp,
      sourcePort,
      targetPort,
    };
  }

  if (edge.routing === 'straight') {
    const pts = [sp, ...edge.waypoints, tp];
    const pathD = buildRoundedPolylinePath(pts, edge.waypoints.length > 0 ? 4 : 0);
    return {
      pathD,
      points: pts,
      labelPoint: midpointAlongPolyline(pts),
      startAngle: Math.atan2(pts[1].y - pts[0].y, pts[1].x - pts[0].x),
      endAngle: Math.atan2(pts[pts.length - 1].y - pts[pts.length - 2].y, pts[pts.length - 1].x - pts[pts.length - 2].x),
      sourcePoint: sp,
      targetPoint: tp,
      sourcePort,
      targetPort,
    };
  }

  // Orthogonal Manhattan routing
  const pts = computeOrthogonalPoints(sp, tp, sourcePort, targetPort, sourceNode, targetNode, edge.waypoints);
  const pathD = buildRoundedPolylinePath(pts, 8);
  return {
    pathD,
    points: pts,
    labelPoint: midpointAlongPolyline(pts),
    startAngle: pts.length >= 2 ? Math.atan2(pts[1].y - pts[0].y, pts[1].x - pts[0].x) : 0,
    endAngle:
      pts.length >= 2
        ? Math.atan2(pts[pts.length - 1].y - pts[pts.length - 2].y, pts[pts.length - 1].x - pts[pts.length - 2].x)
        : 0,
    sourcePoint: sp,
    targetPoint: tp,
    sourcePort,
    targetPort,
  };
}

export function getPageBounds(page: DiagramPage): DiagramBounds | null {
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;

  const include = (x: number, y: number) => {
    if (x < minX) minX = x;
    if (y < minY) minY = y;
    if (x > maxX) maxX = x;
    if (y > maxY) maxY = y;
  };

  for (const node of page.nodes) {
    include(node.x, node.y);
    include(node.x + node.width, node.y + node.height);
  }

  const nodeMap = new Map(page.nodes.map(n => [n.id, n]));
  for (const edge of page.edges) {
    const route = computeEdgeRoute(edge, nodeMap);
    if (route) {
      for (const pt of route.points) {
        include(pt.x, pt.y);
      }
    }
  }

  if (!Number.isFinite(minX) || !Number.isFinite(minY)) {
    return null;
  }

  return {
    x: minX,
    y: minY,
    width: Math.max(1, maxX - minX),
    height: Math.max(1, maxY - minY),
  };
}

/**
 * Returns all descendant node IDs of `ancestorIds` (for moving container/swimlane children together).
 */
export function collectDescendantNodeIds(nodes: DiagramNode[], ancestorIds: Iterable<string>): Set<string> {
  const result = new Set<string>(ancestorIds);
  let changed = true;
  while (changed) {
    changed = false;
    for (const node of nodes) {
      if (!result.has(node.id) && result.has(node.parent)) {
        result.add(node.id);
        changed = true;
      }
    }
  }
  return result;
}

export function alignNodes(nodes: DiagramNode[], selectedIds: string[], mode: AlignMode): DiagramNode[] {
  const targetSet = new Set(selectedIds);
  const selected = nodes.filter(n => targetSet.has(n.id));
  if (selected.length < 2) return nodes;

  const minX = Math.min(...selected.map(n => n.x));
  const maxX = Math.max(...selected.map(n => n.x + n.width));
  const minY = Math.min(...selected.map(n => n.y));
  const maxY = Math.max(...selected.map(n => n.y + n.height));
  const centerX = (minX + maxX) / 2;
  const centerY = (minY + maxY) / 2;

  return nodes.map(node => {
    if (!targetSet.has(node.id)) return node;
    switch (mode) {
      case 'left':
        return { ...node, x: snapToGrid(minX) };
      case 'center':
        return { ...node, x: snapToGrid(centerX - node.width / 2) };
      case 'right':
        return { ...node, x: snapToGrid(maxX - node.width) };
      case 'top':
        return { ...node, y: snapToGrid(minY) };
      case 'middle':
        return { ...node, y: snapToGrid(centerY - node.height / 2) };
      case 'bottom':
        return { ...node, y: snapToGrid(maxY - node.height) };
    }
  });
}

export function distributeNodes(
  nodes: DiagramNode[],
  selectedIds: string[],
  axis: DistributeAxis
): DiagramNode[] {
  const targetSet = new Set(selectedIds);
  const selected = nodes.filter(n => targetSet.has(n.id));
  if (selected.length < 3) return nodes;

  const sorted = [...selected].sort((a, b) => (axis === 'horizontal' ? a.x - b.x : a.y - b.y));
  const first = sorted[0];
  const last = sorted[sorted.length - 1];

  const totalSpan =
    axis === 'horizontal'
      ? last.x + last.width - first.x
      : last.y + last.height - first.y;
  const occupied = sorted.reduce(
    (sum, node) => sum + (axis === 'horizontal' ? node.width : node.height),
    0
  );
  const gap = (totalSpan - occupied) / (sorted.length - 1);

  const offsets = new Map<string, number>();
  let cursor = axis === 'horizontal' ? first.x : first.y;
  for (const node of sorted) {
    offsets.set(node.id, snapToGrid(cursor));
    cursor += (axis === 'horizontal' ? node.width : node.height) + gap;
  }

  return nodes.map(node => {
    const pos = offsets.get(node.id);
    if (pos === undefined) return node;
    return axis === 'horizontal' ? { ...node, x: pos } : { ...node, y: pos };
  });
}

/**
 * Client-side layered graph auto-layout (LR or TB).
 * Preserves container/swimlane child relative positions rigidly while neatly layering top-level nodes.
 */
export function autoLayout(page: DiagramPage, direction: LayoutDirection): DiagramPage {
  if (page.nodes.length === 0) return page;

  const nodeMap = new Map(page.nodes.map(n => [n.id, n]));
  const topLevelNodes = page.nodes.filter(n => !nodeMap.has(n.parent));
  if (topLevelNodes.length === 0) return page;

  const topSet = new Set(topLevelNodes.map(n => n.id));
  const resolveTopAncestor = (id: string): string | undefined => {
    let curr = nodeMap.get(id);
    const seen = new Set<string>();
    while (curr && !seen.has(curr.id)) {
      seen.add(curr.id);
      if (topSet.has(curr.id)) return curr.id;
      curr = nodeMap.get(curr.parent);
    }
    return undefined;
  };

  // Build directed adjacency among top-level nodes
  const outgoing = new Map<string, string[]>();
  const incoming = new Map<string, string[]>();
  for (const n of topLevelNodes) {
    outgoing.set(n.id, []);
    incoming.set(n.id, []);
  }

  for (const edge of page.edges) {
    if (!edge.source || !edge.target) continue;
    const sTop = resolveTopAncestor(edge.source);
    const tTop = resolveTopAncestor(edge.target);
    if (!sTop || !tTop || sTop === tTop) continue;
    const out = outgoing.get(sTop)!;
    if (!out.includes(tTop)) {
      out.push(tTop);
      incoming.get(tTop)!.push(sTop);
    }
  }

  // Break cycles via DFS so longest-path ranking terminates cleanly
  const visitState = new Map<string, 0 | 1 | 2>();
  const dagOut = new Map<string, string[]>();
  const dagIn = new Map<string, string[]>();
  for (const n of topLevelNodes) {
    visitState.set(n.id, 0);
    dagOut.set(n.id, []);
    dagIn.set(n.id, []);
  }

  const dfs = (u: string) => {
    visitState.set(u, 1);
    for (const v of outgoing.get(u) ?? []) {
      const state = visitState.get(v) ?? 0;
      if (state === 1) {
        // Back-edge: skip in DAG
        continue;
      }
      dagOut.get(u)!.push(v);
      dagIn.get(v)!.push(u);
      if (state === 0) {
        dfs(v);
      }
    }
    visitState.set(u, 2);
  };

  // Start DFS from roots (zero in-degree) first for natural hierarchy
  const orderedStart = [...topLevelNodes].sort(
    (a, b) => (incoming.get(a.id)?.length ?? 0) - (incoming.get(b.id)?.length ?? 0)
  );
  for (const n of orderedStart) {
    if (visitState.get(n.id) === 0) {
      dfs(n.id);
    }
  }

  // Topological longest-path layer assignment
  const inDegree = new Map<string, number>();
  const layerOf = new Map<string, number>();
  const queue: string[] = [];
  for (const n of topLevelNodes) {
    const deg = dagIn.get(n.id)?.length ?? 0;
    inDegree.set(n.id, deg);
    layerOf.set(n.id, 0);
    if (deg === 0) queue.push(n.id);
  }

  let head = 0;
  while (head < queue.length) {
    const u = queue[head++];
    const uLayer = layerOf.get(u) ?? 0;
    for (const v of dagOut.get(u) ?? []) {
      const nextLayer = Math.max(layerOf.get(v) ?? 0, uLayer + 1);
      layerOf.set(v, nextLayer);
      const rem = (inDegree.get(v) ?? 1) - 1;
      inDegree.set(v, rem);
      if (rem === 0) queue.push(v);
    }
  }

  // Group into layers
  const maxLayer = Math.max(0, ...Array.from(layerOf.values()));
  const layers: DiagramNode[][] = Array.from({ length: maxLayer + 1 }, () => []);
  for (const n of topLevelNodes) {
    layers[layerOf.get(n.id) ?? 0].push(n);
  }

  // Light barycenter ordering pass to minimize edge crossings
  const orderIndex = new Map<string, number>();
  const syncIndices = () => {
    layers.forEach(layer => {
      layer.forEach((node, idx) => orderIndex.set(node.id, idx));
    });
  };
  syncIndices();

  for (let pass = 0; pass < 2; pass++) {
    for (let l = 1; l < layers.length; l++) {
      layers[l].sort((a, b) => {
        const aIns = dagIn.get(a.id) ?? [];
        const bIns = dagIn.get(b.id) ?? [];
        const aAvg = aIns.length ? aIns.reduce((s, id) => s + (orderIndex.get(id) ?? 0), 0) / aIns.length : orderIndex.get(a.id) ?? 0;
        const bAvg = bIns.length ? bIns.reduce((s, id) => s + (orderIndex.get(id) ?? 0), 0) / bIns.length : orderIndex.get(b.id) ?? 0;
        return aAvg - bAvg;
      });
      syncIndices();
    }
    for (let l = layers.length - 2; l >= 0; l--) {
      layers[l].sort((a, b) => {
        const aOuts = dagOut.get(a.id) ?? [];
        const bOuts = dagOut.get(b.id) ?? [];
        const aAvg = aOuts.length ? aOuts.reduce((s, id) => s + (orderIndex.get(id) ?? 0), 0) / aOuts.length : orderIndex.get(a.id) ?? 0;
        const bAvg = bOuts.length ? bOuts.reduce((s, id) => s + (orderIndex.get(id) ?? 0), 0) / bOuts.length : orderIndex.get(b.id) ?? 0;
        return aAvg - bAvg;
      });
      syncIndices();
    }
  }

  const layerGap = 80;
  const nodeGap = 36;
  const startOrigin = 60;

  // Compute target (x, y) for each top-level node and delta for rigid child translation
  const topDeltas = new Map<string, DiagramPoint>();

  if (direction === 'LR') {
    // Compute layer widths & max column height to center each column vertically
    const colHeights = layers.map(col =>
      col.reduce((sum, n) => sum + n.height, 0) + Math.max(0, col.length - 1) * nodeGap
    );
    const maxColHeight = Math.max(0, ...colHeights);

    let cursorX = startOrigin;
    layers.forEach((col, colIdx) => {
      const colWidth = Math.max(0, ...col.map(n => n.width));
      let cursorY = startOrigin + Math.round((maxColHeight - colHeights[colIdx]) / 2);
      for (const node of col) {
        const nx = snapToGrid(cursorX + (colWidth - node.width) / 2);
        const ny = snapToGrid(cursorY);
        topDeltas.set(node.id, { x: nx - node.x, y: ny - node.y });
        cursorY += node.height + nodeGap;
      }
      cursorX += colWidth + layerGap;
    });
  } else {
    const rowWidths = layers.map(row =>
      row.reduce((sum, n) => sum + n.width, 0) + Math.max(0, row.length - 1) * nodeGap
    );
    const maxRowWidth = Math.max(0, ...rowWidths);

    let cursorY = startOrigin;
    layers.forEach((row, rowIdx) => {
      const rowHeight = Math.max(0, ...row.map(n => n.height));
      let cursorX = startOrigin + Math.round((maxRowWidth - rowWidths[rowIdx]) / 2);
      for (const node of row) {
        const nx = snapToGrid(cursorX);
        const ny = snapToGrid(cursorY + (rowHeight - node.height) / 2);
        topDeltas.set(node.id, { x: nx - node.x, y: ny - node.y });
        cursorX += node.width + nodeGap;
      }
      cursorY += rowHeight + layerGap;
    });
  }

  const nextNodes = page.nodes.map(node => {
    const topId = resolveTopAncestor(node.id);
    const delta = topId ? topDeltas.get(topId) : undefined;
    if (!delta) return node;
    return {
      ...node,
      x: snapToGrid(node.x + delta.x),
      y: snapToGrid(node.y + delta.y),
    };
  });

  // Clear stale waypoints & force clean directional ports so routed edges stay crisp
  const nextEdges = page.edges.map(edge => ({
    ...edge,
    waypoints: [],
    sourcePort: undefined,
    targetPort: undefined,
  }));

  return {
    ...page,
    nodes: nextNodes,
    edges: nextEdges,
    dirty: true,
  };
}
