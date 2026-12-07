import {
  buildShapeGeometry,
  computeEdgeRoute,
  estimateTextWidth,
  getNodeLabelBox,
  getPageBounds,
  isContainerShape,
  resolveEdgeColors,
  resolveNodeColors,
  wrapLabelLines,
} from './geometry';
import { escapeXmlAttr, serializeDrawioXml } from './mxCodec';
import type { ArrowKind, DiagramDocument, DiagramNode, DiagramPage, ThemeMode } from './types';

function sanitizeFilename(filename: string, ext: string): string {
  const base = filename
    .split(/[\\/]/)
    .pop()
    ?.replace(/\.(drawio|xml|svg|png)$/i, '')
    .trim();
  const safe = (base || 'diagram').replace(/[<>:"/\\|?*\x00-\x1f]/g, '_');
  return `${safe}.${ext}`;
}

function triggerBlobDownload(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = filename;
  anchor.rel = 'noopener';
  document.body.appendChild(anchor);
  anchor.click();
  document.body.removeChild(anchor);
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function markerKey(kind: ArrowKind, position: 'start' | 'end', color: string): string {
  const safeColor = color.replace(/[^a-zA-Z0-9]/g, '');
  return `ds-arrow-${kind}-${position}-${safeColor}`;
}

function buildMarkerSvg(kind: ArrowKind, position: 'start' | 'end', color: string): string {
  if (kind === 'none') return '';
  const id = markerKey(kind, position, color);
  const c = escapeXmlAttr(color);
  const isStart = position === 'start';

  switch (kind) {
    case 'classic':
      return isStart
        ? `<marker id="${id}" viewBox="0 0 12 10" refX="1" refY="5" markerWidth="9" markerHeight="7.5" orient="auto" markerUnits="strokeWidth"><path d="M 11 1 L 1 5 L 11 9 L 8.2 5 Z" fill="${c}" /></marker>`
        : `<marker id="${id}" viewBox="0 0 12 10" refX="11" refY="5" markerWidth="9" markerHeight="7.5" orient="auto" markerUnits="strokeWidth"><path d="M 1 1 L 11 5 L 1 9 L 3.8 5 Z" fill="${c}" /></marker>`;
    case 'block':
      return isStart
        ? `<marker id="${id}" viewBox="0 0 10 10" refX="1" refY="5" markerWidth="8" markerHeight="8" orient="auto" markerUnits="strokeWidth"><path d="M 9 1 L 1 5 L 9 9 Z" fill="${c}" /></marker>`
        : `<marker id="${id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" orient="auto" markerUnits="strokeWidth"><path d="M 1 1 L 9 5 L 1 9 Z" fill="${c}" /></marker>`;
    case 'open':
      return isStart
        ? `<marker id="${id}" viewBox="0 0 12 10" refX="2" refY="5" markerWidth="9" markerHeight="8" orient="auto" markerUnits="strokeWidth"><path d="M 10 1.5 L 2 5 L 10 8.5" fill="none" stroke="${c}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></marker>`
        : `<marker id="${id}" viewBox="0 0 12 10" refX="10" refY="5" markerWidth="9" markerHeight="8" orient="auto" markerUnits="strokeWidth"><path d="M 2 1.5 L 10 5 L 2 8.5" fill="none" stroke="${c}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></marker>`;
    case 'diamond':
      return `<marker id="${id}" viewBox="0 0 12 10" refX="${isStart ? '1' : '11'}" refY="5" markerWidth="9" markerHeight="8" orient="auto" markerUnits="strokeWidth"><path d="M 1 5 L 6 1 L 11 5 L 6 9 Z" fill="${c}" /></marker>`;
    case 'oval':
      return `<marker id="${id}" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="7" markerHeight="7" orient="auto" markerUnits="strokeWidth"><circle cx="5" cy="5" r="3.4" fill="${c}" /></marker>`;
  }
}

function renderNodeSvg(node: DiagramNode, theme: ThemeMode): string {
  const colors = resolveNodeColors(node, theme);
  const spec = buildShapeGeometry(node.shape, node.width, node.height, node.swimlaneStartSize);
  const strokeWidth = node.strokeWidth ?? 1.5;
  const dashAttr = node.dashed ? ' stroke-dasharray="6 4"' : '';
  const opacityAttr = node.opacity !== undefined && node.opacity < 100 ? ` opacity="${(node.opacity / 100).toFixed(2)}"` : '';
  const fillAttr = escapeXmlAttr(colors.fill);
  const strokeAttr = escapeXmlAttr(colors.stroke);

  const parts: string[] = [];
  parts.push(`<g transform="translate(${+node.x.toFixed(2)} ${+node.y.toFixed(2)})"${opacityAttr}>`);

  if (spec.kind === 'rect') {
    const rx = spec.rx ?? 0;
    parts.push(
      `  <rect x="0" y="0" width="${+node.width.toFixed(2)}" height="${+node.height.toFixed(2)}" rx="${rx}" ry="${rx}" fill="${fillAttr}" stroke="${strokeAttr}" stroke-width="${strokeWidth}"${dashAttr} />`
    );
  } else if (spec.kind === 'ellipse') {
    const rx = +(node.width / 2).toFixed(2);
    const ry = +(node.height / 2).toFixed(2);
    parts.push(
      `  <ellipse cx="${rx}" cy="${ry}" rx="${rx}" ry="${ry}" fill="${fillAttr}" stroke="${strokeAttr}" stroke-width="${strokeWidth}"${dashAttr} />`
    );
  } else if (spec.kind === 'cylinder' && spec.cylinder) {
    const c = spec.cylinder;
    parts.push(
      `  <path d="${c.bodyD}" fill="${fillAttr}" stroke="${strokeAttr}" stroke-width="${strokeWidth}"${dashAttr} />`
    );
    parts.push(
      `  <ellipse cx="${+c.topCx.toFixed(2)}" cy="${+c.topCy.toFixed(2)}" rx="${+c.topRx.toFixed(2)}" ry="${+c.topRy.toFixed(2)}" fill="${escapeXmlAttr(colors.headerFill)}" stroke="${strokeAttr}" stroke-width="${strokeWidth}"${dashAttr} />`
    );
  } else if (spec.kind === 'actor' && spec.actor) {
    const a = spec.actor;
    parts.push(
      `  <circle cx="${+a.headCx.toFixed(2)}" cy="${+a.headCy.toFixed(2)}" r="${+a.headR.toFixed(2)}" fill="${fillAttr}" stroke="${strokeAttr}" stroke-width="${strokeWidth}" />`
    );
    parts.push(
      `  <path d="${a.bodyD}" fill="none" stroke="${strokeAttr}" stroke-width="${strokeWidth}" stroke-linecap="round" stroke-linejoin="round"${dashAttr} />`
    );
  } else if (spec.kind === 'swimlane' && spec.swimlane) {
    const r = spec.rx ?? 6;
    parts.push(
      `  <rect x="0" y="0" width="${+node.width.toFixed(2)}" height="${+node.height.toFixed(2)}" rx="${r}" ry="${r}" fill="${fillAttr}" stroke="${strokeAttr}" stroke-width="${strokeWidth}"${dashAttr} />`
    );
    parts.push(
      `  <path d="${spec.swimlane.headerPathD}" fill="${escapeXmlAttr(colors.headerFill)}" stroke="none" />`
    );
    parts.push(
      `  <path d="${spec.swimlane.dividerD}" fill="none" stroke="${strokeAttr}" stroke-width="${strokeWidth}" />`
    );
  } else if (spec.kind === 'note' && spec.d) {
    parts.push(
      `  <path d="${spec.d}" fill="${fillAttr}" stroke="${strokeAttr}" stroke-width="${strokeWidth}" stroke-linejoin="round"${dashAttr} />`
    );
    for (const sec of spec.secondaryPaths ?? []) {
      parts.push(
        `  <path d="${sec.d}" fill="${escapeXmlAttr(colors.headerFill)}" stroke="${strokeAttr}" stroke-width="${strokeWidth}" stroke-linejoin="round" />`
      );
    }
  } else if (spec.d) {
    parts.push(
      `  <path d="${spec.d}" fill="${fillAttr}" stroke="${strokeAttr}" stroke-width="${strokeWidth}" stroke-linejoin="round"${dashAttr} />`
    );
  }

  // Render crisp multiline text with <tspan> — zero <foreignObject>
  if (node.label.trim()) {
    const box = getNodeLabelBox(node);
    const fontSize = node.fontSize ?? (node.shape === 'swimlane' || node.shape === 'container' ? 13 : 13);
    const fontWeight = (node.fontStyle ?? 0) & 1 || node.shape === 'swimlane' || node.shape === 'container' ? '600' : '500';
    const fontStyle = (node.fontStyle ?? 0) & 2 ? 'italic' : 'normal';
    const lines = wrapLabelLines(node.label, box.width, fontSize);
    const lineHeight = Math.round(fontSize * 1.35);
    const totalTextH = lines.length * lineHeight;

    let startY: number;
    if (box.valign === 'top') {
      startY = box.y + fontSize;
    } else if (box.valign === 'bottom') {
      startY = box.y + fontSize;
    } else {
      startY = box.y + (box.height - totalTextH) / 2 + fontSize * 0.85;
    }

    const align = node.align ?? (node.shape === 'container' ? 'left' : 'center');
    const anchor = align === 'left' ? 'start' : align === 'right' ? 'end' : 'middle';
    const textX =
      align === 'left'
        ? box.x + 2
        : align === 'right'
          ? box.x + box.width - 2
          : box.x + box.width / 2;

    parts.push(
      `  <text x="${+textX.toFixed(2)}" y="${+startY.toFixed(2)}" fill="${escapeXmlAttr(colors.font)}" font-family="-apple-system, BlinkMacSystemFont, 'Segoe UI', 'PingFang SC', 'Microsoft YaHei', sans-serif" font-size="${fontSize}" font-weight="${fontWeight}" font-style="${fontStyle}" text-anchor="${anchor}">`
    );
    lines.forEach((line, idx) => {
      const dy = idx === 0 ? 0 : lineHeight;
      parts.push(`    <tspan x="${+textX.toFixed(2)}" dy="${dy}">${escapeXmlAttr(line || ' ')}</tspan>`);
    });
    parts.push('  </text>');
  }

  parts.push('</g>');
  return parts.join('\n');
}

/**
 * Builds a 100% standalone, CSP-safe SVG document with presentation attributes only,
 * `<defs>` arrowhead markers, theme-matched background, and zero `<foreignObject>`.
 */
export function buildStandaloneSvg(page: DiagramPage, theme: ThemeMode = 'light'): string {
  const padding = 36;
  const bounds = getPageBounds(page);
  const minX = bounds ? Math.floor(bounds.x - padding) : 0;
  const minY = bounds ? Math.floor(bounds.y - padding) : 0;
  const width = bounds ? Math.ceil(bounds.width + padding * 2) : 640;
  const height = bounds ? Math.ceil(bounds.height + padding * 2) : 400;

  const bgColor = theme === 'dark' ? '#15171b' : '#ffffff';
  const nodeMap = new Map(page.nodes.map(n => [n.id, n]));

  // Collect all unique marker definitions needed by edges
  const markerMap = new Map<string, string>();
  const routedEdges = page.edges
    .map(edge => {
      const route = computeEdgeRoute(edge, nodeMap);
      if (!route) return null;
      const colors = resolveEdgeColors(edge, theme);
      if (edge.startArrow !== 'none') {
        const key = markerKey(edge.startArrow, 'start', colors.stroke);
        if (!markerMap.has(key)) {
          markerMap.set(key, buildMarkerSvg(edge.startArrow, 'start', colors.stroke));
        }
      }
      if (edge.endArrow !== 'none') {
        const key = markerKey(edge.endArrow, 'end', colors.stroke);
        if (!markerMap.has(key)) {
          markerMap.set(key, buildMarkerSvg(edge.endArrow, 'end', colors.stroke));
        }
      }
      return { edge, route, colors };
    })
    .filter((item): item is NonNullable<typeof item> => item !== null);

  const containers = page.nodes.filter(n => isContainerShape(n.shape));
  const regularNodes = page.nodes.filter(n => !isContainerShape(n.shape));

  const svgLines: string[] = [];
  svgLines.push(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${minX} ${minY} ${width} ${height}">`
  );
  if (markerMap.size > 0) {
    svgLines.push('  <defs>');
    for (const def of markerMap.values()) {
      svgLines.push(`    ${def}`);
    }
    svgLines.push('  </defs>');
  }

  // Solid theme-matched canvas backdrop
  svgLines.push(`  <rect x="${minX}" y="${minY}" width="${width}" height="${height}" fill="${bgColor}" />`);

  // Layer 1: Containers & Swimlanes
  for (const node of containers) {
    svgLines.push(renderNodeSvg(node, theme));
  }

  // Layer 2: Edges & pill-backed labels
  for (const { edge, route, colors } of routedEdges) {
    const sw = edge.strokeWidth ?? 1.5;
    const dashAttr = edge.dashed ? ' stroke-dasharray="6 4"' : '';
    const startAttr =
      edge.startArrow !== 'none'
        ? ` marker-start="url(#${markerKey(edge.startArrow, 'start', colors.stroke)})"`
        : '';
    const endAttr =
      edge.endArrow !== 'none'
        ? ` marker-end="url(#${markerKey(edge.endArrow, 'end', colors.stroke)})"`
        : '';

    svgLines.push(
      `  <path d="${route.pathD}" fill="none" stroke="${escapeXmlAttr(colors.stroke)}" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round"${dashAttr}${startAttr}${endAttr} />`
    );

    if (edge.label.trim()) {
      const fontSize = edge.fontSize ?? 12;
      const lines = edge.label.replace(/\r\n?/g, '\n').split('\n');
      const maxLineW = Math.max(...lines.map(l => estimateTextWidth(l, fontSize)), 24);
      const lineHeight = Math.round(fontSize * 1.35);
      const pillW = Math.ceil(maxLineW + 14);
      const pillH = Math.ceil(lines.length * lineHeight + 8);
      const px = +(route.labelPoint.x - pillW / 2).toFixed(2);
      const py = +(route.labelPoint.y - pillH / 2).toFixed(2);
      const textStartY = +(route.labelPoint.y - ((lines.length - 1) * lineHeight) / 2 + fontSize * 0.35).toFixed(2);

      svgLines.push(
        `  <rect x="${px}" y="${py}" width="${pillW}" height="${pillH}" rx="6" ry="6" fill="${colors.labelBg}" stroke="${colors.labelBorder}" stroke-width="1" />`
      );
      svgLines.push(
        `  <text x="${+route.labelPoint.x.toFixed(2)}" y="${textStartY}" fill="${escapeXmlAttr(colors.font)}" font-family="-apple-system, BlinkMacSystemFont, 'Segoe UI', 'PingFang SC', 'Microsoft YaHei', sans-serif" font-size="${fontSize}" font-weight="500" text-anchor="middle">`
      );
      lines.forEach((line, idx) => {
        svgLines.push(
          `    <tspan x="${+route.labelPoint.x.toFixed(2)}" dy="${idx === 0 ? 0 : lineHeight}">${escapeXmlAttr(line || ' ')}</tspan>`
        );
      });
      svgLines.push('  </text>');
    }
  }

  // Layer 3: Regular Nodes
  for (const node of regularNodes) {
    svgLines.push(renderNodeSvg(node, theme));
  }

  svgLines.push('</svg>');
  return svgLines.join('\n');
}

export function exportDrawioFile(doc: DiagramDocument, filename: string): void {
  const xml = serializeDrawioXml(doc);
  const blob = new Blob([xml], { type: 'application/xml;charset=utf-8' });
  triggerBlobDownload(blob, sanitizeFilename(filename, 'drawio'));
}

export function exportSvgFile(page: DiagramPage, filename: string, theme: ThemeMode = 'light'): void {
  const svg = buildStandaloneSvg(page, theme);
  const blob = new Blob([svg], { type: 'image/svg+xml;charset=utf-8' });
  triggerBlobDownload(blob, sanitizeFilename(filename, 'svg'));
}

/**
 * Rasterizes the standalone CSP-safe SVG on an offscreen `<canvas>` at 2× DPR and downloads a crisp `.png`.
 */
export async function exportPngFile(
  page: DiagramPage,
  filename: string,
  theme: ThemeMode = 'light',
  dpr = 2
): Promise<void> {
  const svg = buildStandaloneSvg(page, theme);
  const widthMatch = /\bwidth="(\d+)"/.exec(svg);
  const heightMatch = /\bheight="(\d+)"/.exec(svg);
  const width = widthMatch ? Number(widthMatch[1]) : 640;
  const height = heightMatch ? Number(heightMatch[1]) : 400;

  const svgBlob = new Blob([svg], { type: 'image/svg+xml;charset=utf-8' });
  const svgUrl = URL.createObjectURL(svgBlob);

  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const image = new Image();
      image.decoding = 'async';
      image.onload = () => resolve(image);
      image.onerror = () => reject(new Error('无法将图表栅格化为 PNG 图像。'));
      image.src = svgUrl;
    });

    const scale = Math.max(1, Math.min(4, dpr));
    const canvas = document.createElement('canvas');
    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      throw new Error('当前浏览器无法初始化 2D Canvas 上下文。');
    }
    ctx.scale(scale, scale);
    ctx.drawImage(img, 0, 0, width, height);

    const pngBlob = await new Promise<Blob>((resolve, reject) => {
      canvas.toBlob(blob => {
        if (blob) resolve(blob);
        else reject(new Error('PNG 导出失败。'));
      }, 'image/png');
    });

    triggerBlobDownload(pngBlob, sanitizeFilename(filename, 'png'));
  } finally {
    URL.revokeObjectURL(svgUrl);
  }
}
