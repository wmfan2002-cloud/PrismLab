/**
 * Sandboxed HTML output frame (F1 / E3-3).
 *
 * Agent-produced pages are frozen into the Lab's `/sandbox/html/<renderId>` route and embedded in an
 * opaque-origin iframe. The app page keeps `script-src 'self'; style-src 'self'`, so nothing here may
 * carry an inline `style` attribute or an embedded stylesheet: the frame is sized by
 * `[data-height-step='<n>']` rules in `html-render-frame.css`.
 *
 * The frame can only report two things over `postMessage`: a measured content height and an external
 * link the reader asked to open. Everything else, including a page that navigates itself, terminates
 * the render.
 */
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, ChevronDown, ChevronRight, ExternalLink, ShieldCheck } from 'lucide-react';
import { getRuntimeConnection, resolveSandboxUrl, useRuntimeConnection } from '../runtimeConnection';
import { Button, ErrorDetail, errorDetail } from '../ui';
import {
  sanitizeExternalHttpUrl,
  snapHtmlFrameHeight,
  validateSandboxedHtml,
  type HtmlGuardFinding,
} from './htmlRenderGuard';

export type HtmlRenderFrameProps = {
  title: string;
  /** Pre-published `/sandbox/html/<id>` URL (when already frozen by server). */
  sandboxUrl?: string | null;
  /** Raw HTML to statically validate and optionally publish via `onPublish`. */
  html?: string | null;
  /** Publishes validated HTML to `POST /api/v1/html-sandbox` and returns the `/sandbox/html/<id>` URL. */
  onPublish?: (html: string, title: string) => Promise<{ url: string; renderId?: string }>;
  /** Invoked when sandboxed page requests opening an external http(s) link via postMessage. */
  onOpenExternalLink?: (href: string) => void;
  /** Optional initial height hint in px (snapped via `snapHtmlFrameHeight`). */
  initialHeight?: number;
  className?: string;
};

/** Height used before the page reports its own content size. */
const DEFAULT_INITIAL_HEIGHT = 320;

/** Minimum interval between accepted external-link confirmation updates from the sandboxed frame. */
const LINK_REQUEST_COOLDOWN_MS = 300;

type PendingExternalLink = {
  href: string;
  origin: string;
};

/**
 * Normalize a frame source via `resolveSandboxUrl` so `/sandbox/html/<id>` resolves cleanly
 * against the active backend origin (e.g. `http://127.0.0.1:<port>` in Desktop mode) while
 * rejecting arbitrary URLs, `data:`, `javascript:`, `blob:`, path traversal, or mismatched origins.
 */
export function sandboxDocumentUrl(
  value: string | null | undefined,
  apiOriginOverride?: string,
): string | null {
  if (typeof value !== 'string') return null;
  const trimmed = value.trim();
  return resolveSandboxUrl(trimmed, apiOriginOverride);
}

/**
 * Normalize a page-requested external link: only credential-free `http:`/`https:` URLs without
 * control characters, `#token=`/`&token=` fragments, or PrismLab's own origins survive.
 */
export function externalHttpHref(value: string): string | null {
  const ownWindowOrigin =
    typeof window !== 'undefined' && typeof window.location?.origin === 'string'
      ? window.location.origin
      : null;
  const ownApiOrigin = getRuntimeConnection().apiOrigin || null;
  return sanitizeExternalHttpUrl(value, {
    forbiddenOrigins: [ownWindowOrigin, ownApiOrigin],
  });
}

type HtmlMessage = { type?: unknown; height?: unknown; href?: unknown };

