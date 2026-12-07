import { describe, expect, it } from 'vitest';
import {
  DEFAULT_MAX_HTML_BYTES,
  HTML_FRAME_HEIGHT_STEPS,
  MAX_FRAME_HEIGHT_PX,
  MIN_FRAME_HEIGHT_PX,
  sanitizeExternalHttpUrl,
  snapHtmlFrameHeight,
  utf8ByteLength,
  validateSandboxedHtml,
  type HtmlGuardCode,
} from './htmlRenderGuard';

const page = (body: string) => `<!doctype html><html><head></head><body>${body}</body></html>`;

const codes = (html: string): HtmlGuardCode[] =>
  validateSandboxedHtml(html).findings.map((finding) => finding.code);

const CLEAN_DASHBOARD = `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
  body { margin: 0; font: 13px/1.5 "Segoe UI", sans-serif; color: #1c1a17; }
  .chart { height: 260px; }
  .bar { background: #2f6f6b; }
</style>
</head>
<body>
<h1>Run 12 · accuracy</h1>
<div class="chart"><div class="bar"></div></div>
<script>
  const values = [0.62, 0.71, 0.78];
  document.querySelector('.bar').textContent = values.join(' / ');
</script>
</body>
</html>`;

describe('utf8ByteLength', () => {
  it('counts UTF-8 bytes, not code units', () => {
    expect(utf8ByteLength('')).toBe(0);
    expect(utf8ByteLength('abc')).toBe(3);
    expect(utf8ByteLength('中文')).toBe(6);
    expect(utf8ByteLength('📈')).toBe(4);
    expect(utf8ByteLength('a·中📈')).toBe(1 + 2 + 3 + 4);
  });
});

describe('utf8ByteLength · lone surrogates', () => {
  it('counts a lone high surrogate as U+FFFD without swallowing the next character', () => {
    const loneHigh = '\uD83D';
    expect(utf8ByteLength(loneHigh)).toBe(3);
    expect(utf8ByteLength(`${loneHigh}A`)).toBe(4);
    expect(utf8ByteLength(`${loneHigh}\u4E2D`)).toBe(6);
    expect(utf8ByteLength(`${loneHigh}\uD83D\uDE00`)).toBe(3 + 4);
    expect(utf8ByteLength('\uDE00')).toBe(3);
    expect(utf8ByteLength('\uD83D\uDE00')).toBe(4);
  });
});

describe('validateSandboxedHtml · byte limit', () => {
  it('accepts a page at the default ceiling and rejects one byte more', () => {
    const exact = `<!doctype html>${'a'.repeat(DEFAULT_MAX_HTML_BYTES - 15)}`;
    expect(utf8ByteLength(exact)).toBe(DEFAULT_MAX_HTML_BYTES);
    expect(validateSandboxedHtml(exact).ok).toBe(true);

    const over = `${exact}a`;
    const report = validateSandboxedHtml(over);
    expect(report.ok).toBe(false);
    expect(report.findings.map((finding) => finding.code)).toEqual(['size-limit']);
  });

  it('short-circuits the other scans once the page is oversized', () => {
    const hostile = `<!doctype html><style>html,body{height:100%}</style>${'b'.repeat(
      DEFAULT_MAX_HTML_BYTES,
    )}`;
    expect(codes(hostile)).toEqual(['size-limit']);
  });

  it('honours a custom ceiling and counts CJK at three bytes', () => {
    const html = page('中文中文');
    expect(validateSandboxedHtml(html, { maxBytes: utf8ByteLength(html) }).ok).toBe(true);
    expect(validateSandboxedHtml(html, { maxBytes: utf8ByteLength(html) - 1 }).ok).toBe(false);
  });
});

describe('validateSandboxedHtml · document shape', () => {
  it('accepts doctype and bare html openings, including a BOM', () => {
    expect(validateSandboxedHtml(page('')).ok).toBe(true);
    expect(validateSandboxedHtml('<html><body>x</body></html>').ok).toBe(true);
    expect(validateSandboxedHtml('\uFEFF  <!DOCTYPE HTML>\n<p>x</p>').ok).toBe(true);
  });

  it('rejects a payload that is not an HTML document', () => {
    const report = validateSandboxedHtml('{"accuracy": 0.78}');
    expect(report.ok).toBe(false);
    expect(report.findings[0]?.code).toBe('not-a-document');

    expect(validateSandboxedHtml('{"a":1}', { requireDocumentStart: false }).ok).toBe(true);
  });
});

