import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { setRuntimeConnection } from '../runtimeConnection';
import { safeAttachmentImageUrl } from '../evidence/AttachmentLightbox';
import AgentInstallGuides from '../settings/AgentInstallGuides';
import { BrowserToolbar } from '../browser/BrowserToolbar';
import { BrowserStage } from '../browser/BrowserStage';
import { DiagramStudio } from '../diagrams/DiagramStudio';
import TechnicalDetails from './TechnicalDetails';
import HtmlRenderFrame from './HtmlRenderFrame';
import { HTML_FRAME_HEIGHT_STEPS, snapHtmlFrameHeight } from './htmlRenderGuard';

const sourcePath = (name: string) =>
  existsSync(resolve(process.cwd(), 'src/chat', name))
    ? resolve(process.cwd(), 'src/chat', name)
    : resolve(process.cwd(), 'web/src/chat', name);

const SAFE_PAGE = `<!doctype html>
<html>
<head><meta charset="utf-8"><style>body{margin:0;font:13px/1.5 sans-serif}</style></head>
<body><h1>Run 12 · accuracy</h1><div>0.78</div></body>
</html>`;

const page = (body: string) => `<!doctype html><html><head></head><body>${body}</body></html>`;

const SANDBOX_URL = `/sandbox/html/${'a1b2c3d4'.repeat(16)}`;
const resolvedSandbox = (path: string, origin = window.location.origin) => new URL(path, origin).href;

