import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import {
  ArrowLeft,
  Check,
  Copy,
  Download,
  Ellipsis,
  ExternalLink,
  FileDiff,
  FileText,
  FolderOpen,
  Maximize,
  MessageSquare,
  Minus,
  PanelRightClose,
  Plus,
  RefreshCw,
  RotateCw,
  Terminal,
  X,
} from 'lucide-react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { Button, EmptyState, ErrorDetail, IconButton, InlineLoading, Notice, errorDetail, publishToast } from '../ui';
import { useBoundaryResize } from '../ui/useBoundaryResize';
import type { MessageDraftAction } from '../chat/messageDraft';
import { besideWorkspaceFile } from '../chat/markdownLinks';
import DiffView from '../chat/transcript/activity/DiffView';
import { TranscriptProvider } from '../chat/transcript/context';
import { useLatest } from '../chat/useCommand';
import { DiagramStudio, type DiagramReferencePayload } from '../diagrams';
import { useEvidenceContext } from '../evidence/context';
import { draftPinRemover, readerEvidenceItems, useContentDigest } from '../evidence/readerEvidence';
import MaterialPdf, { type PdfPageText } from '../materials/MaterialPdf';
import { formatBytes, TEXT_PREVIEW_BYTES } from '../materials/presentation';
import { useReadingScroll } from '../materials/reading';
import FileQuoteAction, { fileDiscussion, fileReadTime } from './FileQuoteAction';
import { classifyFileChannel } from './WorkspaceFileExplorer';
import WorkspaceFileText, { type WorkspaceFileTextInfo } from './WorkspaceFileText';
import { useOpenFileTabs } from './useWorkspaceFiles';
import type { WorkspaceFileReading, WorkspaceFileSnapshot, WorkspaceFileTarget } from './types';

type GitDiffRawResponse =
  | string
  | {
      diff?: string;
      patch?: string;
      text?: string;
      truncated?: boolean;
      binary?: boolean;
    };

type GitDiffCapableApi = ApiClient & {
  gitDiff?: (
    projectId: string,
    options?: { path?: string; staged?: boolean },
    signal?: AbortSignal,
  ) => Promise<GitDiffRawResponse>;
};

type Props = {
  api: ApiClient;
  projectId: string;
  target: WorkspaceFileTarget;
  reading: WorkspaceFileReading;
  connected: boolean;
  visible?: boolean;
  onFailure: (error: ApiError) => void;
  onQuote?: MessageDraftAction;
  quoteDisabled?: boolean;
  onClose: () => void;
  onBack?: () => void;
  onOpenFile?: (target: WorkspaceFileTarget) => void;
  onRegisterMaterial?: (path: string) => Promise<void> | void;
  onReferenceFile?: (path: string) => void;
  expanded?: boolean;
  onToggleExpand?: () => void;
  /** Optional working-tree Git status map (`path -> M|A|D|R|U`) enabling the file-level Diff tab. */
  gitFileStatuses?: ReadonlyMap<string, string>;
  /** Optional workspace file tree pane rendered beside the reader on wide split layouts. */
  fileTree?: ReactNode;
  /** Layout mode when `fileTree` is supplied; narrow/single-pane leaves the divider hidden. */
  layoutMode?: 'wide' | 'compact' | 'single';
};

type Preview = NonNullable<WorkspaceFileReading['filePreview']>;
type FileBadgeTone = 'py' | 'ts' | 'js' | 'md' | 'csv' | 'pdf' | 'img' | 'nb' | 'diagram' | 'code' | 'neutral';
type ImageZoomLevel = 'fit' | 50 | 75 | 100 | 125 | 150 | 200 | 300;
type ImageRotateAngle = 0 | 90 | 180 | 270;

const IMAGE_ZOOM_STEPS = [50, 75, 100, 125, 150, 200, 300] as const;
const IMAGES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/avif', 'image/bmp']);
const TEXT_MEDIA_TYPES = new Set([
  'application/json',
  'application/ld+json',
  'application/xml',
  'application/xhtml+xml',
  'application/javascript',
  'application/ecmascript',
  'application/typescript',
  'application/toml',
  'application/yaml',
  'application/x-yaml',
  'application/x-sh',
  'application/sql',
  'application/graphql',
  'application/x-tex',
  'image/svg+xml',
  'application/x-ipynb+json',
]);
const KNOWN_TEXT_DOTFILES = new Set([
  '.gitignore',
  '.gitattributes',
  '.gitmodules',
  '.editorconfig',
  '.dockerignore',
  '.npmignore',
  '.eslintignore',
  '.prettierignore',
  '.stylelintignore',
  '.browserslistrc',
  '.npmrc',
  '.nvmrc',
  '.yarnrc',
  '.python-version',
  '.ruby-version',
  '.node-version',
  '.env',
  '.flake8',
  '.coveragerc',
]);
const KNOWN_TEXT_BASENAMES = new Set([
  'readme',
  'license',
  'licence',
  'notice',
  'changelog',
  'authors',
  'contributors',
  'makefile',
  'dockerfile',
  'justfile',
  'vagrantfile',
  'procfile',
  'gemfile',
  'rakefile',
  'cargo.lock',
  'poetry.lock',
  'uv.lock',
  'yarn.lock',
  'gemfile.lock',
  'composer.lock',
  'pipfile.lock',
  'cmakelists.txt',
]);
const KNOWN_TEXT_EXT = new Set([
  'txt', 'md', 'markdown', 'mdx', 'rst', 'adoc', 'org', 'log',
  'json', 'jsonc', 'json5', 'jsonl', 'ndjson', 'yaml', 'yml', 'toml', 'ini', 'cfg', 'conf', 'properties',
  'xml', 'html', 'htm', 'xhtml', 'svg', 'css', 'scss', 'sass', 'less', 'pcss',
  'js', 'jsx', 'mjs', 'cjs', 'ts', 'tsx', 'mts', 'cts', 'vue', 'svelte', 'astro',
  'py', 'pyi', 'pyw', 'rs', 'go', 'c', 'cc', 'cpp', 'cxx', 'h', 'hpp', 'hh',
  'java', 'kt', 'kts', 'swift', 'rb', 'php', 'lua', 'zig', 'r', 'rmd', 'jl', 'scala', 'cs', 'dart',
  'sh', 'bash', 'zsh', 'fish', 'ps1', 'psm1', 'psd1', 'bat', 'cmd', 'mk',
  'sql', 'graphql', 'gql', 'proto', 'tex', 'bib', 'sty', 'cls', 'typ', 'csv', 'tsv', 'diff', 'patch',
  'ipynb', 'lock', 'env', 'gitignore', 'gitattributes', 'dockerignore', 'editorconfig',
]);