export default function HtmlRenderFrame({
  title,
  sandboxUrl = null,
  html = null,
  onPublish,
  onOpenExternalLink,
  initialHeight,
  className,
}: HtmlRenderFrameProps) {
  const report = useMemo(
    () => (typeof html === 'string' && html.trim().length > 0 ? validateSandboxedHtml(html) : null),
    [html],
  );
  const blocking = useMemo<HtmlGuardFinding[]>(
    () => (report?.findings ?? []).filter((finding) => finding.severity === 'error'),
    [report],
  );
  const warnings = useMemo<HtmlGuardFinding[]>(
    () => (report?.findings ?? []).filter((finding) => finding.severity === 'warning'),
    [report],
  );

  const { apiOrigin } = useRuntimeConnection();

  const hasDirectUrl = typeof sandboxUrl === 'string' && sandboxUrl.trim().length > 0;
  const directUrl = hasDirectUrl ? sandboxDocumentUrl(sandboxUrl, apiOrigin) : null;
  const invalidDirectUrl = hasDirectUrl && directUrl === null;
  const blocked = report !== null && !report.ok;

  const [resolvedUrl, setResolvedUrl] = useState<string | null>(directUrl);
  const [publishing, setPublishing] = useState(false);
  const [publishError, setPublishError] = useState<{ summary: string; detail?: string } | null>(null);
  const [escaped, setEscaped] = useState(false);
  const [ready, setReady] = useState(false);
  const [heightStep, setHeightStep] = useState(
    () => snapHtmlFrameHeight(initialHeight ?? DEFAULT_INITIAL_HEIGHT).step,
  );
  const [warningsOpen, setWarningsOpen] = useState(false);
  const [pendingExternalLink, setPendingExternalLink] = useState<PendingExternalLink | null>(null);

  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const loadedUrlRef = useRef<string | null>(null);
  const prevResolvedUrlRef = useRef<string | null>(directUrl);
  const publishRef = useRef(onPublish);
  const titleRef = useRef(title);
  const publishedHtmlRef = useRef<string | null>(null);
  const openLinkRef = useRef(onOpenExternalLink);
  const apiOriginRef = useRef(apiOrigin);
  const pendingLinkRef = useRef<PendingExternalLink | null>(null);
  const lastLinkRequestAtRef = useRef<number | null>(null);
  const warningsId = useId();
  const hasPublishHandler = Boolean(onPublish);

  useEffect(() => {
    publishRef.current = onPublish;
    titleRef.current = title;
    openLinkRef.current = onOpenExternalLink;
    apiOriginRef.current = apiOrigin;
  }, [apiOrigin, onOpenExternalLink, onPublish, title]);

  // Publish at most once per (html, sandboxUrl) pair; a prop change or unmount voids the answer.
  useEffect(() => {
    if (hasDirectUrl) {
      publishedHtmlRef.current = null;
      setResolvedUrl(directUrl);
      setPublishing(false);
      setPublishError(null);
      return;
    }
    setPublishError(null);
    if (blocked || report === null || html === null || !hasPublishHandler) {
      // Nothing publishable is on screen any more: a later copy of the same HTML must publish again.
      publishedHtmlRef.current = null;
      setResolvedUrl(null);
      setPublishing(false);
      return;
    }
    // The frozen document, not its label, is what gets published: a new title never re-freezes it.
    if (publishedHtmlRef.current === html) {
      setPublishing(false);
      return;
    }
    setResolvedUrl(null);
    const publish = publishRef.current;
    if (!publish) {
      setPublishing(false);
      return;
    }
    let cancelled = false;
    setPublishing(true);
    void publish(html, titleRef.current)
      .then((result) => {
        if (cancelled) return;
        const normalized = sandboxDocumentUrl(result.url, apiOriginRef.current);
        if (normalized === null) {
          setPublishError({ summary: '发布接口返回的地址不在沙箱路由内，没有嵌入。' });
          return;
        }
        publishedHtmlRef.current = html;
        setResolvedUrl(normalized);
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setPublishError({ summary: '发布到沙箱失败，请刷新后重试。', detail: errorDetail(error) });
      })
      .finally(() => {
        if (!cancelled) setPublishing(false);
      });
    return () => {
      cancelled = true;
    };
  }, [blocked, directUrl, hasDirectUrl, hasPublishHandler, html, report]);

  // A new source is a new document: forget the previous load and start at the height hint again.
  // Run synchronously on commit so a newly mounted iframe posting immediately never races a
  // delayed passive effect that would clear its pending link or height update.
  useLayoutEffect(() => {
    const previous = prevResolvedUrlRef.current;
    prevResolvedUrlRef.current = resolvedUrl;
    if (previous === resolvedUrl) return;
    loadedUrlRef.current = null;
    pendingLinkRef.current = null;
    lastLinkRequestAtRef.current = null;
    setPendingExternalLink(null);
    setEscaped(false);
    setReady(false);
    setHeightStep(snapHtmlFrameHeight(initialHeight ?? DEFAULT_INITIAL_HEIGHT).step);
  }, [resolvedUrl]);

  const handleLoad = useCallback(() => {
    const url = resolvedUrl;
    if (url === null) return;
    if (loadedUrlRef.current === url) {
      // A second load of the same source means the page navigated itself out of its document.
      pendingLinkRef.current = null;
      lastLinkRequestAtRef.current = null;
      setPendingExternalLink(null);
      setEscaped(true);
      setReady(false);
      return;
    }
    loadedUrlRef.current = url;
    setReady(true);
  }, [resolvedUrl]);

  const confirmPendingLink = useCallback(() => {
    const current = pendingLinkRef.current;
    if (!current) return;
    pendingLinkRef.current = null;
    lastLinkRequestAtRef.current = null;
    setPendingExternalLink(null);
    const safe = externalHttpHref(current.href);
    if (safe !== null) openLinkRef.current?.(safe);
  }, []);

  const dismissPendingLink = useCallback(() => {
    pendingLinkRef.current = null;
    lastLinkRequestAtRef.current = Date.now();
    setPendingExternalLink(null);
  }, []);

  useEffect(() => {
    const handleMessage = (event: MessageEvent) => {
      if (escaped) return;
      const frameWindow = iframeRef.current?.contentWindow;
      // The opaque-origin document is the only legitimate sender; origin alone proves nothing.
      if (!frameWindow || event.source !== frameWindow) return;
      if (event.origin !== 'null') return;
      const data = event.data as HtmlMessage | null;
      if (typeof data !== 'object' || data === null) return;

      if (data.type === 'prismlab.html-height' && typeof data.height === 'number') {
        const measured = data.height;
        setHeightStep((current) => snapHtmlFrameHeight(measured, current).step);
        return;
      }
      if (data.type === 'prismlab.html-link' && typeof data.href === 'string') {
        const href = externalHttpHref(data.href);
        if (href === null) return;
        if (pendingLinkRef.current?.href === href) return;
        const now = Date.now();
        if (
          lastLinkRequestAtRef.current !== null &&
          now - lastLinkRequestAtRef.current < LINK_REQUEST_COOLDOWN_MS
        ) {
          return;
        }
        let origin: string;
        try {
          origin = new URL(href).origin;
        } catch {
          return;
        }
        const next: PendingExternalLink = { href, origin };
        pendingLinkRef.current = next;
        lastLinkRequestAtRef.current = now;
        setPendingExternalLink(next);
      }
    };
    window.addEventListener('message', handleMessage);
    return () => window.removeEventListener('message', handleMessage);
  }, [escaped]);

  return (
    <section className={className ? `html-render ${className}` : 'html-render'}>
      <div className="html-render-head">
        <span className="html-render-title">{title}</span>
        <div className="html-render-head-actions">
          {warnings.length > 0 ? (
            <button
              type="button"
              className="html-render-toggle"
              aria-expanded={warningsOpen}
              aria-controls={warningsId}
              onClick={() => setWarningsOpen((open) => !open)}
            >
              {warningsOpen ? (
                <ChevronDown size={12} aria-hidden />
              ) : (
                <ChevronRight size={12} aria-hidden />
              )}
              <span>{`提醒 ${warnings.length}`}</span>
            </button>
          ) : null}
          <span className="html-render-badge">
            <ShieldCheck size={11} aria-hidden />
            沙箱只读
          </span>
        </div>
      </div>

      {warningsOpen && warnings.length > 0 ? (
        <ul className="html-render-warnings" id={warningsId}>
          {warnings.map((issue, index) => (
            <li className="html-render-warning" key={`${issue.code}-${index}`}>
              <span className="html-render-warning-message">{issue.message}</span>
              {issue.evidence ? (
                <code className="html-render-evidence">{issue.evidence}</code>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}

      {!blocked &&
      !invalidDirectUrl &&
      publishError === null &&
      !escaped &&
      resolvedUrl !== null &&
      pendingExternalLink !== null ? (
        <div
          className="html-render-alert flex items-center justify-between gap-2 border-b border-border/60"
          role="region"
          aria-label="外部链接确认"
        >
          <ExternalLink size={14} aria-hidden />
          <div className="min-w-0 flex-1 flex flex-col gap-0.5">
            <p className="m-0 text-xs text-foreground">
              <span>沙箱页面请求打开外部站点 </span>
              <strong>{pendingExternalLink.origin}</strong>
            </p>
            <code className="html-render-evidence block" title={pendingExternalLink.href}>
              {pendingExternalLink.href}
            </code>
          </div>
          <div className="button-row shrink-0">
            <Button size="sm" variant="primary" onClick={confirmPendingLink}>
              打开外部链接
            </Button>
            <Button size="sm" variant="quiet" onClick={dismissPendingLink}>
              取消
            </Button>
          </div>
        </div>
      ) : null}

      <div className="html-render-body">
        {blocked ? (
          <div className="html-render-diagnostic">
            <p className="html-render-diagnostic-lead">
              {`未通过静态检查（${blocking.length} 项阻断），修复后才会渲染。`}
            </p>
            <ul className="html-render-diagnostic-list">
              {blocking.map((issue, index) => (
                <li className="html-render-diagnostic-item" key={`${issue.code}-${index}`}>
                  <code className="html-render-diagnostic-code">{issue.code}</code>
                  <span className="html-render-diagnostic-message">{issue.message}</span>
                  {issue.evidence ? (
                    <code className="html-render-evidence">{issue.evidence}</code>
                  ) : null}
                </li>
              ))}
            </ul>
          </div>
        ) : invalidDirectUrl ? (
          <div className="html-render-alert">
            <AlertTriangle size={14} aria-hidden />
            <p>渲染地址不在沙箱路由内，没有嵌入。</p>
          </div>
        ) : publishError !== null ? (
          <div className="html-render-alert" role="alert">
            <AlertTriangle size={14} aria-hidden />
            <p>{publishError.summary}</p>
            <ErrorDetail text={publishError.detail} summary={publishError.summary} />
          </div>
        ) : escaped ? (
          <div className="html-render-alert" role="alert">
            <AlertTriangle size={14} aria-hidden />
            <p>渲染已终止：页面加载后自行跳转到了别的地址。</p>
          </div>
        ) : resolvedUrl !== null ? (
          <>
            {ready ? null : (
              <div className="html-render-loading">
                <span className="html-render-loading-bar" aria-hidden />
                <p className="html-render-note">正在渲染页面…</p>
              </div>
            )}
            <iframe
              ref={iframeRef}
              className="html-render-frame"
              sandbox="allow-scripts"
              referrerPolicy="no-referrer"
              data-height-step={String(heightStep)}
              src={resolvedUrl}
              title={title}
              onLoad={handleLoad}
            />
          </>
        ) : (
          <p className="html-render-note">
            {publishing ? '正在发布到沙箱…' : '这份 HTML 还没有可渲染的沙箱地址。'}
          </p>
        )}
      </div>
    </section>
  );
}
