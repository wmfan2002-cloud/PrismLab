import { useEffect, useMemo, useState } from 'react';
import {
  BookOpenText,
  ExternalLink,
  FileCode2,
  FileJson2,
  FileSpreadsheet,
  FileText,
  Image as ImageIcon,
  PenTool,
  X,
  ZoomIn,
} from 'lucide-react';
import {
  AttachmentLightbox,
  formatAttachmentBytes,
  safeAttachmentImageUrl,
} from './AttachmentLightbox';

export { formatAttachmentBytes };

export type AttachmentTone = 'image' | 'pdf' | 'code' | 'data' | 'markdown' | 'diagram' | 'text';

export interface AttachmentTypeMeta {
  label: string;
  tone: AttachmentTone;
}

export interface RichAttachmentItem {
  key: string;
  path: string;
  name: string;
  bytes?: number;
  mime?: string;
  previewUrl?: string;
  lineRange?: string;
  kind?: 'file' | 'image';
}

export interface AttachmentPreviewCardsProps {
  items: ReadonlyArray<RichAttachmentItem>;
  variant?: 'composer' | 'compact';
  disabled?: boolean;
  openDisabled?: boolean;
  ariaLabel?: string;
  onOpenFile?: (item: RichAttachmentItem) => void;
  onRemove?: (key: string) => void;
  removeLabel?: (item: RichAttachmentItem) => string;
  className?: string;
}

const IMAGE_EXTENSIONS = new Set(['png', 'jpg', 'jpeg', 'webp', 'gif', 'svg', 'bmp', 'avif']);
const DIAGRAM_EXTENSIONS = new Set(['excalidraw', 'drawio', 'dio', 'mmd', 'mermaid', 'puml', 'plantuml', 'dot', 'gv', 'fig']);
const CODE_EXTENSIONS = new Set([
  'py', 'pyw', 'pyi', 'ts', 'tsx', 'mts', 'cts', 'js', 'jsx', 'mjs', 'cjs', 'ipynb',
  'rs', 'go', 'c', 'cpp', 'cc', 'cxx', 'h', 'hpp', 'java', 'kt', 'swift', 'rb', 'php',
  'sh', 'bash', 'zsh', 'ps1', 'bat', 'cmd', 'sql', 'css', 'scss', 'less', 'html', 'htm',
  'r', 'jl', 'lua', 'zig', 'vue', 'svelte',
]);
const DATA_EXTENSIONS = new Set([
  'csv', 'tsv', 'json', 'jsonl', 'ndjson', 'geojson', 'yaml', 'yml', 'toml', 'xml',
  'xlsx', 'xls', 'ods', 'parquet', 'arrow', 'feather', 'h5', 'hdf5', 'npy', 'npz',
  'sqlite', 'db', 'ini', 'env',
]);
const MARKDOWN_EXTENSIONS = new Set(['md', 'mdx', 'markdown', 'rst', 'tex', 'latex', 'bib']);