function isTextPreviewable(fileName: string, rawMediaType: string): boolean {
  const media = rawMediaType.toLowerCase().split(';', 1)[0].trim();
  if (media.startsWith('text/')) return true;
  if (TEXT_MEDIA_TYPES.has(media) || media.endsWith('+json') || media.endsWith('+xml')) return true;
  if (media && media !== 'application/octet-stream') {
    return /\.(?:svg|ipynb)$/i.test(fileName);
  }
  const lower = fileName.trim().toLowerCase();
  if (!lower) return false;
  if (KNOWN_TEXT_DOTFILES.has(lower) || KNOWN_TEXT_BASENAMES.has(lower)) return true;
  if (
    lower.startsWith('.env.') ||
    lower.startsWith('dockerfile.') ||
    lower.startsWith('.eslintrc') ||
    lower.startsWith('.prettierrc')
  ) {
    return true;
  }
  const dot = lower.lastIndexOf('.');
  const ext = dot >= 0 ? lower.slice(dot + 1) : '';
  return Boolean(ext && KNOWN_TEXT_EXT.has(ext));
}

function normalizePath(value: string): string {
  return value.replace(/\\/g, '/').replace(/^\.\//, '').replace(/\/+$/, '');
}

function isDrawioPath(fileNameOrPath: string): boolean {
  const lower = fileNameOrPath.trim().toLowerCase();
  return lower.endsWith('.drawio') || lower.endsWith('.drawio.xml');
}

function fileBadge(fileName: string, mediaType: string): { label: string; tone: FileBadgeTone } {
  const lower = fileName.toLowerCase();
  if (isDrawioPath(lower)) return { label: 'DRAW', tone: 'diagram' };
  const dot = lower.lastIndexOf('.');
  const ext = dot > 0 ? lower.slice(dot + 1) : '';
  if (ext === 'py' || ext === 'pyw' || ext === 'pyi') return { label: 'PY', tone: 'py' };
  if (ext === 'ts' || ext === 'tsx' || ext === 'mts' || ext === 'cts') return { label: 'TS', tone: 'ts' };
  if (ext === 'js' || ext === 'jsx' || ext === 'mjs' || ext === 'cjs') return { label: 'JS', tone: 'js' };
  if (ext === 'md' || ext === 'mdx' || mediaType === 'text/markdown') return { label: 'MD', tone: 'md' };
  if (ext === 'csv' || ext === 'tsv' || mediaType === 'text/csv' || mediaType === 'text/tab-separated-values') {
    return { label: ext === 'tsv' ? 'TSV' : 'CSV', tone: 'csv' };
  }
  if (ext === 'pdf' || mediaType === 'application/pdf') return { label: 'PDF', tone: 'pdf' };
  if (ext === 'ipynb' || mediaType === 'application/x-ipynb+json') return { label: 'NB', tone: 'nb' };
  if (IMAGES.has(mediaType) || mediaType === 'image/svg+xml' || /^(?:png|jpe?g|gif|webp|avif|bmp|svg)$/.test(ext)) {
    return { label: 'IMG', tone: 'img' };
  }
  if (/^(?:rs|go|c|cpp|cc|h|hpp|java|sh|ps1|sql|json|toml|ya?ml|css|scss|html|xml|r|jl|vue|svelte)$/.test(ext)) {
    return { label: ext.toUpperCase().slice(0, 4), tone: 'code' };
  }
  if (!ext && (mediaType.startsWith('text/') || isTextPreviewable(fileName, mediaType))) {
    return { label: 'TEXT', tone: 'neutral' };
  }
  return { label: ext ? ext.toUpperCase().slice(0, 4) : 'FILE', tone: 'neutral' };
}

function splitBreadcrumb(rawPath: string): { dir: string; name: string } {
  const normalized = rawPath.replace(/\\/g, '/');
  const slash = normalized.lastIndexOf('/');
  if (slash < 0) return { dir: '', name: normalized };
  return { dir: normalized.slice(0, slash), name: normalized.slice(slash + 1) };
}

/** Raw failure text for 「详情」; never empty, so an error state always renders. */
function rawError(failure: unknown): string {
  return errorDetail(failure) || asApiError(failure).message;
}

/** One sentence for a failed file read; the service's own text goes in 「详情」. */
function fileReadSummary(code: string): string {
  switch (code) {
    case 'workspace_file_not_found':
      return '文件不存在，可能已移动或删除。';
    case 'workspace_file_too_large':
      return '文件太大，请在编辑器中打开。';
    case 'workspace_file_forbidden':
      return '这个文件受保护，无法在这里读取。';
    case 'workspace_file_changed':
      return '文件正在写入，请稍后重新读取。';
    default:
      return '文件没有载入，请重试。';
  }
}

async function fetchFileGitDiff(
  api: ApiClient,
  projectId: string,
  filePath: string,
  signal: AbortSignal,
): Promise<{ text: string; truncated: boolean; binary: boolean }> {
  const diffApi = api as GitDiffCapableApi;
  let payload: GitDiffRawResponse;
  if (typeof diffApi.gitDiff === 'function') {
    payload = await diffApi.gitDiff(projectId, { path: filePath }, signal);
  } else {
    const params = new URLSearchParams({ path: filePath });
    const url = `${api.baseUrl}/projects/${encodeURIComponent(projectId)}/git-diff?${params}`;
    let response: Response;
    try {
      response = await api.transport(url, {
        method: 'GET',
        headers: { Authorization: `Bearer ${api.token}` },
        cache: 'no-store',
        credentials: 'omit',
        signal,
      });
    } catch {
      throw asApiError(null);
    }
    if (response.status === 404 || response.status === 405 || response.status === 501) {
      throw new ApiError('git_diff_unavailable', '当前本地服务版本尚未启用文件级 Git 差异接口。', response.status);
    }
    const contentType = response.headers.get('content-type') ?? '';
    if (contentType.includes('application/json')) {
      let json: unknown = null;
      try {
        json = await response.json();
      } catch {
        throw new ApiError('invalid_response', '无法解析 Git 差异响应。', response.status);
      }
      if (!response.ok) {
        const err = (json as { error?: { code?: string; message?: string } } | null)?.error;
        throw new ApiError(err?.code ?? 'git_diff_failed', err?.message ?? '获取 Git 差异失败。', response.status);
      }
      payload = (json ?? {}) as GitDiffRawResponse;
    } else {
      const rawText = await response.text();
      if (!response.ok) {
        throw new ApiError('git_diff_failed', rawText || '获取 Git 差异失败。', response.status);
      }
      payload = rawText;
    }
  }
  if (typeof payload === 'string') {
    return { text: payload, truncated: false, binary: false };
  }
  return {
    text: payload.diff ?? payload.patch ?? payload.text ?? '',
    truncated: Boolean(payload.truncated),
    binary: Boolean(payload.binary),
  };
}

/** The host opens this pane on a file-link click. Its independent memory never impersonates a saved material. */
export default function WorkspaceFileDock(props: Props) {
  return <FileReader key={props.reading.key} {...props} />;
}

function FileReader({
  api,
  projectId,
  target,
  reading,
  connected,
  visible = true,
  onFailure,
  onQuote,
  quoteDisabled = false,
  onClose,
  onBack,
  onOpenFile,
  onRegisterMaterial,
  onReferenceFile,
  expanded,
  onToggleExpand,
  gitFileStatuses,
  fileTree,
  layoutMode = 'single',
}: Props) {
  const hasTreeSplit = Boolean(fileTree) && layoutMode === 'wide';
  const treeResize = useBoundaryResize({
    storageKey: 'prismlab:file-tree-width',
    defaultWidth: 256,
    min: 176,
    max: 448,
    step: 16,
    edge: 'right',
    disabled: !hasTreeSplit,
  });
  const isDrawio = isDrawioPath(target.path);
  const diagramClient = useMemo(() => api.diagramSyncClient(), [api]);
  const { tabs, touchTab, closeTab } = useOpenFileTabs(projectId);

  const [snapshot, setSnapshot] = useState<WorkspaceFileSnapshot | null>(() => reading.snapshot ?? null);
  const locateOnOpen = useRef(reading.lastTarget !== target);
  const firstSnapshot = useRef(snapshot);
  if (!firstSnapshot.current && snapshot) firstSnapshot.current = snapshot;
  const locateTarget = locateOnOpen.current && snapshot === firstSnapshot.current;
  useEffect(() => {
    if (snapshot) reading.lastTarget = target;
  }, [reading, target, snapshot]);

  // Register active file in session open-file tabs (up to 8 tabs).
  useEffect(() => {
    touchTab(target);
  }, [touchTab, target]);

  const [preview, setPreview] = useState<Preview | null>(() => reading.filePreview ?? null);
  const [attempt, setAttempt] = useState(0);
  const finished = useRef(snapshot ? 0 : -1);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<{ summary: string; detail: string } | null>(null);
  const failure = useLatest(onFailure);
  const [url, setUrl] = useState<{ blob: Blob; value: string } | null>(null);
  const [imageError, setImageError] = useState(false);
  const [imageDims, setImageDims] = useState<{ width: number; height: number } | null>(null);
  const [imgZoom, setImgZoom] = useState<ImageZoomLevel>('fit');
  const [imgRotate, setImgRotate] = useState<ImageRotateAngle>(0);

  const [pdfText, setPdfText] = useState<{ snapshot: WorkspaceFileSnapshot; value: PdfPageText } | null>(null);
  const [feedback, setFeedback] = useState<{ error: boolean; text: string; detail?: string } | null>(null);
  const [copiedPath, setCopiedPath] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDivElement>(null);
  const moreTriggerRef = useRef<HTMLButtonElement>(null);
  const [openingEditor, setOpeningEditor] = useState(false);
  const [revealing, setRevealing] = useState(false);
  const [openingTerminal, setOpeningTerminal] = useState(false);
  const [registeringMaterial, setRegisteringMaterial] = useState(false);
  const [sourceInfo, setSourceInfo] = useState<WorkspaceFileTextInfo | null>(null);
  const [jumpInput, setJumpInput] = useState('');
  const [jumpRequest, setJumpRequest] = useState<{ line: number; seq: number } | null>(null);
  const [findRequest, setFindRequest] = useState(0);

  // File-level Git Diff tab state
  const [dockTab, setDockTab] = useState<'file' | 'diff'>('file');
  const [diffLoading, setDiffLoading] = useState(false);
  const [diffError, setDiffError] = useState<{ summary: string; detail: string } | null>(null);
  const [diffData, setDiffData] = useState<{ text: string; truncated: boolean; binary: boolean } | null>(null);
  const [diffTick, setDiffTick] = useState(0);

  const viewport = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const pageBody = useRef<HTMLPreElement>(null);
  const scroll = useReadingScroll({
    viewport,
    content,
    state: reading,
    scope: `${reading.key}:body`,
    visible: visible && dockTab === 'file',
    ready: !!snapshot && !isDrawio,
  });

  useEffect(() => {
    if (isDrawio || !visible || !connected || finished.current === attempt) {
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    let active = true;
    setLoading(true);
    setError(null);
    api
      .workspaceFile(projectId, target.path, controller.signal)
      .then(value => {
        if (!active) return;
        finished.current = attempt;
        reading.snapshot = value;
        delete reading.filePreview;
        setSnapshot(value);
        setPreview(null);
        setImageError(false);
        setImageDims(null);
        setPdfText(null);
        setFeedback(null);
        setSourceInfo(null);
      })
      .catch(failed => {
        if (!active) return;
        finished.current = attempt;
        const next = asApiError(failed);
        setError({ summary: fileReadSummary(next.code), detail: rawError(failed) });
        failure.current(next);
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
      controller.abort();
    };
  }, [api, projectId, target.path, reading, connected, visible, attempt, failure, isDrawio]);

  useEffect(() => {
    if (!snapshot) return;
    if (reading.filePreview?.snapshot === snapshot) {
      setPreview(reading.filePreview);
      return;
    }
    let active = true;
    if (!isTextPreviewable(snapshot.file_name, snapshot.media_type)) {
      const value = { snapshot, text: null, truncated: false };
      reading.filePreview = value;
      setPreview(value);
      return;
    }
    void snapshot.blob
      .arrayBuffer()
      .then(buffer => {
        const bytes = new Uint8Array(buffer);
        const decoder = new TextDecoder('utf-8', { fatal: true });
        const text = decoder.decode(bytes);
        if (text.includes('\0')) throw new Error('binary_text');
        const truncated = bytes.length > TEXT_PREVIEW_BYTES;
        const displayText = truncated
          ? new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(0, TEXT_PREVIEW_BYTES), { stream: true })
          : text;
        const value = { snapshot, text, displayText, truncated };
        if (active) {
          reading.filePreview = value;
          setPreview(value);
        }
      })
      .catch(() => {
        if (!active) return;
        const value = {
          snapshot,
          text: null,
          truncated: false,
          error: '文件不是 UTF-8 文本，无法预览。可下载后用编辑器打开。',
        };
        reading.filePreview = value;
        setPreview(value);
      });
    return () => {
      active = false;
    };
  }, [snapshot, reading]);

  useEffect(() => {
    if (!snapshot) return;
    const value = URL.createObjectURL(snapshot.blob);
    setUrl({ blob: snapshot.blob, value });
    return () => URL.revokeObjectURL(value);
  }, [snapshot]);

  useEffect(() => {
    if (!feedback || feedback.error) return;
    const timer = window.setTimeout(() => setFeedback(null), 2200);
    return () => window.clearTimeout(timer);
  }, [feedback]);

  useEffect(() => {
    if (!copiedPath) return;
    const timer = window.setTimeout(() => setCopiedPath(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedPath]);

  useEffect(() => {
    if (!moreMenuOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!moreMenuRef.current?.contains(event.target as Node)) setMoreMenuOpen(false);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setMoreMenuOpen(false);
        moreTriggerRef.current?.focus();
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [moreMenuOpen]);

  const current = preview?.snapshot === snapshot ? preview : null;
  const objectUrl = url?.blob === snapshot?.blob ? url?.value : undefined;
  const media = snapshot?.media_type.toLowerCase().split(';', 1)[0].trim() ?? '';
  const image = IMAGES.has(media);
  const pdf = media === 'application/pdf';
  const textFile = Boolean(snapshot && isTextPreviewable(snapshot.file_name, snapshot.media_type));
  const pageText = pdfText?.snapshot === snapshot ? pdfText.value : null;
  // A live file has no material identity: saved PDF evidence shows only on the exact bytes it was taken from.
  const evidence = useEvidenceContext();
  const pdfCandidates = pdf && snapshot ? readerEvidenceItems(evidence, () => true, { title: snapshot.file_name }) : [];
  const pdfDigest = useContentDigest(pdfCandidates.length && snapshot ? snapshot.blob : null);
  const pdfEvidence = pdfDigest ? pdfCandidates.filter(item => item.reference.content_digest === pdfDigest) : undefined;
  const fullPath = snapshot?.path ?? target.path;
  const normalizedFullPath = normalizePath(fullPath);
  const crumb = splitBreadcrumb(fullPath);
  const displayName = snapshot?.file_name ?? crumb.name;
  const badge = fileBadge(displayName, media);

  const hasApiGitDiff = typeof (api as GitDiffCapableApi).gitDiff === 'function';
  const fileGitStatus = useMemo(() => {
    if (!gitFileStatuses) return null;
    if (gitFileStatuses.has(fullPath)) return gitFileStatuses.get(fullPath) ?? null;
    if (gitFileStatuses.has(normalizedFullPath)) return gitFileStatuses.get(normalizedFullPath) ?? null;
    for (const [k, v] of gitFileStatuses.entries()) {
      if (normalizePath(k) === normalizedFullPath) return v;
    }
    return null;
  }, [gitFileStatuses, fullPath, normalizedFullPath]);
  const showDiffTab = Boolean(fileGitStatus || hasApiGitDiff);

  // Load file-level Git diff when diff tab is active.
  useEffect(() => {
    if (dockTab !== 'diff' || !visible || !connected) {
      setDiffLoading(false);
      return;
    }
    const controller = new AbortController();
    let active = true;
    setDiffLoading(true);
    setDiffError(null);
    fetchFileGitDiff(api, projectId, fullPath, controller.signal)
      .then(result => {
        if (!active) return;
        setDiffData(result);
      })
      .catch(failed => {
        if (!active || controller.signal.aborted) return;
        const code = asApiError(failed).code;
        setDiffError({
          summary:
            code === 'git_diff_unavailable'
              ? '本地服务尚未支持文件差异。'
              : '差异没有载入，请重试。',
          detail: rawError(failed),
        });
      })
      .finally(() => {
        if (active) setDiffLoading(false);
      });
    return () => {
      active = false;
      controller.abort();
    };
  }, [api, projectId, fullPath, dockTab, visible, connected, diffTick]);

  const handleSourceInfo = useCallback((info: WorkspaceFileTextInfo) => {
    setSourceInfo(previous =>
      previous &&
      previous.total === info.total &&
      previous.start === info.start &&
      previous.end === info.end &&
      previous.mode === info.mode &&
      previous.lineEnding === info.lineEnding
        ? previous
        : info,
    );
  }, []);

  const handleCiteDiagram = useCallback(
    (payload: DiagramReferencePayload) => {
      if (quoteDisabled) return;
      onReferenceFile?.(payload.path);
      if (!onQuote) return;
      const result = onQuote(payload.citationText);
      if (result) {
        setFeedback({ error: true, text: result });
      }
    },
    [onQuote, onReferenceFile, quoteDisabled],
  );

  async function copyPath() {
    try {
      if (!navigator.clipboard?.writeText) throw new Error('clipboard_unavailable');
      await navigator.clipboard.writeText(fullPath);
      setCopiedPath(true);
      publishToast({ message: '已复制路径', tone: 'success', durationMs: 2000 });
    } catch (failed) {
      const message = '复制路径失败，请检查剪贴板权限。';
      setFeedback({ error: true, text: message, detail: rawError(failed) });
      publishToast({ message, tone: 'error', durationMs: 3200, detail: rawError(failed) });
    }
  }

  function download() {
    if (!snapshot || !objectUrl) return;
    const anchor = document.createElement('a');
    anchor.href = objectUrl;
    anchor.download = snapshot.file_name;
    document.body.append(anchor);
    anchor.click();
    anchor.remove();
    setFeedback({ error: false, text: '已开始下载' });
  }

  function discuss() {
    if (!onQuote || quoteDisabled || loading) return;
    if (isDrawio) {
      const result = onQuote(`工作区图表：${fullPath}\n\n请结合这份图表继续讨论：\n`);
      setFeedback({ error: !!result, text: result || '已加入对话草稿' });
      if (!result) publishToast({ message: '已加入对话草稿', tone: 'success', durationMs: 2000 });
      return;
    }
    if (!snapshot) return;
    const result = onQuote(fileDiscussion(snapshot));
    setFeedback({ error: !!result, text: result || '已加入对话草稿' });
  }

  async function revealInExplorer() {
    if (!connected || revealing) return;
    setRevealing(true);
    setFeedback(null);
    try {
      const result = await api.revealWorkspacePath(projectId, fullPath);
      if (!result.opened) {
        setFeedback({ error: true, text: '打开文件夹失败，请重试。' });
        return;
      }
      publishToast({ message: '已在文件夹中显示', tone: 'success', durationMs: 2200 });
    } catch (failed) {
      const message = '打开文件夹失败，请重试。';
      setFeedback({ error: true, text: message, detail: rawError(failed) });
      publishToast({ message, tone: 'error', durationMs: 3200, detail: rawError(failed) });
    } finally {
      setRevealing(false);
    }
  }

  async function openInTerminal() {
    if (!connected || openingTerminal) return;
    setOpeningTerminal(true);
    setFeedback(null);
    try {
      const result = await api.openWorkspaceTerminal(projectId, fullPath);
      if (!result.opened) {
        setFeedback({ error: true, text: '打开终端失败，请重试。' });
        return;
      }
      publishToast({
        message: result.terminal ? `已在 ${result.terminal} 中打开` : '已在终端中打开',
        tone: 'success',
        durationMs: 2400,
      });
    } catch (failed) {
      const message = '打开终端失败，请重试。';
      setFeedback({ error: true, text: message, detail: rawError(failed) });
      publishToast({ message, tone: 'error', durationMs: 3200, detail: rawError(failed) });
    } finally {
      setOpeningTerminal(false);
    }
  }

  async function openEditor() {
    if (!connected || openingEditor) return;
    setOpeningEditor(true);
    setFeedback(null);
    try {
      const result = await api.openWorkspaceFileEditor(projectId, {
        path: snapshot?.path ?? target.path,
        ...(target.line ? { line: target.line } : {}),
      });
      if (!result.opened) {
        setFeedback({
          error: true,
          text: '打开编辑器失败，请重试。',
          ...(result.message ? { detail: result.message } : {}),
        });
        return;
      }
      setFeedback({
        error: false,
        text: result.editor ? `已在 ${result.editor} 中打开` : '已在编辑器中打开',
      });
    } catch (failed) {
      const missing = asApiError(failed).code === 'editor_unavailable';
      setFeedback({
        error: true,
        text: missing ? '没有找到编辑器，请复制路径后手动打开。' : '打开编辑器失败，请重试。',
        detail: rawError(failed),
      });
    } finally {
      setOpeningEditor(false);
    }
  }

  async function registerPdfAsMaterial() {
    if (!onRegisterMaterial || !connected || registeringMaterial) return;
    setRegisteringMaterial(true);
    setFeedback(null);
    try {
      await onRegisterMaterial(fullPath);
      publishToast({ message: '已登记为项目资料，可在「资料」中框选图表与标注证据', tone: 'success', durationMs: 3200 });
    } catch (failed) {
      const message = '登记为项目资料失败，请重试。';
      setFeedback({ error: true, text: message, detail: rawError(failed) });
      publishToast({ message, tone: 'error', durationMs: 3200, detail: rawError(failed) });
    } finally {
      setRegisteringMaterial(false);
    }
  }

  function submitJump() {
    if (!sourceInfo) return;
    const line = Number(jumpInput.trim());
    if (!Number.isSafeInteger(line) || line < 1 || line > sourceInfo.total) {
      setFeedback({ error: true, text: `请输入 1–${sourceInfo.total} 之间的行号。` });
      return;
    }
    setFeedback(null);
    setJumpInput('');
    setDockTab('file');
    setJumpRequest(currentRequest => ({ line, seq: (currentRequest?.seq ?? 0) + 1 }));
  }

  function stepImageZoom(delta: -1 | 1) {
    setImgZoom(prev => {
      if (prev === 'fit') return delta > 0 ? 125 : 75;
      const idx = IMAGE_ZOOM_STEPS.indexOf(prev);
      const nextIdx = Math.max(0, Math.min(IMAGE_ZOOM_STEPS.length - 1, (idx < 0 ? 2 : idx) + delta));
      return IMAGE_ZOOM_STEPS[nextIdx];
    });
  }

  function rotateImage90() {
    setImgRotate(prev => (((prev + 90) % 360) as ImageRotateAngle));
  }

  function handleSelectTab(tabPath: string, tabTarget: WorkspaceFileTarget) {
    if (normalizePath(tabPath) === normalizedFullPath) return;
    onOpenFile?.(tabTarget);
  }

  function handleCloseTab(tabPath: string) {
    const isClosingActive = normalizePath(tabPath) === normalizedFullPath;
    const { fallback } = closeTab(tabPath);
    if (!isClosingActive) return;
    if (fallback && onOpenFile) {
      onOpenFile(fallback.target);
    } else {
      onClose();
    }
  }

  function handleDockKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (
      !isDrawio &&
      dockTab === 'file' &&
      current?.text !== null &&
      current?.text !== undefined &&
      (event.ctrlKey || event.metaKey) &&
      !event.shiftKey &&
      !event.altKey &&
      event.key.toLowerCase() === 'f'
    ) {
      event.preventDefault();
      event.stopPropagation();
      setFindRequest(seq => seq + 1);
    }
  }

  const openBeside =
    onOpenFile && snapshot
      ? (next: WorkspaceFileTarget) => onOpenFile(besideWorkspaceFile(next, snapshot.path))
      : undefined;

  const canZoomOut = imgZoom === 'fit' || imgZoom > IMAGE_ZOOM_STEPS[0];
  const canZoomIn = imgZoom === 'fit' || imgZoom < IMAGE_ZOOM_STEPS[IMAGE_ZOOM_STEPS.length - 1];

  const readerSection = (
    <section
      className="material-dock workspace-file-reader"
      aria-label="工作区文件阅读"
      onKeyDown={handleDockKeyDown}
    >
      {/* Multi-Tab Open File Strip (up to 8 session tabs above 38px header) */}
      {tabs.length > 0 && (
        <div className="wfd-tabs-strip" role="tablist" aria-label="打开的文件">
          {tabs.map(tab => {
            const isTabActive = tab.normalizedPath === normalizedFullPath;
            const ftype = classifyFileChannel(tab.fileName);
            return (
              <div
                key={tab.normalizedPath}
                className={`wfd-tab${isTabActive ? ' is-active' : ''}`}
                onMouseDown={event => {
                  if (event.button === 1) event.preventDefault();
                }}
                onAuxClick={event => {
                  if (event.button === 1) {
                    event.preventDefault();
                    handleCloseTab(tab.normalizedPath);
                  }
                }}
              >
                <button
                  type="button"
                  role="tab"
                  className="wfd-tab-trigger"
                  aria-selected={isTabActive}
                  title={tab.path}
                  onClick={() => handleSelectTab(tab.normalizedPath, tab.target)}
                >
                  <span className="wfd-tab-dot" data-ftype={ftype} aria-hidden />
                  <span className="wfd-tab-name">{tab.fileName}</span>
                </button>
                <button
                  type="button"
                  className="wfd-tab-close"
                  aria-label={`关闭标签 ${tab.fileName}`}
                  title="关闭标签"
                  onClick={event => {
                    event.stopPropagation();
                    handleCloseTab(tab.normalizedPath);
                  }}
                >
                  <X size={16} strokeWidth={1.75} aria-hidden />
                </button>
              </div>
            );
          })}
        </div>
      )}

      <header className="workspace-file-header">
        {onBack && <IconButton size="sm" label="上个文件" icon={<ArrowLeft size={16} strokeWidth={1.75} />} onClick={onBack} />}
        <span className="workspace-file-badge" data-file-tone={badge.tone} aria-hidden="true">
          {badge.label}
        </span>
        <div className="workspace-file-crumb">
          {crumb.dir && (
            <span className="workspace-file-dir" title={fullPath}>
              {crumb.dir}/
            </span>
          )}
          <button
            type="button"
            className="workspace-file-name"
            title="复制路径"
            onClick={() => void copyPath()}
          >
            <h3>{displayName}</h3>
          </button>
        </div>

        {showDiffTab && (
          <div className="wfd-view-switch" role="tablist" aria-label="文件与差异">
            <button
              type="button"
              role="tab"
              className="wfd-view-pill"
              aria-selected={dockTab === 'file'}
              onClick={() => setDockTab('file')}
            >
              <span>文件</span>
            </button>
            <button
              type="button"
              role="tab"
              className="wfd-view-pill"
              aria-selected={dockTab === 'diff'}
              onClick={() => setDockTab('diff')}
            >
              <FileDiff size={14} strokeWidth={1.75} aria-hidden />
              <span>差异</span>
            </button>
          </div>
        )}

        <div className="workspace-file-actions">
          {(snapshot || isDrawio) && onQuote && (
            <IconButton
              size="sm"
              label="继续讨论"
              icon={<MessageSquare size={16} strokeWidth={1.75} />}
              disabled={quoteDisabled || loading}
              onClick={discuss}
            />
          )}
          <IconButton
            size="sm"
            label={copiedPath ? '已复制路径' : '复制路径'}
            icon={copiedPath ? <Check size={16} strokeWidth={1.75} /> : <Copy size={16} strokeWidth={1.75} />}
            onClick={() => void copyPath()}
          />
          <IconButton
            size="sm"
            label={snapshot || isDrawio || dockTab === 'diff' ? '重新读取' : '重试读取'}
            icon={<RefreshCw size={16} strokeWidth={1.75} />}
            disabled={!connected || (dockTab === 'diff' ? diffLoading : loading)}
            busy={dockTab === 'diff' ? diffLoading : loading}
            onClick={() => {
              if (dockTab === 'diff') setDiffTick(value => value + 1);
              else setAttempt(value => value + 1);
            }}
          />
          <div ref={moreMenuRef} className="wfd-more-anchor">
            <IconButton
              ref={moreTriggerRef}
              size="sm"
              label="更多"
              aria-haspopup="menu"
              aria-expanded={moreMenuOpen}
              icon={<Ellipsis size={16} strokeWidth={1.75} />}
              busy={revealing || openingTerminal || openingEditor}
              onClick={() => setMoreMenuOpen(open => !open)}
            />
            {moreMenuOpen && (
              <div className="menu wfd-more-menu" role="menu" aria-label="文件操作">
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  disabled={!connected || openingEditor}
                  onClick={() => {
                    setMoreMenuOpen(false);
                    void openEditor();
                  }}
                >
                  <ExternalLink size={14} strokeWidth={1.75} aria-hidden="true" />
                  <span>在编辑器中打开</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  disabled={!connected || revealing}
                  onClick={() => {
                    setMoreMenuOpen(false);
                    void revealInExplorer();
                  }}
                >
                  <FolderOpen size={14} strokeWidth={1.75} aria-hidden="true" />
                  <span>在文件夹中显示</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  disabled={!connected || openingTerminal}
                  onClick={() => {
                    setMoreMenuOpen(false);
                    void openInTerminal();
                  }}
                >
                  <Terminal size={14} strokeWidth={1.75} aria-hidden="true" />
                  <span>在终端中打开</span>
                </button>
                {!isDrawio && snapshot && (
                  <>
                    <hr className="menu-separator" />
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      disabled={!objectUrl}
                      onClick={() => {
                        setMoreMenuOpen(false);
                        download();
                      }}
                    >
                      <Download size={14} strokeWidth={1.75} aria-hidden="true" />
                      <span>下载文件</span>
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
          <IconButton size="sm" label="收起阅读" icon={<PanelRightClose size={16} strokeWidth={1.75} />} onClick={onClose} />
        </div>
      </header>

      {feedback?.error && (
        <div className="workspace-file-feedback error" role="alert">
          {feedback.text}
          <ErrorDetail text={feedback.detail} summary={feedback.text} />
        </div>
      )}

      {dockTab === 'diff' ? (
        <div className="material-dock-reading wfd-diff-pane" tabIndex={0} role="region" aria-label={`${displayName} Git 差异`}>
          <div className="material-dock-content">
            {!connected && <Notice compact tone="warning">连接已中断，恢复后自动刷新。</Notice>}
            {diffError && (
              <Notice
                compact
                tone="error"
                role="alert"
                detail={diffError.detail}
                action={
                  <Button size="sm" variant="quiet" disabled={!connected || diffLoading} onClick={() => setDiffTick(v => v + 1)}>
                    重试
                  </Button>
                }
              >
                {diffError.summary}
              </Notice>
            )}
            {diffLoading && !diffData ? (
              <InlineLoading>正在读取差异…</InlineLoading>
            ) : diffData?.binary ? (
              <EmptyState compact icon={<FileDiff size={24} strokeWidth={1.75} />} title="二进制文件，无法显示差异" />
            ) : diffData && diffData.text.trim() ? (
              <DiffView text={diffData.text} truncated={diffData.truncated} label={displayName} />
            ) : !diffLoading && !diffError ? (
              <EmptyState compact icon={<FileDiff size={24} strokeWidth={1.75} />} title="没有未提交的变更" />
            ) : null}
          </div>
        </div>
      ) : isDrawio ? (
        <div className="flex flex-1 flex-col min-h-0 min-w-0 overflow-hidden">
          {!connected && <Notice compact tone="warning">连接已中断，恢复后自动刷新。</Notice>}
          {/* [P2 #15] Never force-remount DiagramStudio on reload; pass reloadTrigger so sync.reload() runs without unmount-flush race. */}
          <DiagramStudio
            key={fullPath}
            projectId={projectId}
            path={fullPath}
            client={diagramClient}
            readOnly={!connected}
            visible={visible}
            expanded={expanded}
            reloadTrigger={attempt}
            onToggleExpand={onToggleExpand}
            onCiteSelection={(onQuote || onReferenceFile) && !quoteDisabled ? handleCiteDiagram : undefined}
            onRegisterMaterial={onRegisterMaterial}
            className="flex-1 min-h-0"
          />
        </div>
      ) : (
        <div
          className="material-dock-reading"
          ref={viewport}
          tabIndex={0}
          role="region"
          aria-label="工作区文件正文"
          {...scroll.events}
        >
          <div className="material-dock-content" ref={content}>
            {!connected && (
              <Notice compact tone="warning">
                {snapshot ? '连接已中断，已读取的内容保留。' : '连接已中断，恢复后自动读取。'}
              </Notice>
            )}
            {error && (
              <Notice
                tone="error"
                role="alert"
                detail={error.detail}
                action={
                  <Button size="sm" disabled={!connected || loading} onClick={() => setAttempt(value => value + 1)}>
                    重新读取
                  </Button>
                }
              >
                {error.summary}
              </Notice>
            )}
            {loading && !snapshot && <InlineLoading>正在读取文件…</InlineLoading>}
            {snapshot && (
              <TranscriptProvider instances={[]} onOpenFile={openBeside}>
                {current?.error ? (
                  <Notice tone="warning">{current.error}</Notice>
                ) : textFile && !current ? (
                  <InlineLoading>正在准备文件正文…</InlineLoading>
                ) : current?.text !== null && current?.text !== undefined ? (
                  <WorkspaceFileText
                    key={snapshot.read_at_ms}
                    snapshot={snapshot}
                    text={current.text}
                    displayText={current.displayText ?? current.text}
                    truncated={current.truncated}
                    target={target}
                    locateTarget={locateTarget}
                    reading={reading}
                    visible={visible}
                    onQuote={onQuote}
                    disabled={quoteDisabled || loading}
                    hideLineTools
                    jumpRequest={jumpRequest}
                    findRequest={findRequest}
                    onSourceInfo={handleSourceInfo}
                  />
                ) : pdf ? (
                  <>
                    <Notice
                      compact
                      tone="info"
                      action={onRegisterMaterial ? (
                        <Button
                          size="sm"
                          variant="secondary"
                          busy={registeringMaterial}
                          disabled={!connected || registeringMaterial}
                          onClick={() => void registerPdfAsMaterial()}
                        >
                          登记为项目资料
                        </Button>
                      ) : undefined}
                    >
                      {onRegisterMaterial
                        ? '登记为项目资料后，可解锁图表框选（bbox）引用、划选证据锚定与评论线程。'
                        : '在右侧抽屉「资料」中导入或打开此 PDF，可解锁图表框选（bbox）引用、划选证据锚定与评论线程。'}
                    </Notice>
                    <MaterialPdf
                      blob={snapshot.blob}
                      title={snapshot.file_name}
                      reading={reading}
                      visible={visible}
                      targetPage={locateTarget || !reading.pdf ? target.page : undefined}
                      onPageText={value => setPdfText({ snapshot, value })}
                      evidenceReferences={pdfEvidence}
                      onRemoveEvidence={draftPinRemover(evidence)}
                      removeEvidenceDisabled={evidence?.locked}
                    />
                  </>
                ) : image && objectUrl && !imageError ? (
                  <div className="wfd-image-viewer">
                    <div className="wfd-image-toolbar" role="toolbar" aria-label="图片工具">
                      <button
                        type="button"
                        className="wfd-img-btn"
                        aria-pressed={imgZoom === 'fit'}
                        title="适应窗口"
                        onClick={() => setImgZoom('fit')}
                      >
                        <Maximize size={14} strokeWidth={1.75} aria-hidden />
                        <span>适应</span>
                      </button>
                      <button
                        type="button"
                        className="wfd-img-btn tabular-nums"
                        aria-pressed={imgZoom === 100}
                        title="原始尺寸 1:1"
                        onClick={() => setImgZoom(100)}
                      >
                        <span>1:1</span>
                      </button>
                      <span className="wfd-img-sep" aria-hidden />
                      <button
                        type="button"
                        className="wfd-img-btn wfd-img-icon-btn"
                        aria-label="缩小图片"
                        title="缩小"
                        disabled={!canZoomOut}
                        onClick={() => stepImageZoom(-1)}
                      >
                        <Minus size={16} strokeWidth={1.75} aria-hidden />
                      </button>
                      <span className="wfd-img-zoom-readout tabular-nums">
                        {imgZoom === 'fit' ? '适应' : `${imgZoom}%`}
                      </span>
                      <button
                        type="button"
                        className="wfd-img-btn wfd-img-icon-btn"
                        aria-label="放大图片"
                        title="放大"
                        disabled={!canZoomIn}
                        onClick={() => stepImageZoom(1)}
                      >
                        <Plus size={16} strokeWidth={1.75} aria-hidden />
                      </button>
                      <span className="wfd-img-sep" aria-hidden />
                      <button
                        type="button"
                        className="wfd-img-btn"
                        aria-label="旋转 90 度"
                        title="旋转 90°"
                        onClick={rotateImage90}
                      >
                        <RotateCw size={14} strokeWidth={1.75} aria-hidden />
                        <span>{imgRotate === 0 ? '旋转' : `${imgRotate}°`}</span>
                      </button>
                    </div>
                    <figure
                      className="material-image static-image-canvas wfd-image-stage"
                      data-img-zoom={String(imgZoom)}
                      data-img-rotate={String(imgRotate)}
                    >
                      <img
                        src={objectUrl}
                        alt={snapshot.file_name}
                        onLoad={event => {
                          const el = event.currentTarget;
                          if (el.naturalWidth > 0 && el.naturalHeight > 0) {
                            setImageDims({ width: el.naturalWidth, height: el.naturalHeight });
                          }
                        }}
                        onError={() => setImageError(true)}
                      />
                    </figure>
                  </div>
                ) : imageError ? (
                  <Notice tone="warning">
                    图片暂时无法显示。
                    <Button size="sm" variant="quiet" onClick={() => setImageError(false)}>
                      重试
                    </Button>
                  </Notice>
                ) : !image ? (
                  <EmptyState
                    compact
                    icon={<FileText size={24} strokeWidth={1.75} />}
                    title="无法预览这种格式"
                    action={
                      objectUrl ? (
                        <Button size="sm" variant="quiet" icon={<Download size={14} strokeWidth={1.75} aria-hidden />} onClick={download}>
                          下载文件
                        </Button>
                      ) : undefined
                    }
                  />
                ) : null}
                {pdf && pageText && (
                  <section className="workspace-file-pdf-text" aria-label={`第 ${pageText.page} 页文字`}>
                    <header>
                      <h4>第 {pageText.page} 页文字</h4>
                      <FileQuoteAction
                        snapshot={snapshot}
                        body={pageBody}
                        text={pageText.text}
                        place={`PDF 第 ${pageText.page} 页`}
                        onQuote={onQuote}
                        disabled={quoteDisabled || loading}
                      />
                    </header>
                    {pageText.text ? (
                      <pre ref={pageBody} className="material-source-text" tabIndex={0}>
                        {pageText.text}
                      </pre>
                    ) : (
                      <p>本页没有文字，可继续看图。</p>
                    )}
                  </section>
                )}
              </TranscriptProvider>
            )}
          </div>
        </div>
      )}

      {!isDrawio && snapshot && (
        <footer className="workspace-file-status" aria-label="文件状态">
          <div className="workspace-file-status-meta">
            <span>{formatBytes(snapshot.byte_length)}</span>
            {imageDims && (
              <span className="tabular-nums">
                {imageDims.width} × {imageDims.height} px
              </span>
            )}
            {sourceInfo && (
              <span>
                {(sourceInfo.mode === 'source' || sourceInfo.mode === 'split') &&
                (sourceInfo.start > 1 || sourceInfo.end < sourceInfo.total)
                  ? `L${sourceInfo.start}–${sourceInfo.end} / ${sourceInfo.total} 行`
                  : `${sourceInfo.total} 行`}
              </span>
            )}
            {sourceInfo && <span>{sourceInfo.lineEnding}</span>}
            {sourceInfo && <span>UTF-8</span>}
            <span className="workspace-file-status-time">{fileReadTime(snapshot.read_at_ms)} 读取</span>
            {feedback && !feedback.error && (
              <span className="workspace-file-status-note" role="status">
                {feedback.text}
              </span>
            )}
          </div>
          {sourceInfo && sourceInfo.total > 0 && dockTab === 'file' && (
            <form
              className="workspace-file-status-jump"
              onSubmit={event => {
                event.preventDefault();
                submitJump();
              }}
            >
              <label>
                <span className="sr-only">跳到行</span>
                <input
                  type="number"
                  aria-label="跳到行"
                  min={1}
                  max={sourceInfo.total}
                  value={jumpInput}
                  placeholder="跳行…"
                  onChange={event => setJumpInput(event.target.value)}
                />
              </label>
            </form>
          )}
        </footer>
      )}
    </section>
  );

  if (!fileTree) {
    return readerSection;
  }

  return (
    <div
      className="wfd-split-layout"
      data-layout={layoutMode}
      data-tree-width={hasTreeSplit ? treeResize.width : undefined}
      data-tree-resizing={hasTreeSplit && treeResize.dragging ? 'true' : undefined}
    >
      <aside className="wfd-split-tree" aria-label="工作区文件树">
        {fileTree}
      </aside>
      {hasTreeSplit && (
        <div
          className="wfd-split-resizer"
          aria-label="调整文件树宽度"
          title="拖动调整宽度（双击恢复默认）"
          data-dragging={treeResize.dragging ? 'true' : undefined}
          {...treeResize.handleProps}
        />
      )}
      {readerSection}
    </div>
  );
}
