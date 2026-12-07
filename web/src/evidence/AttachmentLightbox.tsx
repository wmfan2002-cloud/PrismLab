import { useEffect, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, Download, ImageOff, Maximize2, Minimize2, PanelRightOpen, RotateCcw } from 'lucide-react';
import { getRuntimeConnection, useRuntimeConnection } from '../runtimeConnection';
import { Button, Modal, ModalFooter } from '../ui';

export interface LightboxImageItem {
  name: string;
  path?: string;
  src: string;
  bytes?: number;
}

export interface AttachmentLightboxProps {
  images: ReadonlyArray<LightboxImageItem>;
  initialIndex: number;
  open: boolean;
  onClose: () => void;
  onOpenFile?: (path: string) => void;
}

type LightboxZoom = 'fit' | 'actual';

/** Human-readable decimal/binary byte formatting matching attachment badges (`142 KB`, `2.4 MB`). */
export function formatAttachmentBytes(bytes?: number): string {
  if (bytes === undefined || bytes === null || !Number.isFinite(bytes) || bytes < 0) return '';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb >= 100 ? Math.round(kb) : Number(kb.toFixed(1))} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb >= 100 ? Math.round(mb) : Number(mb.toFixed(1))} MB`;
  const gb = mb / 1024;
  return `${gb >= 100 ? Math.round(gb) : Number(gb.toFixed(2))} GB`;
}

/**
 * Only permits CSP-safe image preview URLs (`blob:`, `data:image/...`, same-origin relative `/...`,
 * exact same-origin `http(s):` URLs, or the active Desktop backend `apiOrigin`).
 */
export function safeAttachmentImageUrl(url?: string): string | undefined {
  if (!url) return undefined;
  const trimmed = url.trim();
  if (!trimmed) return undefined;
  if (/^blob:/i.test(trimmed)) return trimmed;
  if (/^data:image\/[a-z0-9.+-]+(?:;[a-z0-9=+-]+)*,/i.test(trimmed)) return trimmed;
  if (/[\u0000-\u001f\u007f]/.test(trimmed)) return undefined;
  if (trimmed.startsWith('/') && !trimmed.startsWith('//')) return trimmed;
  try {
    const windowOrigin =
      typeof window !== 'undefined' && window.location?.origin && window.location.origin !== 'null'
        ? window.location.origin
        : undefined;
    const parsed = windowOrigin ? new URL(trimmed, windowOrigin) : new URL(trimmed);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return undefined;
    if (parsed.username || parsed.password) return undefined;
    if (windowOrigin && parsed.origin === windowOrigin) {
      return parsed.href;
    }
    const apiOrigin = getRuntimeConnection().apiOrigin;
    if (apiOrigin) {
      try {
        const expectedApiOrigin = new URL(apiOrigin).origin;
        if (parsed.origin === expectedApiOrigin) return parsed.href;
      } catch {
        if (parsed.origin === apiOrigin) return parsed.href;
      }
    }
  } catch {
    return undefined;
  }
  return undefined;
}

function downloadImage(src: string, fileName: string) {
  const anchor = document.createElement('a');
  anchor.href = src;
  anchor.download = fileName || 'image';
  anchor.rel = 'noopener';
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
}

/**
 * Accessible image gallery lightbox built on PrismLab's `<Modal>`.
 * Supports keyboard gallery navigation (`←`/`→`, `Home`/`End`, `Escape` via Modal),
 * discrete CSP-safe `data-zoom="fit|actual"` toggle, checkerboard backdrop, and sidebar/download actions.
 */
export function AttachmentLightbox({ images, initialIndex, open, onClose, onOpenFile }: AttachmentLightboxProps) {
  useRuntimeConnection();
  const count = images.length;
  const clampIndex = (value: number) => (count > 0 ? Math.max(0, Math.min(value, count - 1)) : 0);

  const [index, setIndex] = useState(() => clampIndex(initialIndex));
  const [zoom, setZoom] = useState<LightboxZoom>('fit');
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [measured, setMeasured] = useState<{ src: string; width: number; height: number } | null>(null);
  const [retryCount, setRetryCount] = useState(0);
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevInitial, setPrevInitial] = useState(initialIndex);
  const activeThumbRef = useRef<HTMLButtonElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);

  if (open !== prevOpen || (open && initialIndex !== prevInitial)) {
    setPrevOpen(open);
    setPrevInitial(initialIndex);
    if (open) {
      setIndex(clampIndex(initialIndex));
      setZoom('fit');
      setFailedSrc(null);
      setRetryCount(0);
    }
  }

  const safeIndex = clampIndex(index);
  const current = count > 0 ? images[safeIndex] : undefined;
  const currentSrc = safeAttachmentImageUrl(current?.src);
  const loadError = !!currentSrc && failedSrc === currentSrc;
  const dimensions = currentSrc && measured?.src === currentSrc ? measured : null;

  const navigateTo = (nextIndex: number) => {
    setIndex(clampIndex(nextIndex));
    setZoom('fit');
    setFailedSrc(null);
    setRetryCount(0);
  };

  useEffect(() => {
    if (stageRef.current) {
      stageRef.current.scrollTop = 0;
      stageRef.current.scrollLeft = 0;
    }
  }, [currentSrc, safeIndex]);

  useEffect(() => {
    if (!open || count <= 1) return;
    activeThumbRef.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }, [open, count, safeIndex]);

  useEffect(() => {
    if (!open || count <= 1) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
      const target = event.target as HTMLElement | null;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable)) return;
      const dialogs = [...document.querySelectorAll<HTMLElement>('[role="dialog"][aria-modal="true"]')].filter(
        el => !el.hidden && !el.inert,
      );
      const topDialog = dialogs[dialogs.length - 1];
      if (topDialog && !topDialog.classList.contains('attachment-lightbox-modal')) return;
      if (event.key === 'ArrowLeft') {
        event.preventDefault();
        setIndex(previous => Math.max(0, Math.min(previous, count - 1) - 1));
        setZoom('fit');
        setFailedSrc(null);
        setRetryCount(0);
      } else if (event.key === 'ArrowRight') {
        event.preventDefault();
        setIndex(previous => Math.min(count - 1, Math.max(0, previous) + 1));
        setZoom('fit');
        setFailedSrc(null);
        setRetryCount(0);
      } else if (event.key === 'Home') {
        event.preventDefault();
        setIndex(0);
        setZoom('fit');
        setFailedSrc(null);
        setRetryCount(0);
      } else if (event.key === 'End') {
        event.preventDefault();
        setIndex(count - 1);
        setZoom('fit');
        setFailedSrc(null);
        setRetryCount(0);
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [open, count]);

  if (!open || !current) return null;

  const sizeLabel = formatAttachmentBytes(current.bytes);
  const canPrev = safeIndex > 0;
  const canNext = safeIndex < count - 1;
  const showPath = current.path && current.path !== current.name;

  const subtitle = (
    <div className="attachment-lightbox-subtitle">
      <span aria-label={`第 ${safeIndex + 1} 张，共 ${count} 张`}>{safeIndex + 1} / {count}</span>
      {sizeLabel && <span>{sizeLabel}</span>}
      {dimensions && <span>{dimensions.width} × {dimensions.height}</span>}
      {showPath && <span className="attachment-lightbox-path" title={current.path}>{current.path}</span>}
    </div>
  );

  const headerActions = (
    <div className="segmented attachment-lightbox-zoom" role="group" aria-label="缩放模式">
      <button
        type="button"
        aria-pressed={zoom === 'fit'}
        onClick={() => setZoom('fit')}
        disabled={!currentSrc || loadError}
      >
        <Minimize2 size={12} aria-hidden="true" />
        适应窗口
      </button>
      <button
        type="button"
        aria-pressed={zoom === 'actual'}
        onClick={() => setZoom('actual')}
        disabled={!currentSrc || loadError}
      >
        <Maximize2 size={12} aria-hidden="true" />
        100% 原尺寸
      </button>
    </div>
  );

  return (
    <Modal
      title={current.name}
      subtitle={subtitle}
      actions={headerActions}
      onClose={onClose}
      wide
      className="attachment-lightbox-modal"
    >
      <div className="attachment-lightbox-body">
        {count > 1 && (
          <>
            <button
              type="button"
              className="attachment-lightbox-nav prev"
              aria-label="上一张图片"
              title="上一张（←）"
              disabled={!canPrev}
              onClick={() => navigateTo(safeIndex - 1)}
            >
              <ChevronLeft size={20} aria-hidden="true" />
            </button>
            <button
              type="button"
              className="attachment-lightbox-nav next"
              aria-label="下一张图片"
              title="下一张（→）"
              disabled={!canNext}
              onClick={() => navigateTo(safeIndex + 1)}
            >
              <ChevronRight size={20} aria-hidden="true" />
            </button>
          </>
        )}

        <div ref={stageRef} className="attachment-lightbox-stage" data-zoom={zoom}>
          {currentSrc && !loadError ? (
            <img
              key={`${currentSrc}:${retryCount}`}
              className="attachment-lightbox-img"
              src={currentSrc}
              alt={current.name}
              onClick={() => setZoom(mode => (mode === 'fit' ? 'actual' : 'fit'))}
              onLoad={event => {
                const img = event.currentTarget;
                if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                  setMeasured({ src: currentSrc, width: img.naturalWidth, height: img.naturalHeight });
                }
              }}
              onError={() => setFailedSrc(currentSrc)}
            />
          ) : (
            <div className="attachment-lightbox-fallback" role="status">
              <ImageOff size={24} aria-hidden="true" />
              <span>{currentSrc ? '图片暂时无法显示。' : '图片预览地址不可用。'}</span>
              {currentSrc && (
                <Button
                  size="sm"
                  variant="secondary"
                  icon={<RotateCcw size={14} aria-hidden="true" />}
                  onClick={() => {
                    setFailedSrc(null);
                    setRetryCount(value => value + 1);
                  }}
                >
                  重试显示
                </Button>
              )}
            </div>
          )}
        </div>

        {count > 1 && (
          <div className="attachment-lightbox-strip" role="region" aria-label="图片缩略图列表">
            {images.map((item, idx) => {
              const thumbSrc = safeAttachmentImageUrl(item.src);
              const isCurrent = idx === safeIndex;
              return (
                <button
                  key={`${item.path ?? item.name}:${idx}`}
                  ref={isCurrent ? activeThumbRef : undefined}
                  type="button"
                  className="attachment-lightbox-strip-item"
                  aria-label={`查看第 ${idx + 1} 张：${item.name}`}
                  aria-current={isCurrent ? 'true' : undefined}
                  title={item.name}
                  onClick={() => navigateTo(idx)}
                >
                  {thumbSrc ? (
                    <img src={thumbSrc} alt="" loading="lazy" decoding="async" />
                  ) : (
                    <ImageOff size={16} aria-hidden="true" />
                  )}
                </button>
              );
            })}
          </div>
        )}
      </div>

      <ModalFooter
        context={
          <span className="attachment-lightbox-footer-hints">
            {count > 1 && (
              <>
                <kbd>←</kbd>
                <kbd>→</kbd>
                <span>切换</span>
                <span aria-hidden="true">·</span>
              </>
            )}
            <kbd>Esc</kbd>
            <span>关闭</span>
            <span aria-hidden="true">·</span>
            <span>点击图片切换缩放</span>
          </span>
        }
      >
        {onOpenFile && current.path && (
          <Button
            size="sm"
            variant="secondary"
            icon={<PanelRightOpen size={14} aria-hidden="true" />}
            onClick={() => {
              const targetPath = current.path!;
              onClose();
              onOpenFile(targetPath);
            }}
          >
            在侧栏打开
          </Button>
        )}
        {currentSrc && (
          <Button
            size="sm"
            variant="secondary"
            icon={<Download size={14} aria-hidden="true" />}
            onClick={() => downloadImage(currentSrc, current.name)}
          >
            下载
          </Button>
        )}
      </ModalFooter>
    </Modal>
  );
}

export default AttachmentLightbox;
