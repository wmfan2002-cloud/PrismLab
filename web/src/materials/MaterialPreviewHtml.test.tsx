import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { Blob as NodeBlob } from 'node:buffer';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { fileMaterial } from '../test/materialFixtures';
import MaterialPreview from './MaterialPreview';

const SAFE_HTML = `<!doctype html>
<html>
<head><meta charset="utf-8"><style>body{margin:0;font:13px/1.5 sans-serif}</style></head>
<body><h1>Ablation Chart</h1><a href="https://example.test/paper">Paper</a></body>
</html>`;

const RENDER_ID = '0123456789abcdef0123456789abcdef';
const SANDBOX_URL = `/sandbox/html/${RENDER_ID}`;
const RESOLVED_SANDBOX_URL = () => new URL(SANDBOX_URL, window.location.origin).href;

function htmlMaterial(
  html: string,
  overrides: {
    fileName?: string;
    mediaType?: string;
    preview?: 'text' | 'download';
    title?: string;
  } = {},
) {
  const bytes = new TextEncoder().encode(html).length;
  return fileMaterial({
    material_id: 'material-html-chart',
    title: overrides.title ?? '消融实验交互图',
    content: {
      media_type: overrides.mediaType ?? 'text/html',
      byte_length: String(bytes),
      file_name: overrides.fileName ?? 'ablation.html',
      source_path: `results/${overrides.fileName ?? 'ablation.html'}`,
      external_url: null,
      preview: overrides.preview ?? 'text',
      text: null,
    },
  });
}

function postFromFrame(iframe: HTMLIFrameElement, data: unknown, origin = 'null') {
  const event = new MessageEvent('message', {
    data,
    origin,
    source: iframe.contentWindow,
  });
  act(() => {
    window.dispatchEvent(event);
  });
}