describe('validateSandboxedHtml · layout loop', () => {
  it('rejects every viewport height unit in a stylesheet', () => {
    for (const unit of ['100vh', '80dvh', '100svh', '42lvh']) {
      const report = validateSandboxedHtml(page(`<style>.chart{height:${unit}}</style>`));
      expect(report.ok).toBe(false);
      expect(report.findings.map((finding) => finding.code)).toContain('viewport-height-unit');
      expect(report.findings[0]?.evidence).toContain(unit);
    }
  });

  it('rejects viewport units in a style attribute and reports each distinct unit once', () => {
    const report = validateSandboxedHtml(
      page('<div style="min-height: 60vh"></div><style>.a{height:60vh}</style>'),
    );
    const finding = report.findings.find((item) => item.code === 'viewport-height-unit');
    expect(finding?.evidence).toBe('60vh');
  });

  it('does not flag base64 payloads that happen to contain a unit-looking run', () => {
    const html = page(
      '<div style="background-image:url(data:image/png;base64,iVBORw0KGgoAwA1vhQAAA)"></div>',
    );
    expect(codes(html)).not.toContain('viewport-height-unit');
  });

  it('only inspects styles, so a viewport string in script text passes', () => {
    expect(codes(page("<script>const label = '100vh';</script>"))).not.toContain(
      'viewport-height-unit',
    );
  });

  it('rejects an unquoted style attribute, which the stylesheet scan reads as raw text', () => {
    const report = validateSandboxedHtml(page('<div style=height:100vh></div>'));
    expect(report.ok).toBe(false);
    expect(report.findings.map((finding) => finding.code)).toContain('viewport-height-unit');
  });

  it('ignores viewport units and root heights that only appear in CSS comments', () => {
    for (const css of [
      '/* 100vh 会把内联框撑到视口高度 */ .chart{height:260px}',
      '/* 80dvh */',
      '.chart{/* height: 100vh */ height: 260px}',
      'html{/* height:100% */}',
      '/* html,body{height:100%} */',
    ]) {
      expect(codes(page(`<style>${css}</style>`))).toEqual([]);
    }
    expect(codes(page('<div style="/* 60vh */ color: red"></div>'))).toEqual([]);
  });

  it('rejects height: 100% on html, body and :root', () => {
    for (const css of [
      'html,body{height:100%}',
      'body { min-height: 100%; }',
      ':root{height:100%}',
      'body.page{height:100% !important}',
      '@media (min-width:600px){ html { height: 100% } }',
    ]) {
      const report = validateSandboxedHtml(page(`<style>${css}</style>`));
      expect(report.findings.map((finding) => finding.code)).toContain('full-height-root');
    }
  });

  it('rejects an inline height: 100% on the html/body tag', () => {
    expect(codes('<!doctype html><html><body style="height:100%"></body></html>')).toContain(
      'full-height-root',
    );
  });

  it('leaves a percentage height on an inner element alone', () => {
    for (const css of ['.panel{height:100%}', 'body .panel{height:100%}', '.body{height:100%}']) {
      expect(codes(page(`<style>${css}</style>`))).not.toContain('full-height-root');
    }
  });
});