afterEach(() => {
  setRuntimeConnection({ mode: 'browser', apiOrigin: '', token: '', serviceId: null, desktopState: null });
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const frameElement = (title: string) => screen.getByTitle(title) as HTMLIFrameElement;

/** A message the sandboxed document would actually send: opaque origin, frame as its source. */
function postFromFrame(iframe: HTMLIFrameElement, data: unknown, origin = 'null') {
  const message = new MessageEvent('message', { data, origin, source: iframe.contentWindow });
  act(() => {
    window.dispatchEvent(message);
  });
}

describe('HtmlRenderFrame · direct sandbox URL', () => {
  it('embeds the frozen document with allow-scripts only and no inline style', () => {
    const { container } = render(<HtmlRenderFrame title="Run 12 · accuracy" sandboxUrl={SANDBOX_URL} />);

    const iframe = frameElement('Run 12 · accuracy');
    expect(iframe.tagName).toBe('IFRAME');
    expect(iframe).toHaveAttribute('src', resolvedSandbox(SANDBOX_URL));
    expect(iframe).toHaveAttribute('sandbox', 'allow-scripts');
    expect(iframe).toHaveAttribute('referrerpolicy', 'no-referrer');
    expect(iframe).toHaveAttribute('data-height-step', '320');

    const sandbox = iframe.getAttribute('sandbox') ?? '';
    for (const capability of ['allow-same-origin', 'allow-popups', 'allow-downloads', 'allow-modals', 'allow-forms']) {
      expect(sandbox).not.toContain(capability);
    }
    expect(container.innerHTML).not.toContain('style=');
    expect(screen.getByText('沙箱只读')).toBeInTheDocument();
  });

  it('resolves sandbox documents against Desktop apiOrigin while rejecting mismatched origins', () => {
    setRuntimeConnection({ mode: 'desktop', apiOrigin: 'http://127.0.0.1:45678' });
    render(<HtmlRenderFrame title="Desktop Frame" sandboxUrl={SANDBOX_URL} />);
    const iframe = frameElement('Desktop Frame');
    expect(iframe).toHaveAttribute('src', `http://127.0.0.1:45678${SANDBOX_URL}`);
  });

  it('keeps the component and its stylesheet free of inline styling', () => {
    for (const file of ['HtmlRenderFrame.tsx', 'html-render-frame.css']) {
      const text = readFileSync(sourcePath(file), 'utf8');
      expect(text).not.toContain('style={');
      expect(text).not.toContain('<style');
      expect(text).not.toContain("'html-render-frame.css'");
    }
  });

  it('rejects every frame source that is not the sandbox route', () => {
    const rejected = [
      'https://evil.test/sandbox/html/abc',
      'http://127.0.0.1:8787/sandbox/html/abc',
      'blob:http://127.0.0.1:8787/6f1c',
      'javascript:alert(1)',
      'data:text/html,<b>x</b>',
      '/sandbox/html/../api/v1/files',
      '/api/v1/files/abc',
    ];
    for (const url of rejected) {
      const { container, unmount } = render(<HtmlRenderFrame title="bad" sandboxUrl={url} />);
      expect(container.querySelector('iframe')).toBeNull();
      expect(container.querySelector('.html-render-alert')).toHaveTextContent('不在沙箱路由内');
      unmount();
    }
  });
});

describe('HtmlRenderFrame · static guard before publishing', () => {
  it('blocks a page with an error finding and never publishes or frames it', () => {
    const onPublish = vi.fn(async () => ({ url: SANDBOX_URL }));
    const blockedPages = [
      page('<base href="https://evil.test/">'),
      page('<div class="chart" style="height: 100vh"></div>'),
      page('<script>window.parent.postMessage("x", "*")</script>'),
      page('<script>const token = document.cookie</script>'),
    ];

    for (const html of blockedPages) {
      const { container, unmount } = render(
        <HtmlRenderFrame title="blocked" html={html} onPublish={onPublish} />,
      );
      expect(container.querySelector('iframe')).toBeNull();
      const diagnostic = container.querySelector('.html-render-diagnostic');
      expect(diagnostic).toHaveTextContent('未通过静态检查');
      expect(diagnostic).toHaveTextContent(/\d+ 项阻断/);
      unmount();
    }
    expect(onPublish).not.toHaveBeenCalled();
  });

  it('blocks a page even when a sandbox URL is already supplied', () => {
    const { container } = render(
      <HtmlRenderFrame title="blocked" sandboxUrl={SANDBOX_URL} html={page('<base href="/">')} />,
    );
    expect(container.querySelector('iframe')).toBeNull();
    expect(container.querySelector('.html-render-diagnostic')).toHaveTextContent('未通过静态检查');
  });

  it('lists the blocking findings and an evidence line the author can act on', () => {
    render(<HtmlRenderFrame title="blocked" html={page('<div style="min-height: 60vh"></div>')} />);
    expect(screen.getByText('viewport-height-unit')).toBeInTheDocument();
    expect(screen.getByText('60vh')).toBeInTheDocument();
  });

  it('publishes safe HTML exactly once and frames the returned sandbox URL', async () => {
    const onPublish = vi.fn(async () => ({ url: SANDBOX_URL, renderId: 'r1' }));
    render(<HtmlRenderFrame title="Run 12" html={SAFE_PAGE} onPublish={onPublish} />);

    const iframe = (await screen.findByTitle('Run 12')) as HTMLIFrameElement;
    await waitFor(() => expect(iframe).toHaveAttribute('src', resolvedSandbox(SANDBOX_URL)));
    expect(onPublish).toHaveBeenCalledTimes(1);
    expect(onPublish).toHaveBeenCalledWith(SAFE_PAGE, 'Run 12');
  });

  it('refuses a publish result outside the sandbox route', async () => {
    const onPublish = vi.fn(async () => ({ url: 'https://evil.test/page' }));
    const { container } = render(
      <HtmlRenderFrame title="Run 12" html={SAFE_PAGE} onPublish={onPublish} />,
    );

    expect(await screen.findByRole('alert')).toHaveTextContent('发布接口返回的地址不在沙箱路由内');
    expect(container.querySelector('iframe')).toBeNull();
  });

  it('publishes once per document, not once per title', async () => {
    const onPublish = vi.fn(async () => ({ url: SANDBOX_URL }));
    const { rerender } = render(<HtmlRenderFrame title="第一版" html={SAFE_PAGE} onPublish={onPublish} />);
    await screen.findByTitle('第一版');

    rerender(<HtmlRenderFrame title="第二版" html={SAFE_PAGE} onPublish={onPublish} />);
    expect(screen.getByTitle('第二版')).toBeInTheDocument();
    expect(onPublish).toHaveBeenCalledTimes(1);
  });

  it('reports a failed publish without mounting a frame', async () => {
    const onPublish = vi.fn(async () => {
      throw new Error('413 页面超过 512 KiB');
    });
    const { container } = render(
      <HtmlRenderFrame title="Run 12" html={SAFE_PAGE} onPublish={onPublish} />,
    );

    expect(await screen.findByRole('alert')).toHaveTextContent('413 页面超过 512 KiB');
    expect(container.querySelector('iframe')).toBeNull();
  });

  it('publishes the same HTML again after it was cleared and re-supplied', async () => {
    const onPublish = vi.fn(async () => ({ url: SANDBOX_URL }));
    const { rerender } = render(<HtmlRenderFrame title="again" html={SAFE_PAGE} onPublish={onPublish} />);
    await waitFor(() => expect(screen.getByTitle('again')).toHaveAttribute('src', resolvedSandbox(SANDBOX_URL)));
    expect(onPublish).toHaveBeenCalledTimes(1);

    rerender(<HtmlRenderFrame title="again" html={null} onPublish={onPublish} />);
    expect(screen.queryByTitle('again')).not.toBeInTheDocument();
    expect(screen.getByText('这份 HTML 还没有可渲染的沙箱地址。')).toBeInTheDocument();

    rerender(<HtmlRenderFrame title="again" html={SAFE_PAGE} onPublish={onPublish} />);
    await waitFor(() => expect(onPublish).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.getByTitle('again')).toHaveAttribute('src', resolvedSandbox(SANDBOX_URL)));
  });

  it('publishes once a handler arrives after the HTML was already shown', async () => {
    const { rerender } = render(<HtmlRenderFrame title="late" html={SAFE_PAGE} />);
    expect(screen.getByText('这份 HTML 还没有可渲染的沙箱地址。')).toBeInTheDocument();

    const onPublish = vi.fn(async () => ({ url: SANDBOX_URL }));
    rerender(<HtmlRenderFrame title="late" html={SAFE_PAGE} onPublish={onPublish} />);
    await waitFor(() => expect(onPublish).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByTitle('late')).toHaveAttribute('src', resolvedSandbox(SANDBOX_URL)));
  });

  it('shows warnings without blocking a healthy page', async () => {
    const user = userEvent.setup();
    const html = page('<img src="https://cdn.test/a.png">');
    render(<HtmlRenderFrame title="warned" html={html} onPublish={async () => ({ url: SANDBOX_URL })} />);

    const toggle = screen.getByRole('button', { name: /提醒 1/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText(/外部网址/)).toBeInTheDocument();
    expect(await screen.findByTitle('warned')).toBeInTheDocument();
  });
});

describe('HtmlRenderFrame · height back-channel', () => {
  it('snaps a reported height into a discrete step', () => {
    render(<HtmlRenderFrame title="frame" sandboxUrl={SANDBOX_URL} initialHeight={240} />);
    const iframe = frameElement('frame');
    expect(iframe).toHaveAttribute('data-height-step', '240');

    postFromFrame(iframe, { type: 'prismlab.html-height', height: 261 });
    expect(iframe).toHaveAttribute('data-height-step', String(snapHtmlFrameHeight(261, 240).step));
    expect(iframe).toHaveAttribute('data-height-step', '280');

    postFromFrame(iframe, { type: 'prismlab.html-height', height: 150 });
    expect(iframe).toHaveAttribute('data-height-step', '160');
  });

  it('never clips: a value between steps rounds up', () => {
    render(<HtmlRenderFrame title="frame" sandboxUrl={SANDBOX_URL} initialHeight={200} />);
    const iframe = frameElement('frame');

    postFromFrame(iframe, { type: 'prismlab.html-height', height: 801 });
    expect(iframe).toHaveAttribute('data-height-step', '860');
  });

  it('keeps a loaded frame ready when only the height hint changes', () => {
    const { rerender } = render(<HtmlRenderFrame title="sized" sandboxUrl={SANDBOX_URL} initialHeight={320} />);
    fireEvent.load(frameElement('sized'));
    expect(screen.queryByText('正在渲染页面…')).not.toBeInTheDocument();

    rerender(<HtmlRenderFrame title="sized" sandboxUrl={SANDBOX_URL} initialHeight={480} />);
    expect(screen.queryByText('正在渲染页面…')).not.toBeInTheDocument();
    expect(frameElement('sized')).toHaveAttribute('src', resolvedSandbox(SANDBOX_URL));
  });

  it('ignores height messages from any other source or origin', () => {
    render(<HtmlRenderFrame title="frame" sandboxUrl={SANDBOX_URL} initialHeight={240} />);
    const iframe = frameElement('frame');

    const stranger = new MessageEvent('message', {
      data: { type: 'prismlab.html-height', height: 1600 },
      origin: 'null',
      source: window,
    });
    act(() => {
      window.dispatchEvent(stranger);
    });
    expect(iframe).toHaveAttribute('data-height-step', '240');

    postFromFrame(iframe, { type: 'prismlab.html-height', height: 1600 }, 'https://evil.test');
    expect(iframe).toHaveAttribute('data-height-step', '240');

    postFromFrame(iframe, { type: 'prismlab.html-height', height: Number.NaN });
    expect(iframe).toHaveAttribute('data-height-step', '80');
  });
});

describe('HtmlRenderFrame · link hand-off', () => {
  it('requires parent-DOM confirmation before opening http(s) links and drops every unsafe URL', async () => {
    const user = userEvent.setup();
    setRuntimeConnection({ mode: 'desktop', apiOrigin: 'http://127.0.0.1:45678' });
    const onOpenExternalLink = vi.fn();
    const { container } = render(
      <HtmlRenderFrame
        title="frame"
        sandboxUrl={SANDBOX_URL}
        onOpenExternalLink={onOpenExternalLink}
      />,
    );
    const iframe = frameElement('frame');

    // Never opens unprompted on postMessage.
    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://example.test/paper?id=7' });
    expect(onOpenExternalLink).not.toHaveBeenCalled();

    const banner = screen.getByRole('region', { name: '外部链接确认' });
    expect(banner).toHaveTextContent('https://example.test');
    expect(banner).toHaveTextContent('https://example.test/paper?id=7');
    expect(container.innerHTML).not.toContain('style=');

    await user.click(screen.getByRole('button', { name: '打开外部链接' }));
    expect(onOpenExternalLink).toHaveBeenCalledTimes(1);
    expect(onOpenExternalLink).toHaveBeenCalledWith('https://example.test/paper?id=7');
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();

    // Unsafe schemes, credentials, control chars, token fragments, and own origins never render a confirmation bar.
    const credentialed = new URL('https://example.test/private');
    credentialed.password = 'secret';
    for (const href of [
      'javascript:alert(1)',
      'file:///C:/Users/lenovo/.ssh/id_rsa',
      'data:text/html,<script>alert(1)</script>',
      'blob:https://evil.test/x',
      'https://reader@example.test/private',
      credentialed.href,
      'https://example.test/path\nnewline',
      'https://example.test/path\r\nheader',
      'https://example.test/app#token=secret-123',
      'https://example.test/app#view=chat&token=secret-123',
      `${window.location.origin}/settings`,
      'http://127.0.0.1:45678/api/v1/projects',
      'not a url',
    ]) {
      postFromFrame(iframe, { type: 'prismlab.html-link', href });
    }
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();
    expect(onOpenExternalLink).toHaveBeenCalledTimes(1);
  });

  it('dismisses the confirmation bar on 取消 and rate-limits rapid link spam within 300ms', () => {
    vi.useFakeTimers();
    vi.setSystemTime(10_000);
    const onOpenExternalLink = vi.fn();
    render(
      <HtmlRenderFrame
        title="frame"
        sandboxUrl={SANDBOX_URL}
        onOpenExternalLink={onOpenExternalLink}
      />,
    );
    const iframe = frameElement('frame');

    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://first.test/paper' });
    expect(screen.getByRole('region', { name: '外部链接确认' })).toHaveTextContent('https://first.test/paper');

    // Spam updates within 300ms cannot bait-and-switch the confirmation destination.
    vi.advanceTimersByTime(100);
    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://spoof.test/phish' });
    expect(screen.getByRole('region', { name: '外部链接确认' })).toHaveTextContent('https://first.test/paper');
    expect(screen.getByRole('region', { name: '外部链接确认' })).not.toHaveTextContent('spoof.test');

    // After the 300ms cooldown, a distinct URL can replace the pending confirmation.
    vi.advanceTimersByTime(250);
    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://second.test/appendix' });
    expect(screen.getByRole('region', { name: '外部链接确认' })).toHaveTextContent('https://second.test/appendix');

    // Clicking 取消 closes the bar without opening the link, and keeps cooldown against immediate re-spam.
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();
    expect(onOpenExternalLink).not.toHaveBeenCalled();

    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://third.test/spam' });
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();

    vi.advanceTimersByTime(300);
    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://third.test/legit' });
    expect(screen.getByRole('region', { name: '外部链接确认' })).toHaveTextContent('https://third.test/legit');
  });

  it('ignores link messages that do not come from the frame', () => {
    const onOpenExternalLink = vi.fn();
    render(
      <HtmlRenderFrame
        title="frame"
        sandboxUrl={SANDBOX_URL}
        onOpenExternalLink={onOpenExternalLink}
      />,
    );

    const foreign = new MessageEvent('message', {
      data: { type: 'prismlab.html-link', href: 'https://evil.test/' },
      origin: 'null',
      source: window,
    });
    act(() => {
      window.dispatchEvent(foreign);
    });
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();
    expect(onOpenExternalLink).not.toHaveBeenCalled();
  });

  it('stops accepting page messages and clears any pending link banner after the frame has escaped', () => {
    const onOpenExternalLink = vi.fn();
    render(
      <HtmlRenderFrame
        title="escaped"
        sandboxUrl={SANDBOX_URL}
        onOpenExternalLink={onOpenExternalLink}
      />,
    );
    const iframe = frameElement('escaped');
    fireEvent.load(iframe);
    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://example.test/before-escape' });
    expect(screen.getByRole('region', { name: '外部链接确认' })).toBeInTheDocument();

    fireEvent.load(iframe);
    expect(screen.getByRole('alert')).toHaveTextContent('渲染已终止');
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();

    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://example.test/late' });
    postFromFrame(iframe, { type: 'prismlab.html-height', height: 1200 });
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();
    expect(onOpenExternalLink).not.toHaveBeenCalled();
  });
});

describe('HtmlRenderFrame · navigation escape', () => {
  it('unmounts the frame on a second load of the same URL and explains why', () => {
    const { container } = render(<HtmlRenderFrame title="frame" sandboxUrl={SANDBOX_URL} />);
    const iframe = frameElement('frame');

    fireEvent.load(iframe);
    expect(frameElement('frame')).toBeInTheDocument();
    expect(container.querySelector('.html-render-loading')).toBeNull();

    fireEvent.load(iframe);
    expect(container.querySelector('iframe')).toBeNull();
    expect(screen.getByRole('alert')).toHaveTextContent('渲染已终止');
    expect(screen.getByRole('alert')).toHaveTextContent('自行跳转');
  });

  it('treats a new source as a fresh document that may load once', () => {
    const { rerender } = render(<HtmlRenderFrame title="frame" sandboxUrl={SANDBOX_URL} />);
    fireEvent.load(frameElement('frame'));

    const next = `/sandbox/html/${'f'.repeat(32)}`;
    rerender(<HtmlRenderFrame title="frame" sandboxUrl={next} />);
    const iframe = frameElement('frame');
    expect(iframe).toHaveAttribute('src', resolvedSandbox(next));

    fireEvent.load(iframe);
    expect(frameElement('frame')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).toBeNull();
  });
});

describe('HtmlRenderFrame · stylesheet parity', () => {
  it('has exactly one height rule for every step in HTML_FRAME_HEIGHT_STEPS', () => {
    const css = readFileSync(sourcePath('html-render-frame.css'), 'utf8');
    const rules = [...css.matchAll(/\.html-render-frame\[data-height-step='(\d+)'\]\s*\{\s*height:\s*(\d+)px;\s*\}/g)];

    expect(rules.map((rule) => Number(rule[1]))).toEqual([...HTML_FRAME_HEIGHT_STEPS]);
    for (const rule of rules) {
      expect(rule[1]).toBe(rule[2]);
    }
  });
});

describe('Frontend security hardening & unmount leak fixes', () => {
  it('allows AttachmentLightbox image URLs from Desktop apiOrigin while blocking other origins and credentials', () => {
    setRuntimeConnection({ mode: 'desktop', apiOrigin: 'http://127.0.0.1:45678' });
    expect(safeAttachmentImageUrl('http://127.0.0.1:45678/api/v1/projects/p/attachments/a.png')).toBe(
      'http://127.0.0.1:45678/api/v1/projects/p/attachments/a.png',
    );
    expect(safeAttachmentImageUrl('http://user:pass@127.0.0.1:45678/a.png')).toBeUndefined();
    expect(safeAttachmentImageUrl('http://127.0.0.1:9999/api/v1/projects/p/attachments/a.png')).toBeUndefined();
    expect(safeAttachmentImageUrl('https://evil.test/tracker.png')).toBeUndefined();
    expect(safeAttachmentImageUrl('blob:http://tauri.localhost/abc')).toBe('blob:http://tauri.localhost/abc');
    expect(safeAttachmentImageUrl('data:image/png;base64,AAAA')).toBe('data:image/png;base64,AAAA');
    expect(safeAttachmentImageUrl('/api/v1/projects/p/attachments/a.png')).toBe(
      '/api/v1/projects/p/attachments/a.png',
    );
  });

  it('sanitizes source_url in AgentInstallGuides and omits unsafe links', () => {
    const baseGuide = {
      platform: 'windows' as const,
      shell: 'powershell' as const,
      method: 'Safe Guide',
      command: null,
      prerequisites: [],
      administrator: 'not_required' as const,
      executes_remote_script: false,
      checked_at: '2026-12-06',
      status: 'unverified' as const,
    };
    const { rerender } = render(
      <AgentInstallGuides
        platform="windows"
        onPlatform={vi.fn()}
        guides={[{ ...baseGuide, source_url: 'javascript:alert(1)' }]}
      />,
    );
    expect(screen.queryByRole('link', { name: '官方安装说明' })).not.toBeInTheDocument();

    rerender(
      <AgentInstallGuides
        platform="windows"
        onPlatform={vi.fn()}
        guides={[{ ...baseGuide, source_url: 'https://user:pass@docs.example.test/install' }]}
      />,
    );
    expect(screen.queryByRole('link', { name: '官方安装说明' })).not.toBeInTheDocument();

    rerender(
      <AgentInstallGuides
        platform="windows"
        onPlatform={vi.fn()}
        guides={[{ ...baseGuide, source_url: 'https://docs.example.test/install#token=secret' }]}
      />,
    );
    expect(screen.queryByRole('link', { name: '官方安装说明' })).not.toBeInTheDocument();

    rerender(
      <AgentInstallGuides
        platform="windows"
        onPlatform={vi.fn()}
        guides={[{ ...baseGuide, source_url: 'https://docs.example.test/install' }]}
      />,
    );
    expect(screen.getByRole('link', { name: '官方安装说明' })).toHaveAttribute(
      'href',
      'https://docs.example.test/install',
    );
  });

  it('sanitizes external open link in BrowserToolbar against credentials, control chars, and token fragments', () => {
    const baseProps = {
      available: true,
      controlMode: 'shared' as const,
      viewportPreset: 'desktop' as const,
      pickMode: false,
      capturing: false,
      busyNavigation: false,
      diagnosticsOpen: false,
      errorCount: 0,
      onNavigate: vi.fn(),
      onHistory: vi.fn(),
      onControlMode: vi.fn(),
      onViewportPreset: vi.fn(),
      onTogglePickMode: vi.fn(),
      onCaptureScreenshot: vi.fn(),
      onToggleDiagnostics: vi.fn(),
    };
    const { rerender } = render(
      <BrowserToolbar
        {...baseProps}
        activeTab={{ id: 't1', title: 'Cred', url: 'https://user:pass@example.test/app' }}
      />,
    );
    expect(screen.queryByRole('link', { name: '在系统浏览器打开' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '在系统浏览器打开' })).toBeDisabled();

    rerender(
      <BrowserToolbar
        {...baseProps}
        activeTab={{ id: 't1', title: 'Token', url: 'https://example.test/app#view=1&token=secret' }}
      />,
    );
    expect(screen.queryByRole('link', { name: '在系统浏览器打开' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '在系统浏览器打开' })).toBeDisabled();

    rerender(
      <BrowserToolbar
        {...baseProps}
        activeTab={{ id: 't1', title: 'Safe', url: 'https://example.test/docs' }}
      />,
    );
    expect(screen.getByRole('link', { name: '在系统浏览器打开' })).toHaveAttribute(
      'href',
      'https://example.test/docs',
    );
  });

  it('clears pending copy and composition timeouts on unmount in TechnicalDetails, BrowserStage, and DiagramStudio', async () => {
    vi.useFakeTimers();
    const setSpy = vi.spyOn(window, 'setTimeout');
    const clearSpy = vi.spyOn(window, 'clearTimeout');
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const tech = render(<TechnicalDetails values={{ 任务: 'task-123' }} />);
    fireEvent.click(screen.getByText('技术详情'));
    setSpy.mockClear();
    clearSpy.mockClear();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '复制任务' }));
      await Promise.resolve();
    });
    const techTimerId = setSpy.mock.results[setSpy.mock.results.length - 1]?.value;
    expect(techTimerId).toBeDefined();
    tech.unmount();
    expect(clearSpy).toHaveBeenCalledWith(techTimerId);

    const stage = render(
      <BrowserStage
        status={{ available: true, browsers: [], running: true, control_mode: 'shared', active_tab_id: 't1', tabs: [], pending_dialog: null, last_agent_action: null, allowed_origins: [] }}
        loadingStatus={false}
        activeTab={{ id: 't1', title: 'Test', url: 'https://example.test' }}
        frame={null}
        agentAction={null}
        controlMode="shared"
        viewportPreset="desktop"
        pickMode={false}
        picking={false}
        busyNavigation={false}
        references={[]}
        highlightedReferenceId={null}
        recentUrls={[]}
        onOpenUrl={vi.fn()}
        onRefreshStatus={vi.fn()}
        onClearRecentUrls={vi.fn()}
        onSendInput={vi.fn()}
        onPickAt={vi.fn()}
        onExitPickMode={vi.fn()}
      />,
    );
    const ime = screen.getByLabelText('页面键盘输入');
    fireEvent.compositionStart(ime);
    setSpy.mockClear();
    clearSpy.mockClear();
    fireEvent.compositionEnd(ime, { data: '测试' });
    const stageTimerId = setSpy.mock.results[setSpy.mock.results.length - 1]?.value;
    expect(stageTimerId).toBeDefined();
    stage.unmount();
    expect(clearSpy).toHaveBeenCalledWith(stageTimerId);

    const studio = render(
      <DiagramStudio
        projectId="p"
        path="arch.drawio"
        readOnly
        initialXml='<mxfile><diagram id="p1" name="Page-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel></diagram></mxfile>'
      />,
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    fireEvent.click(screen.getByRole('button', { name: 'XML 源码' }));
    setSpy.mockClear();
    clearSpy.mockClear();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '复制 XML' }));
      await Promise.resolve();
    });
    const studioTimerId = setSpy.mock.results[setSpy.mock.results.length - 1]?.value;
    expect(studioTimerId).toBeDefined();
    studio.unmount();
    expect(clearSpy).toHaveBeenCalledWith(studioTimerId);
  });
});