beforeEach(() => {
  vi.stubGlobal('Blob', NodeBlob);
  vi.stubGlobal(
    'URL',
    Object.assign(URL, {
      createObjectURL: vi.fn(() => 'blob:material-html-test'),
      revokeObjectURL: vi.fn(),
    }),
  );
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('MaterialPreview · HTML Sandbox (F1 / E3-3)', () => {
  it('publishes an .html material to the root sandbox route and mounts an isolated iframe with zero inline style', async () => {
    const transport = vi.fn<typeof fetch>(async (input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      if (url === '/api/v1/html-sandbox') {
        expect(init?.method).toBe('POST');
        expect((init?.headers as Record<string, string>)?.Authorization).toBe('Bearer secret-token');
        const payload = JSON.parse(String(init?.body)) as { html: string; title?: string };
        expect(payload).toEqual({ html: SAFE_HTML, title: '消融实验交互图' });
        return new Response(
          JSON.stringify({
            render_id: RENDER_ID,
            url: SANDBOX_URL,
            bytes: new TextEncoder().encode(SAFE_HTML).length,
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      throw new Error(`Unexpected fetch URL: ${url}`);
    });

    // Conversation-scoped client must still post to root /api/v1/html-sandbox, never a conversation path.
    const api = new ApiClient('secret-token', transport).forConversation('p', 'conv-1');
    const readContent = vi
      .spyOn(api, 'materialContent')
      .mockResolvedValue(await new Response(SAFE_HTML, { headers: { 'Content-Type': 'text/html' } }).blob());
    const publishSpy = vi.spyOn(api, 'publishHtmlSandbox');
    const value = htmlMaterial(SAFE_HTML);

    const { container } = render(
      <MaterialPreview
        api={api}
        projectId="p"
        material={value}
        connected
        onFailure={vi.fn()}
        showEvidence={false}
      />,
    );

    const iframe = (await screen.findByTitle('消融实验交互图')) as HTMLIFrameElement;
    expect(iframe.tagName).toBe('IFRAME');
    await waitFor(() => expect(iframe).toHaveAttribute('src', RESOLVED_SANDBOX_URL()));
    expect(iframe).toHaveAttribute('sandbox', 'allow-scripts');
    expect(iframe).toHaveAttribute('referrerpolicy', 'no-referrer');
    expect(container.innerHTML).not.toContain('style=');
    expect(readContent).toHaveBeenCalledTimes(1);
    expect(publishSpy).toHaveBeenCalledTimes(1);
    expect(publishSpy).toHaveBeenCalledWith(SAFE_HTML, '消融实验交互图');
    expect(transport).toHaveBeenCalledWith(
      '/api/v1/html-sandbox',
      expect.objectContaining({ method: 'POST' }),
    );
  });

  it('toggles cleanly between sandbox preview and raw source text', async () => {
    const api = new ApiClient('key');
    vi.spyOn(api, 'materialContent').mockResolvedValue(
      await new Response(SAFE_HTML, { headers: { 'Content-Type': 'text/html' } }).blob(),
    );
    const publishSpy = vi.spyOn(api, 'publishHtmlSandbox').mockResolvedValue({
      render_id: RENDER_ID,
      url: SANDBOX_URL,
      bytes: SAFE_HTML.length,
    });
    const value = htmlMaterial(SAFE_HTML, { fileName: 'chart.htm', mediaType: 'application/octet-stream', preview: 'download' });

    render(
      <MaterialPreview
        api={api}
        projectId="p"
        material={value}
        connected
        onFailure={vi.fn()}
        showEvidence={false}
      />,
    );

    const iframe = await screen.findByTitle('消融实验交互图');
    expect(iframe).toHaveAttribute('src', RESOLVED_SANDBOX_URL());
    expect(screen.getByRole('button', { name: '预览' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: '源文本' })).toHaveAttribute('aria-pressed', 'false');

    fireEvent.click(screen.getByRole('button', { name: '源文本' }));
    expect(screen.queryByTitle('消融实验交互图')).not.toBeInTheDocument();
    expect(screen.getByLabelText('源文本内容').textContent).toBe(SAFE_HTML);
    expect(screen.getByRole('button', { name: '源文本' })).toHaveAttribute('aria-pressed', 'true');

    fireEvent.click(screen.getByRole('button', { name: '预览' }));
    const restored = await screen.findByTitle('消融实验交互图');
    expect(restored).toHaveAttribute('src', RESOLVED_SANDBOX_URL());
    expect(screen.queryByLabelText('源文本内容')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '预览' })).toHaveAttribute('aria-pressed', 'true');
    expect(publishSpy).toHaveBeenCalledTimes(2);
  });

  it('refuses to publish HTML larger than 512 KiB and shows an honest size-limit notice', async () => {
    const oversizeHtml = `<!doctype html><html><body>${'x'.repeat(524_288)}</body></html>`;
    const api = new ApiClient('key');
    vi.spyOn(api, 'materialContent').mockResolvedValue(
      await new Response(oversizeHtml, { headers: { 'Content-Type': 'text/html' } }).blob(),
    );
    const publishSpy = vi.spyOn(api, 'publishHtmlSandbox');
    const value = htmlMaterial(oversizeHtml);

    const { container } = render(
      <MaterialPreview
        api={api}
        projectId="p"
        material={value}
        connected
        onFailure={vi.fn()}
        showEvidence={false}
      />,
    );

    expect(
      await screen.findByText('此 HTML 文件超过 512 KiB 沙箱上限，请切换源文本或下载查看。'),
    ).toBeVisible();
    expect(publishSpy).not.toHaveBeenCalled();
    expect(container.querySelector('iframe')).toBeNull();

    // Switching to raw source still works and reports the 512 KiB preview slice honestly.
    fireEvent.click(screen.getByRole('button', { name: '源文本' }));
    expect(screen.getByLabelText('源文本内容').textContent).toBe(oversizeHtml.slice(0, 524_288));
    expect(screen.getByText(/仅预览前 512 KiB/)).toBeVisible();
  });

  it('opens only safe credential-free http(s) links after explicit parent confirmation via window.open', async () => {
    const api = new ApiClient('key');
    vi.spyOn(api, 'materialContent').mockResolvedValue(
      await new Response(SAFE_HTML, { headers: { 'Content-Type': 'text/html' } }).blob(),
    );
    vi.spyOn(api, 'publishHtmlSandbox').mockResolvedValue({
      render_id: RENDER_ID,
      url: SANDBOX_URL,
      bytes: SAFE_HTML.length,
    });
    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);
    const value = htmlMaterial(SAFE_HTML);

    render(
      <MaterialPreview
        api={api}
        projectId="p"
        material={value}
        connected
        onFailure={vi.fn()}
        showEvidence={false}
      />,
    );

    const iframe = (await screen.findByTitle('消融实验交互图')) as HTMLIFrameElement;

    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'https://example.test/paper?id=42' });
    expect(openSpy).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '打开外部链接' }));
    expect(openSpy).toHaveBeenCalledTimes(1);
    expect(openSpy).toHaveBeenLastCalledWith(
      'https://example.test/paper?id=42',
      '_blank',
      'noopener,noreferrer',
    );

    postFromFrame(iframe, { type: 'prismlab.html-link', href: 'http://example.test/appendix' });
    expect(openSpy).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: '打开外部链接' }));
    expect(openSpy).toHaveBeenCalledTimes(2);
    expect(openSpy).toHaveBeenLastCalledWith(
      'http://example.test/appendix',
      '_blank',
      'noopener,noreferrer',
    );

    for (const unsafeHref of [
      'javascript:alert(1)',
      'file:///C:/Users/lenovo/.ssh/id_rsa',
      'data:text/html,<script>alert(1)</script>',
      'blob:https://example.test/123',
      'https://user:secret@example.test/private',
      'https://example.test/page#token=secret',
      `${window.location.origin}/api/v1/projects`,
      'ftp://example.test/file',
    ]) {
      postFromFrame(iframe, { type: 'prismlab.html-link', href: unsafeHref });
    }
    expect(screen.queryByRole('region', { name: '外部链接确认' })).not.toBeInTheDocument();
    expect(openSpy).toHaveBeenCalledTimes(2);
  });
});