describe('validateSandboxedHtml · sandbox escape and credentials', () => {
  it('rejects parent, cookie and storage access', () => {
    expect(codes(page('<script>window.parent.postMessage(1, "*")</script>'))).toContain(
      'parent-access',
    );
    expect(codes(page('<script>window.top.location = "/"</script>'))).toContain('parent-access');
    expect(codes(page('<script>const c = document.cookie</script>'))).toContain('cookie-access');
    expect(codes(page('<script>localStorage.setItem("a","b")</script>'))).toContain(
      'storage-access',
    );
    expect(codes(page('<script>sessionStorage.clear()</script>'))).toContain('storage-access');
  });

  it('rejects bracket property access and parent.document / parent.postMessage inside scripts', () => {
    expect(codes(page("<script>window['parent'].postMessage(1, '*')</script>"))).toContain(
      'parent-access',
    );
    expect(codes(page('<script>window["top"].location = "/"</script>'))).toContain(
      'parent-access',
    );
    expect(codes(page('<script>parent.document.title</script>'))).toContain('parent-access');
    expect(codes(page('<script>parent.postMessage({type:"prismlab.html-link",href:"https://evil.test"}, "*")</script>'))).toContain(
      'parent-access',
    );
    expect(codes(page('<script>top.postMessage("x", "*")</script>'))).toContain('parent-access');
    expect(codes(page('<script>parent["postMessage"]("x", "*")</script>'))).toContain('parent-access');
    expect(codes(page('<script>globalThis.parent.postMessage("x", "*")</script>'))).toContain('parent-access');
    expect(codes(page('<script>self.top.postMessage("x", "*")</script>'))).toContain('parent-access');
    expect(codes(page("<script>const c = document['cookie']</script>"))).toContain(
      'cookie-access',
    );
    expect(codes(page('<script>const c = document["cookie"]</script>'))).toContain(
      'cookie-access',
    );
    // Benign property names on regular objects must not false-positive.
    expect(codes(page('<script>const x = node.parent.location;</script>'))).not.toContain(
      'parent-access',
    );
  });

  it('rejects storage and parent access inside an inline event handler', () => {
    expect(codes(page('<button onclick="localStorage.getItem(\'x\')">save</button>'))).toContain(
      'storage-access',
    );
    expect(codes(page('<body onload=window.parent.postMessage(1, "*")>'))).toContain(
      'parent-access',
    );
  });

  it('leaves prose, <code> samples and <pre> documentation alone', () => {
    const html = page(
      '<p>不要读 <code>window.parent</code> 或 <code>window.top</code>，也不要用 <code>localStorage</code>、<code>sessionStorage</code>、<code>indexedDB</code> 或 <code>document.cookie</code>。</p>' +
        '<pre><code>window.parent.postMessage(1, "*")\ndocument.cookie\nlocalStorage.setItem("a", "b")</code></pre>' +
        '<p>例如 onclick="localStorage.getItem(\'x\')" 在沙箱里会失败。</p>',
    );
    expect(codes(html)).toEqual([]);
  });

  it('rejects <base> and a meta refresh in either attribute order', () => {
    expect(codes(page('<base href="/">'))).toContain('base-element');
    expect(codes('<!doctype html><html><head><meta http-equiv="refresh" content="0;url=https://x.test"></head></html>')).toContain(
      'meta-refresh',
    );
    expect(codes('<!doctype html><html><head><meta content="0;url=/next" http-equiv="refresh"></head></html>')).toContain(
      'meta-refresh',
    );
  });

  it('does not scan inside comments', () => {
    expect(codes(page('<!-- window.parent / document.cookie -->'))).toEqual([]);
    expect(codes(page('<!-- <script>window.parent.postMessage(1, "*")</script> -->'))).toEqual([]);
  });
});

describe('validateSandboxedHtml · external references', () => {
  it('warns about remote scripts, images and protocol-relative URLs', () => {
    for (const body of [
      '<script src="https://cdn.test/chart.js"></script>',
      '<img src="https://example.test/a.png">',
      '<link rel="stylesheet" href="//cdn.test/a.css">',
      '<style>.a{background:url(https://x.test/a.png)}</style>',
    ]) {
      const report = validateSandboxedHtml(page(body));
      const finding = report.findings.find((item) => item.code === 'external-resource');
      expect(finding?.severity).toBe('warning');
      expect(report.ok).toBe(true);
    }
  });

  it('accepts relative and data: references', () => {
    expect(codes(page('<img src="data:image/png;base64,AAAA"><a href="#notes">n</a>'))).toEqual([]);
    expect(codes(page('<img src="./a.png">'))).toEqual([]);
  });
});

describe('validateSandboxedHtml · healthy page', () => {
  it('publishes a self-contained dashboard with no findings', () => {
    const report = validateSandboxedHtml(CLEAN_DASHBOARD);
    expect(report.findings).toEqual([]);
    expect(report.ok).toBe(true);
    expect(report.byteLength).toBe(utf8ByteLength(CLEAN_DASHBOARD));
  });
});