function extractBasename(path: string): string {
  const clean = path.split(/[?#]/, 1)[0].replace(/\\/g, '/');
  const slash = clean.lastIndexOf('/');
  return slash >= 0 ? clean.slice(slash + 1) : clean;
}

function extractExtension(path: string): string {
  const base = extractBasename(path).toLowerCase();
  const dot = base.lastIndexOf('.');
  return dot > 0 ? base.slice(dot + 1) : '';
}

/** Detects image attachments by extension (`.png`, `.jpg`, `.jpeg`, `.webp`, `.gif`, `.svg`, `.bmp`) or `image/*` MIME. */
export function isImageAttachment(path: string, mime?: string): boolean {
  if (mime && mime.trim().toLowerCase().startsWith('image/')) return true;
  return IMAGE_EXTENSIONS.has(extractExtension(path));
}

/** Semantic type badge label and tone matching WorkspaceFileDock conventions. */
export function attachmentTypeMeta(path: string, mime?: string): AttachmentTypeMeta {
  const base = extractBasename(path).toLowerCase();
  const ext = extractExtension(path);
  const media = mime?.toLowerCase().split(';', 1)[0].trim() ?? '';

  if (IMAGE_EXTENSIONS.has(ext) || media.startsWith('image/')) {
    if (ext === 'png') return { label: 'PNG', tone: 'image' };
    if (ext === 'jpg' || ext === 'jpeg') return { label: 'JPG', tone: 'image' };
    if (ext === 'webp') return { label: 'WEBP', tone: 'image' };
    if (ext === 'gif') return { label: 'GIF', tone: 'image' };
    if (ext === 'svg' || media === 'image/svg+xml') return { label: 'SVG', tone: 'image' };
    if (ext === 'bmp') return { label: 'BMP', tone: 'image' };
    return { label: 'IMG', tone: 'image' };
  }

  if (ext === 'pdf' || media === 'application/pdf') return { label: 'PDF', tone: 'pdf' };

  if (DIAGRAM_EXTENSIONS.has(ext)) return { label: 'DRAW', tone: 'diagram' };

  if (MARKDOWN_EXTENSIONS.has(ext) || media === 'text/markdown') {
    if (ext === 'tex' || ext === 'latex') return { label: 'TEX', tone: 'markdown' };
    if (ext === 'bib') return { label: 'BIB', tone: 'markdown' };
    return { label: 'MD', tone: 'markdown' };
  }

  if (DATA_EXTENSIONS.has(ext) || media === 'text/csv' || media === 'text/tab-separated-values' || media === 'application/json') {
    if (ext === 'csv' || media === 'text/csv') return { label: 'CSV', tone: 'data' };
    if (ext === 'tsv' || media === 'text/tab-separated-values') return { label: 'TSV', tone: 'data' };
    if (ext === 'json' || ext === 'jsonl' || ext === 'ndjson' || ext === 'geojson' || media === 'application/json') {
      return { label: 'JSON', tone: 'data' };
    }
    if (ext === 'yaml' || ext === 'yml') return { label: 'YAML', tone: 'data' };
    if (ext === 'toml') return { label: 'TOML', tone: 'data' };
    if (ext === 'xml') return { label: 'XML', tone: 'data' };
    if (ext === 'xlsx' || ext === 'xls') return { label: 'XLS', tone: 'data' };
    return { label: ext.toUpperCase().slice(0, 4) || 'DATA', tone: 'data' };
  }

  if (CODE_EXTENSIONS.has(ext) || media === 'application/x-ipynb+json' || base === 'makefile' || base === 'dockerfile') {
    if (ext === 'py' || ext === 'pyw' || ext === 'pyi') return { label: 'PY', tone: 'code' };
    if (ext === 'ts' || ext === 'tsx' || ext === 'mts' || ext === 'cts') return { label: 'TS', tone: 'code' };
    if (ext === 'js' || ext === 'jsx' || ext === 'mjs' || ext === 'cjs') return { label: 'JS', tone: 'code' };
    if (ext === 'ipynb' || media === 'application/x-ipynb+json') return { label: 'NB', tone: 'code' };
    if (ext && ext.length <= 4) return { label: ext.toUpperCase(), tone: 'code' };
    return { label: 'CODE', tone: 'code' };
  }

  if (ext === 'log') return { label: 'LOG', tone: 'text' };
  if (ext === 'diff' || ext === 'patch') return { label: 'DIFF', tone: 'text' };
  if (ext === 'doc' || ext === 'docx') return { label: 'DOC', tone: 'text' };
  if (ext === 'txt' || !ext) return { label: 'TXT', tone: 'text' };
  return { label: ext.toUpperCase().slice(0, 4), tone: 'text' };
}

/** Splits a filename into head + tail so CSS middle-truncates while preserving extension and full DOM textContent. */
function splitMiddleTruncate(name: string): { head: string; tail: string } {
  const chars = Array.from(name);
  if (chars.length <= 12) return { head: name, tail: '' };
  const dot = name.lastIndexOf('.');
  if (dot > 1 && dot < name.length - 1 && name.length - dot <= 8) {
    const stemChars = Array.from(name.slice(0, dot));
    const keepStemTail = Math.min(4, Math.max(0, stemChars.length - 5));
    const splitAt = stemChars.length - keepStemTail;
    if (splitAt > 3) {
      return {
        head: stemChars.slice(0, splitAt).join(''),
        tail: stemChars.slice(splitAt).join('') + name.slice(dot),
      };
    }
  }
  const tailLen = 6;
  return {
    head: chars.slice(0, chars.length - tailLen).join(''),
    tail: chars.slice(chars.length - tailLen).join(''),
  };
}

function TypeBadgeIcon({ tone, label }: { tone: AttachmentTone; label: string }) {
  if (tone === 'image') return <ImageIcon aria-hidden="true" />;
  if (tone === 'code') return <FileCode2 aria-hidden="true" />;
  if (tone === 'diagram') return <PenTool aria-hidden="true" />;
  if (tone === 'markdown') return <BookOpenText aria-hidden="true" />;
  if (tone === 'data') {
    return label === 'JSON' || label === 'YAML' || label === 'TOML' || label === 'XML'
      ? <FileJson2 aria-hidden="true" />
      : <FileSpreadsheet aria-hidden="true" />;
  }
  return <FileText aria-hidden="true" />;
}

/**
 * Rich attachment preview tray:
 * - Image items render as crisp 64×64 rounded-10 thumbnails (with hover/focus ZoomIn scrim and built-in lightbox).
 * - Non-image files render as compact horizontal pill-cards with 34×34 semantic badges, middle-truncated filenames,
 *   and optional line-range / formatted byte size sublines.
 */
export function AttachmentPreviewCards({
  items,
  variant = 'composer',
  disabled = false,
  openDisabled = false,
  ariaLabel,
  onOpenFile,
  onRemove,
  removeLabel,
  className = '',
}: AttachmentPreviewCardsProps) {
  const [failedUrls, setFailedUrls] = useState<Record<string, string>>({});
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);

  const previewableImages = useMemo(() => {
    const entries: Array<{ item: RichAttachmentItem; src: string }> = [];
    for (const item of items) {
      const isImage = item.kind === 'image' || (item.kind !== 'file' && isImageAttachment(item.path, item.mime));
      if (!isImage) continue;
      const safeUrl = safeAttachmentImageUrl(item.previewUrl);
      if (!safeUrl || failedUrls[item.key] === safeUrl) continue;
      entries.push({ item, src: safeUrl });
    }
    return entries;
  }, [items, failedUrls]);

  const lightboxIndexByKey = useMemo(() => {
    const map = new Map<string, number>();
    previewableImages.forEach((entry, idx) => map.set(entry.item.key, idx));
    return map;
  }, [previewableImages]);

  useEffect(() => {
    if (lightboxIndex !== null && previewableImages.length === 0) {
      setLightboxIndex(null);
    }
  }, [lightboxIndex, previewableImages.length]);

  if (!items.length) return null;

  const lightboxItems = previewableImages.map(({ item, src }) => ({
    name: item.name,
    path: item.path,
    src,
    bytes: item.bytes,
  }));

  return (
    <>
      <div
        className={`attachment-cards ${className}`.trim()}
        data-variant={variant}
        aria-label={ariaLabel}
      >
        {items.map(item => {
          const meta = attachmentTypeMeta(item.path, item.mime);
          const isImage = item.kind === 'image' || (item.kind !== 'file' && isImageAttachment(item.path, item.mime));
          const sizeLabel = formatAttachmentBytes(item.bytes);
          const removeAria = removeLabel ? removeLabel(item) : `移除附件：${item.name}`;

          if (isImage) {
            const safeUrl = safeAttachmentImageUrl(item.previewUrl);
            const hasPreview = !!safeUrl && failedUrls[item.key] !== safeUrl;
            const galleryIndex = lightboxIndexByKey.get(item.key);
            const canOpenLightbox = hasPreview && galleryIndex !== undefined;
            const canOpenSidebar = !!onOpenFile && !openDisabled;
            const canClick = canOpenLightbox || canOpenSidebar;
            const titleParts = [item.path, item.lineRange, sizeLabel].filter(Boolean);

            return (
              <div
                key={item.key}
                className="attachment-card attachment-image-card"
                data-tone="image"
                data-has-preview={hasPreview ? 'true' : 'false'}
              >
                <button
                  type="button"
                  className="attachment-image-trigger"
                  disabled={!canClick}
                  title={titleParts.join(' · ')}
                  aria-label={
                    canOpenLightbox
                      ? `预览图片：${item.name}${sizeLabel ? `（${sizeLabel}）` : ''}`
                      : `打开图片：${item.name}${item.lineRange ? ` · ${item.lineRange}` : ''}`
                  }
                  onClick={() => {
                    if (canOpenLightbox) {
                      setLightboxIndex(galleryIndex);
                    } else if (canOpenSidebar) {
                      onOpenFile?.(item);
                    }
                  }}
                >
                  {hasPreview ? (
                    <img
                      className="attachment-image-thumb"
                      src={safeUrl}
                      alt={item.name}
                      loading="lazy"
                      decoding="async"
                      onError={() => {
                        setFailedUrls(current =>
                          current[item.key] === safeUrl ? current : { ...current, [item.key]: safeUrl },
                        );
                      }}
                    />
                  ) : (
                    <span className="attachment-image-placeholder" aria-hidden="true">
                      <ImageIcon size={20} />
                      <span className="attachment-image-ext">{meta.label}</span>
                    </span>
                  )}
                  <span className="attachment-image-scrim" aria-hidden="true">
                    {canOpenLightbox ? <ZoomIn size={18} /> : <ExternalLink size={15} />}
                  </span>
                  {sizeLabel && (
                    <span className="attachment-image-size" aria-hidden="true">
                      {sizeLabel}
                    </span>
                  )}
                  <span className="sr-only">
                    {item.name}
                    {item.lineRange ? ` · ${item.lineRange}` : ''}
                  </span>
                </button>
                {onRemove && (
                  <button
                    type="button"
                    className="attachment-image-remove"
                    disabled={disabled}
                    aria-label={removeAria}
                    title={`移除 ${item.name}`}
                    onClick={() => onRemove(item.key)}
                  >
                    <X size={12} aria-hidden="true" />
                  </button>
                )}
              </div>
            );
          }

          const { head, tail } = splitMiddleTruncate(item.name);
          const subline = [item.lineRange, sizeLabel].filter(Boolean).join(' · ');
          const titleParts = [item.path, subline].filter(Boolean);

          return (
            <div key={item.key} className="attachment-card attachment-file-card" data-tone={meta.tone}>
              <button
                type="button"
                className="attachment-file-trigger"
                disabled={!onOpenFile || openDisabled}
                title={titleParts.join(' · ')}
                onClick={() => onOpenFile?.(item)}
              >
                <span className="attachment-type-badge" data-tone={meta.tone} aria-hidden="true">
                  <TypeBadgeIcon tone={meta.tone} label={meta.label} />
                  <span className="attachment-type-badge-label">{meta.label}</span>
                </span>
                <span className="attachment-file-body">
                  <span className="attachment-file-name">
                    <span className="attachment-file-name-head">{head}</span>
                    {tail && <span className="attachment-file-name-tail">{tail}</span>}
                  </span>
                  {subline && <span className="attachment-file-meta">{subline}</span>}
                </span>
              </button>
              {onRemove && (
                <button
                  type="button"
                  className="attachment-file-remove"
                  disabled={disabled}
                  aria-label={removeAria}
                  title={`移除 ${item.name}`}
                  onClick={() => onRemove(item.key)}
                >
                  <X size={13} aria-hidden="true" />
                </button>
              )}
            </div>
          );
        })}
      </div>

      <AttachmentLightbox
        images={lightboxItems}
        initialIndex={lightboxIndex ?? 0}
        open={lightboxIndex !== null && lightboxItems.length > 0}
        onClose={() => setLightboxIndex(null)}
        onOpenFile={
          onOpenFile && !openDisabled
            ? path => {
                const matched =
                  previewableImages.find(entry => entry.item.path === path)?.item
                  ?? items.find(entry => entry.path === path);
                if (matched) onOpenFile(matched);
              }
            : undefined
        }
      />
    </>
  );
}

export default AttachmentPreviewCards;
