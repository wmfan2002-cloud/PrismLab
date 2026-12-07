import DOMPurify from 'dompurify';

const TAGS = ['svg', 'g', 'defs', 'title', 'desc', 'path', 'rect', 'circle', 'ellipse', 'line', 'polyline', 'polygon', 'text', 'tspan', 'textPath', 'use', 'symbol', 'marker', 'clipPath', 'mask', 'linearGradient', 'radialGradient', 'stop', 'pattern', 'filter', 'feBlend', 'feColorMatrix', 'feComponentTransfer', 'feComposite', 'feConvolveMatrix', 'feDiffuseLighting', 'feDisplacementMap', 'feDistantLight', 'feDropShadow', 'feFlood', 'feFuncA', 'feFuncB', 'feFuncG', 'feFuncR', 'feGaussianBlur', 'feMerge', 'feMergeNode', 'feMorphology', 'feOffset', 'fePointLight', 'feSpecularLighting', 'feSpotLight', 'feTile', 'feTurbulence', 'style'];
const ATTRS = ['xmlns', 'xmlns:xlink', 'viewBox', 'preserveAspectRatio', 'width', 'height', 'x', 'y', 'x1', 'x2', 'y1', 'y2', 'cx', 'cy', 'r', 'rx', 'ry', 'd', 'points', 'dx', 'dy', 'id', 'class', 'style', 'transform', 'fill', 'fill-opacity', 'fill-rule', 'stroke', 'stroke-width', 'stroke-opacity', 'stroke-dasharray', 'stroke-dashoffset', 'stroke-linecap', 'stroke-linejoin', 'stroke-miterlimit', 'opacity', 'color', 'font-family', 'font-size', 'font-weight', 'font-style', 'text-anchor', 'dominant-baseline', 'alignment-baseline', 'textLength', 'lengthAdjust', 'writing-mode', 'clip-path', 'clip-rule', 'mask', 'filter', 'marker-start', 'marker-mid', 'marker-end', 'markerWidth', 'markerHeight', 'markerUnits', 'refX', 'refY', 'orient', 'offset', 'stop-color', 'stop-opacity', 'gradientUnits', 'gradientTransform', 'spreadMethod', 'patternUnits', 'patternContentUnits', 'patternTransform', 'filterUnits', 'primitiveUnits', 'in', 'in2', 'result', 'stdDeviation', 'type', 'values', 'mode', 'operator', 'k1', 'k2', 'k3', 'k4', 'flood-color', 'flood-opacity', 'href', 'xlink:href', 'role', 'aria-label', 'aria-labelledby'];
const CSS_PROPERTIES = new Set(['fill', 'fill-opacity', 'fill-rule', 'stroke', 'stroke-width', 'stroke-opacity', 'stroke-dasharray', 'stroke-dashoffset', 'stroke-linecap', 'stroke-linejoin', 'stroke-miterlimit', 'opacity', 'color', 'background-color', 'font-family', 'font-size', 'font-weight', 'font-style', 'text-anchor', 'dominant-baseline', 'alignment-baseline', 'text-decoration', 'paint-order', 'visibility', 'display', 'transform', 'transform-origin', 'filter', 'clip-path', 'clip-rule', 'mask', 'marker-start', 'marker-mid', 'marker-end', 'stop-color', 'stop-opacity', 'flood-color', 'flood-opacity']);
const fragment = /^#[A-Za-z_][\w:.-]*$/;

/** Paint references may point to a local gradient/marker only. CSS escapes and at-rules cannot hide a fetch. */
function safeCssValue(value: string) {
  if (/[\\@]|expression\s*\(|(?:image|image-set|var)\s*\(/i.test(value)) return false;
  const cleaned = value.replace(/\/\*[\s\S]*?\*\//g, '');
  for (const match of cleaned.matchAll(/url\s*\(([^)]*)\)/gi)) if (!fragment.test(match[1].trim().replace(/^(['"])(.*)\1$/, '$2'))) return false;
  return !/(?:https?:|data:|javascript:|file:|\/\/)/i.test(cleaned);
}
function declarations(style: CSSStyleDeclaration) {
  const values: string[] = [];
  for (let index = 0; index < style.length; index++) { const name = style.item(index); const value = style.getPropertyValue(name); if (CSS_PROPERTIES.has(name) && safeCssValue(value)) values.push(`${name}:${value}`); }
  return values.join(';');
}
function safeStyleText(text: string) {
  if (/\\/.test(text)) return '';
  const sheet = new CSSStyleSheet(); sheet.replaceSync(text.replace(/@import[^;]*;/gi, ''));
  return [...sheet.cssRules].flatMap(rule => {
    if (!(rule instanceof CSSStyleRule)) return [];
    const value = declarations(rule.style); return value ? [`${rule.selectorText}{${value}}`] : [];
  }).join('\n');
}

/** Produce a self-contained static SVG for an img. Geometry and local defs survive; scripts, links and fetches do not. */
export function sanitizeSvg(source: string): string {
  const clean = DOMPurify.sanitize(source, { ALLOWED_TAGS: TAGS, ALLOWED_ATTR: ATTRS, ALLOW_DATA_ATTR: false, ALLOW_UNKNOWN_PROTOCOLS: false });
  const document = new DOMParser().parseFromString(clean, 'image/svg+xml');
  const root = document.documentElement;
  if (document.querySelector('parsererror') || root.localName !== 'svg') throw new Error('SVG 内容无法解析，请查看源文本或下载文件。');
  for (const element of [root, ...root.querySelectorAll('*')]) {
    if (element.localName.toLowerCase() === 'style') { element.textContent = safeStyleText(element.textContent ?? ''); continue; }
    for (const attribute of [...element.attributes]) {
      if (attribute.localName === 'href' && !fragment.test(attribute.value.trim())) { element.removeAttributeNode(attribute); continue; }
      if (attribute.name === 'style') {
        const parser = document.createElementNS('http://www.w3.org/1999/xhtml', 'span') as HTMLElement;
        parser.style.cssText = attribute.value; const value = declarations(parser.style);
        if (value) element.setAttribute('style', value); else element.removeAttribute('style');
      } else if (!safeCssValue(attribute.value) && !attribute.name.startsWith('xmlns')) element.removeAttributeNode(attribute);
    }
  }
  root.setAttribute('xmlns', 'http://www.w3.org/2000/svg');
  const viewBox = root.getAttribute('viewBox')?.trim().split(/[\s,]+/).map(Number);
  if (viewBox?.length === 4 && viewBox.every(Number.isFinite) && viewBox[2] > 0 && viewBox[3] > 0) { root.setAttribute('width', String(viewBox[2])); root.setAttribute('height', String(viewBox[3])); }
  return new XMLSerializer().serializeToString(root);
}