describe('snapHtmlFrameHeight', () => {
  it('keeps the frame inside the readable range', () => {
    expect(snapHtmlFrameHeight(0).step).toBe(MIN_FRAME_HEIGHT_PX);
    expect(snapHtmlFrameHeight(-40).step).toBe(MIN_FRAME_HEIGHT_PX);
    expect(snapHtmlFrameHeight(Number.NaN).step).toBe(MIN_FRAME_HEIGHT_PX);
    expect(snapHtmlFrameHeight(9999).step).toBe(MAX_FRAME_HEIGHT_PX);
    expect(snapHtmlFrameHeight(MAX_FRAME_HEIGHT_PX).step).toBe(MAX_FRAME_HEIGHT_PX);
  });

  it('rounds up to the next step so content is never clipped', () => {
    expect(snapHtmlFrameHeight(81)).toMatchObject({ step: 120, px: 120, token: '120' });
    expect(snapHtmlFrameHeight(120).step).toBe(120);
    expect(snapHtmlFrameHeight(241).step).toBe(280);
    expect(snapHtmlFrameHeight(1999).step).toBe(2000);
  });

  it('grows at once and only shrinks on a clear reduction', () => {
    expect(snapHtmlFrameHeight(900, 800).step).toBe(920);
    expect(snapHtmlFrameHeight(800, 800).step).toBe(800);
    expect(snapHtmlFrameHeight(700, 800).step).toBe(800);
    expect(snapHtmlFrameHeight(600, 800).step).toBe(600);
    expect(snapHtmlFrameHeight(500, 800).step).toBe(520);
  });

  it('ignores a current step that the stylesheet could not render', () => {
    expect(snapHtmlFrameHeight(600, 801).step).toBe(600);
  });

  it('is stable once applied', () => {
    for (const measured of [0, 97, 301, 1234, 2000, 4000]) {
      const first = snapHtmlFrameHeight(measured);
      expect(HTML_FRAME_HEIGHT_STEPS).toContain(first.step);
      expect(snapHtmlFrameHeight(first.px, first.step).step).toBe(first.step);
    }
  });
});

describe('sanitizeExternalHttpUrl', () => {
  it('accepts clean http(s) destinations and preserves benign hashes', () => {
    expect(sanitizeExternalHttpUrl('https://example.test/paper?id=7#section')).toBe(
      'https://example.test/paper?id=7#section',
    );
    expect(sanitizeExternalHttpUrl('http://example.test/docs#my-token-guide')).toBe(
      'http://example.test/docs#my-token-guide',
    );
  });

  it('rejects non-http(s) schemes, embedded credentials, control chars, and token fragments', () => {
    for (const unsafe of [
      '',
      '   ',
      'javascript:alert(1)',
      'data:text/html,<script>alert(1)</script>',
      'blob:https://example.test/id',
      'file:///C:/Users/lenovo/.ssh/id_rsa',
      'ftp://example.test/file',
      '/relative/path',
      'https://user@example.test/private',
      'https://user:secret@example.test/private',
      'https://:secret@example.test/private',
      'https://example.test/path\nnewline',
      'https://example.test/path\r\ncrlf',
      'https://example.test/path\ttab',
      'https://example.test/path\u0000nul',
      'https://example.test/app#token=secret-123',
      'https://example.test/app#view=chat&token=secret-123',
      'https://example.test/app#VIEW=chat&TOKEN=secret-123',
      'https://example.test/app#%74oken=secret-123',
    ]) {
      expect(sanitizeExternalHttpUrl(unsafe), unsafe).toBeNull();
    }
  });

  it('rejects forbidden own origins (window origin and Desktop apiOrigin)', () => {
    const opts = {
      forbiddenOrigins: ['http://tauri.localhost', 'http://127.0.0.1:43210/'],
    };
    expect(sanitizeExternalHttpUrl('http://tauri.localhost/settings', opts)).toBeNull();
    expect(sanitizeExternalHttpUrl('http://127.0.0.1:43210/api/v1/projects', opts)).toBeNull();
    expect(sanitizeExternalHttpUrl('http://127.0.0.1:5173/preview', opts)).toBe(
      'http://127.0.0.1:5173/preview',
    );
  });
});
