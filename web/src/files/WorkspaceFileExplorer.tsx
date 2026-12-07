import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
} from 'react';
import {
  AtSign,
  BookOpen,
  CaseSensitive,
  ChevronRight,
  ChevronsDownUp,
  Copy,
  ExternalLink,
  FileCode,
  FileCog,
  FileJson,
  FileKey2,
  FileText,
  Filter,
  Folder,
  FolderOpen,
  FolderTree,
  Image,
  LoaderCircle,
  Palette,
  RefreshCw,
  Search,
  Table2,
  Terminal,
  TextSearch,
  Workflow,
  X,
  type LucideIcon,
} from 'lucide-react';
import {
  ApiError,
  asApiError,
  type ApiClient,
  type WorkspaceDirEntriesResponse,
  type WorkspaceDirEntry,
} from '../api';
import { Button, EmptyState, ErrorDetail, IconButton, InlineLoading, Notice, errorDetail, publishToast } from '../ui';
import type { WorkspaceFileMatch } from './types';

export type WorkspaceGrepMatch = {
  line: number;
  column?: number;
  text: string;
};

export type WorkspaceGrepFileGroup = {
  path: string;
  matches: WorkspaceGrepMatch[];
};

type RawGrepResponse = {
  items?: Array<{
    path: string;
    line: number;
    column?: number;
    text?: string;
    line_text?: string;
    preview?: string;
  }>;
  files?: Array<{
    path: string;
    matches?: Array<{
      line: number;
      column?: number;
      text?: string;
      line_text?: string;
      preview?: string;
    }>;
  }>;
  groups?: Array<{
    path: string;
    matches?: Array<{
      line: number;
      column?: number;
      text?: string;
      line_text?: string;
      preview?: string;
    }>;
  }>;
  total_matches?: number;
  truncated?: boolean;
};

type GrepCapableApi = ApiClient & {
  grepWorkspaceFiles?: (
    projectId: string,
    options: { q: string; caseSensitive?: boolean; pathGlob?: string },
    signal?: AbortSignal,
  ) => Promise<RawGrepResponse>;
};

type EntriesCapableApi = ApiClient & {
  listWorkspaceEntries?: (
    projectId: string,
    dir?: string,
    signal?: AbortSignal,
  ) => Promise<WorkspaceDirEntriesResponse>;
};

export type ExplorerMode = 'tree' | 'search';

export const PRISMLAB_WORKSPACE_FILE_MIME = 'application/x-prismlab-workspace-file';

export type WorkspaceFileExplorerProps = {
  api: ApiClient;
  projectId: string;
  activePath?: string | null;
  connected: boolean;
  /** Whether the explorer surface is currently visible (defaults to `true`). */
  visible?: boolean;
  onOpenFile: (path: string, line?: number) => void;
  onQuotePath?: (path: string) => void;
  onQuoteFile?: (path: string, line?: number) => void;
  onOpenDiagrams?: () => void;
  /** Increment to jump straight into focused full-text search mode (`Ctrl+Shift+F`). */
  searchModeRequest?: number;
  /** Running agent file read/write activity keyed by relative path. */
  activeFilePaths?: ReadonlyMap<string, 'read' | 'write'>;
  /** Working-tree Git status letters (`M`, `A`, `D`, `R`, `U`, etc.) keyed by relative path. */
  gitFileStatuses?: ReadonlyMap<string, string>;
};

type DirNode = {
  kind: 'dir';
  name: string;
  path: string;
  rawPath: string;
  children: TreeNode[];
  fileCount?: number;
  isNoise: boolean;
  isLoaded: boolean;
  isLoading: boolean;
  isTruncated: boolean;
  error?: string;
};

type FileNode = {
  kind: 'file';
  name: string;
  path: string;
  rawPath: string;
  isNoise: boolean;
  isSecret: boolean;
  ftype: FileChannel;
};

type TreeNode = DirNode | FileNode;

export type FileChannel =
  | 'dir'
  | 'code'
  | 'markup'
  | 'style'
  | 'data'
  | 'doc'
  | 'media'
  | 'shell'
  | 'secret';

type ContextMenuState = {
  kind: 'dir' | 'file';
  path: string;
  rawPath: string;
  name: string;
  placement: 'top' | 'bottom';
};

const CODE_EXT = new Set([
  'py', 'pyi', 'pyw', 'ts', 'tsx', 'mts', 'cts', 'js', 'jsx', 'mjs', 'cjs',
  'rs', 'go', 'c', 'cc', 'cpp', 'cxx', 'h', 'hpp', 'hh', 'java', 'kt', 'kts',
  'swift', 'rb', 'php', 'lua', 'zig', 'r', 'jl', 'm', 'scala', 'cs', 'dart',
  'ex', 'exs', 'hs', 'ml', 'nix', 'vue', 'svelte', 'ipynb', 'sql', 'graphql',
  'gql', 'proto', 'wasm',
]);
const MARKUP_EXT = new Set(['html', 'htm', 'xml', 'xhtml', 'svg', 'tex', 'bib', 'sty', 'cls', 'drawio', 'plist']);
const STYLE_EXT = new Set(['css', 'scss', 'sass', 'less', 'styl', 'pcss']);
const DATA_EXT = new Set([
  'json', 'jsonc', 'json5', 'toml', 'yaml', 'yml', 'csv', 'tsv', 'parquet',
  'xlsx', 'xls', 'feather', 'arrow', 'jsonl', 'ndjson', 'ini', 'cfg', 'conf',
  'lock', 'sqlite', 'db', 'hdf5', 'h5', 'npy', 'npz',
]);
const DOC_EXT = new Set(['md', 'mdx', 'txt', 'rst', 'adoc', 'pdf', 'doc', 'docx', 'rtf', 'org', 'log']);
const MEDIA_EXT = new Set([
  'png', 'jpg', 'jpeg', 'gif', 'webp', 'avif', 'bmp', 'ico', 'tif', 'tiff',
  'mp4', 'webm', 'mov', 'mp3', 'wav', 'ogg', 'flac', 'woff', 'woff2', 'ttf', 'otf',
]);
const SHELL_EXT = new Set(['sh', 'bash', 'zsh', 'fish', 'ps1', 'psm1', 'psd1', 'bat', 'cmd', 'mk']);
const SHELL_NAMES = new Set(['dockerfile', 'makefile', 'justfile', 'cmakelists.txt', 'vagrantfile', 'procfile']);

const NOISE_SEGMENTS = new Set([
  'node_modules',
  'target',
  'dist',
  'build',
  '.git',
  '__pycache__',
  '.venv',
  'venv',
  '.next',
  '.nuxt',
  '.turbo',
  '.cache',
  'coverage',
]);

const NOISE_FILES = new Set([
  'package-lock.json',
  'pnpm-lock.yaml',
  'yarn.lock',
  'cargo.lock',
  'poetry.lock',
  'uv.lock',
  'composer.lock',
  'gemfile.lock',
  'pipfile.lock',
  'bun.lockb',
  'bun.lock',
  '.ds_store',
  'thumbs.db',
]);

const SECRET_EXACT = new Set([
  '.env',
  '.npmrc',
  '.pypirc',
  '.netrc',
  'id_rsa',
  'id_dsa',
  'id_ecdsa',
  'id_ed25519',
]);

const EXPANDED_STORAGE_PREFIX = 'prismlab:explorer-expanded:';

function normalizePath(value: string): string {
  return value.replace(/\\/g, '/').replace(/^\.\//, '').replace(/\/+$/, '');
}

function isSecretFileName(fileName: string): boolean {
  const lower = fileName.toLowerCase();
  if (SECRET_EXACT.has(lower)) return true;
  if (lower.startsWith('.env.') && lower !== '.env.example' && lower !== '.env.sample' && lower !== '.env.template') {
    return true;
  }
  if (lower.startsWith('id_rsa') || lower.startsWith('id_ed25519') || lower.startsWith('id_ecdsa')) {
    return true;
  }
  if (lower.endsWith('.key') || lower.endsWith('.pem') || lower.endsWith('.p12') || lower.endsWith('.pfx') || lower.endsWith('.jks')) {
    return true;
  }
  return false;
}

function isNoisePath(normalizedPath: string, fileName: string, isDir: boolean): boolean {
  const lowerName = fileName.toLowerCase();
  if (isDir && NOISE_SEGMENTS.has(lowerName)) return true;
  if (!isDir && (NOISE_FILES.has(lowerName) || lowerName.endsWith('.lock'))) return true;
  const segments = normalizedPath.toLowerCase().split('/');
  for (let i = 0; i < segments.length; i += 1) {
    if (NOISE_SEGMENTS.has(segments[i])) return true;
  }
  return false;
}

export function classifyFileChannel(fileName: string): FileChannel {
  const lower = fileName.toLowerCase();
  if (isSecretFileName(lower)) return 'secret';
  if (lower.endsWith('.drawio') || lower.endsWith('.drawio.xml')) return 'markup';
  if (SHELL_NAMES.has(lower) || lower.startsWith('dockerfile.')) return 'shell';
  const dot = lower.lastIndexOf('.');
  const ext = dot > 0 ? lower.slice(dot + 1) : '';
  if (!ext) {
    if (lower === 'readme' || lower === 'license' || lower === 'changelog') return 'doc';
    return 'doc';
  }
  if (CODE_EXT.has(ext)) return 'code';
  if (MARKUP_EXT.has(ext)) return 'markup';
  if (STYLE_EXT.has(ext)) return 'style';
  if (DATA_EXT.has(ext)) return 'data';
  if (MEDIA_EXT.has(ext)) return 'media';
  if (SHELL_EXT.has(ext)) return 'shell';
  if (DOC_EXT.has(ext)) return 'doc';
  return 'doc';
}

function fileIconFor(fileName: string, channel: FileChannel): LucideIcon {
  const lower = fileName.toLowerCase();
  if (channel === 'secret') return FileKey2;
  if (lower.endsWith('.drawio') || lower.endsWith('.drawio.xml')) return Workflow;
  if (channel === 'media') return Image;
  if (channel === 'style') return Palette;
  if (channel === 'shell') return Terminal;
  if (channel === 'data') {
    const dot = lower.lastIndexOf('.');
    const ext = dot > 0 ? lower.slice(dot + 1) : '';
    if (ext === 'csv' || ext === 'tsv' || ext === 'xlsx' || ext === 'xls' || ext === 'parquet') {
      return Table2;
    }
    if (ext === 'toml' || ext === 'yaml' || ext === 'yml' || ext === 'ini' || ext === 'cfg' || ext === 'conf' || ext === 'lock') {
      return FileCog;
    }
    return FileJson;
  }
  if (channel === 'code') return FileCode;
  if (channel === 'markup') {
    return lower.endsWith('.tex') || lower.endsWith('.bib') ? BookOpen : FileCode;
  }
  if (lower.endsWith('.pdf')) return BookOpen;
  return FileText;
}

function normalizeGitBadge(raw: string | undefined): string | null {
  if (!raw) return null;
  const trimmed = raw.trim().toUpperCase();
  if (!trimmed) return null;
  if (trimmed === '??' || trimmed === '?') return 'U';
  const first = trimmed[0];
  if (first === 'M' || first === 'A' || first === 'D' || first === 'R' || first === 'U' || first === 'C') {
    return first;
  }
  return first;
}

function gitStatusTitle(code: string): string {
  switch (code) {
    case 'M': return '已修改';
    case 'A': return '已新增';
    case 'D': return '已删除';
    case 'R': return '已重命名';
    case 'U': return '未跟踪';
    case 'C': return '已复制';
    default: return `Git 状态 ${code}`;
  }
}

function readPersistedExpanded(projectId: string): Set<string> | null {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return null;
    const raw = window.localStorage.getItem(`${EXPANDED_STORAGE_PREFIX}${projectId}`);
    if (raw === null) return null;
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return null;
    return new Set(parsed.filter((item): item is string => typeof item === 'string' && item.length > 0));
  } catch {
    return null;
  }
}

function writePersistedExpanded(projectId: string, dirs: ReadonlySet<string>): void {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return;
    window.localStorage.setItem(`${EXPANDED_STORAGE_PREFIX}${projectId}`, JSON.stringify([...dirs]));
  } catch {
    /* ignore storage quota / privacy mode errors */
  }
}

function buildTree(items: readonly WorkspaceFileMatch[]): { roots: TreeNode[]; allDirs: string[]; topDirs: string[] } {
  type MutableDir = { name: string; path: string; dirs: Map<string, MutableDir>; files: Map<string, FileNode> };
  const root: MutableDir = { name: '', path: '', dirs: new Map(), files: new Map() };

  for (const item of items) {
    const normalized = normalizePath(item.path);
    if (!normalized) continue;
    const parts = normalized.split('/').filter(Boolean);
    if (!parts.length) continue;
    let current = root;
    for (let index = 0; index < parts.length - 1; index++) {
      const part = parts[index];
      const nextPath = current.path ? `${current.path}/${part}` : part;
      let child = current.dirs.get(part);
      if (!child) {
        child = { name: part, path: nextPath, dirs: new Map(), files: new Map() };
        current.dirs.set(part, child);
      }
      current = child;
    }
    const fileName = parts[parts.length - 1];
    if (!current.files.has(fileName)) {
      const ftype = classifyFileChannel(fileName);
      current.files.set(fileName, {
        kind: 'file',
        name: fileName,
        path: normalized,
        rawPath: item.path,
        isNoise: isNoisePath(normalized, fileName, false),
        isSecret: ftype === 'secret',
        ftype,
      });
    }
  }

  const allDirs: string[] = [];
  const compare = (left: string, right: string) => left.localeCompare(right, undefined, { numeric: true, sensitivity: 'base' });

  function finalize(dir: MutableDir): TreeNode[] {
    const folders: DirNode[] = [...dir.dirs.values()]
      .sort((a, b) => compare(a.name, b.name))
      .map(child => {
        allDirs.push(child.path);
        const children = finalize(child);
        const fileCount = children.reduce((sum, node) => sum + (node.kind === 'dir' ? (node.fileCount ?? 0) : 1), 0);
        return {
          kind: 'dir',
          name: child.name,
          path: child.path,
          rawPath: child.path,
          children,
          fileCount,
          isNoise: isNoisePath(child.path, child.name, true),
          isLoaded: true,
          isLoading: false,
          isTruncated: false,
        };
      });
    const files: FileNode[] = [...dir.files.values()].sort((a, b) => compare(a.name, b.name));
    return [...folders, ...files];
  }

  const roots = finalize(root);
  const topDirs = roots.flatMap(node => (node.kind === 'dir' && !node.isNoise ? [node.path] : []));
  return { roots, allDirs, topDirs };
}

function buildLazyTree(
  dirEntries: Record<string, WorkspaceDirEntry[]>,
  dirTruncated: Record<string, boolean>,
  loadingDirs: ReadonlySet<string>,
  dirErrors: Record<string, string>,
  expanded: ReadonlySet<string>,
): { roots: TreeNode[]; allDirs: string[] } {
  const allDirs: string[] = [];

  function buildDirChildren(dirPath: string): TreeNode[] {
    const entries = dirEntries[dirPath] ?? [];
    const nodes: TreeNode[] = [];
    const seenDirs = new Set<string>();
    const seenFiles = new Set<string>();

    for (const entry of entries) {
      const normalized = normalizePath(entry.path);
      if (!normalized) continue;
      const slash = normalized.lastIndexOf('/');
      const name = entry.name || (slash >= 0 ? normalized.slice(slash + 1) : normalized);
      if (entry.kind === 'dir') {
        if (seenDirs.has(normalized)) continue;
        seenDirs.add(normalized);
        allDirs.push(normalized);
        const isLoaded = Object.prototype.hasOwnProperty.call(dirEntries, normalized);
        const childItems = isLoaded ? dirEntries[normalized] : undefined;
        const children = expanded.has(normalized) && isLoaded ? buildDirChildren(normalized) : [];
        nodes.push({
          kind: 'dir',
          name,
          path: normalized,
          rawPath: entry.path,
          children,
          fileCount: childItems ? childItems.length : undefined,
          isNoise: isNoisePath(normalized, name, true),
          isLoaded,
          isLoading: loadingDirs.has(normalized),
          isTruncated: Boolean(dirTruncated[normalized]),
          error: dirErrors[normalized],
        });
      } else {
        if (seenFiles.has(normalized)) continue;
        seenFiles.add(normalized);
        const ftype = classifyFileChannel(name);
        nodes.push({
          kind: 'file',
          name,
          path: normalized,
          rawPath: entry.path,
          isNoise: isNoisePath(normalized, name, false),
          isSecret: ftype === 'secret',
          ftype,
        });
      }
    }
    return nodes;
  }

  const roots = buildDirChildren('');
  return { roots, allDirs };
}

function collectVisibleExpandedDirs(
  dirEntries: Record<string, WorkspaceDirEntry[]>,
  expanded: ReadonlySet<string>,
): string[] {
  const result: string[] = [];
  const seen = new Set<string>();
  function visit(dirPath: string) {
    const entries = dirEntries[dirPath];
    if (!entries) return;
    for (const entry of entries) {
      if (entry.kind !== 'dir') continue;
      const norm = normalizePath(entry.path);
      if (!norm || seen.has(norm) || !expanded.has(norm)) continue;
      seen.add(norm);
      result.push(norm);
      visit(norm);
    }
  }
  visit('');
  return result;
}

function ancestorDirs(path: string | null | undefined): string[] {
  if (!path) return [];
  const parts = normalizePath(path).split('/').filter(Boolean);
  const dirs: string[] = [];
  for (let index = 0; index < parts.length - 1; index++) {
    dirs.push(index === 0 ? parts[0] : `${dirs[index - 1]}/${parts[index]}`);
  }
  return dirs;
}

function normalizeGrepResponse(payload: RawGrepResponse): {
  groups: WorkspaceGrepFileGroup[];
  totalMatches: number;
  truncated: boolean;
} {
  const byFile = new Map<string, WorkspaceGrepMatch[]>();
  const rawGroups = payload.files ?? payload.groups;
  if (Array.isArray(rawGroups)) {
    for (const group of rawGroups) {
      if (!group || typeof group.path !== 'string') continue;
      const list = byFile.get(group.path) ?? [];
      for (const m of group.matches ?? []) {
        const text = m.text ?? m.line_text ?? m.preview ?? '';
        list.push({ line: m.line, column: m.column, text });
      }
      byFile.set(group.path, list);
    }
  } else if (Array.isArray(payload.items)) {
    for (const item of payload.items) {
      if (!item || typeof item.path !== 'string') continue;
      const list = byFile.get(item.path) ?? [];
      const text = item.text ?? item.line_text ?? item.preview ?? '';
      list.push({ line: item.line, column: item.column, text });
      byFile.set(item.path, list);
    }
  }
  const groups: WorkspaceGrepFileGroup[] = [];
  let computedTotal = 0;
  for (const [path, matches] of byFile.entries()) {
    if (matches.length === 0) continue;
    computedTotal += matches.length;
    groups.push({ path, matches });
  }
  return {
    groups,
    totalMatches: payload.total_matches ?? computedTotal,
    truncated: Boolean(payload.truncated),
  };
}

function renderHighlightedExcerpt(lineText: string, query: string, caseSensitive: boolean): ReactNode {
  if (!query) return lineText;
  const haystack = caseSensitive ? lineText : lineText.toLowerCase();
  const needle = caseSensitive ? query : query.toLowerCase();
  if (!needle) return lineText;
  const parts: ReactNode[] = [];
  let cursor = 0;
  let matchIndex = haystack.indexOf(needle, cursor);
  let keyIdx = 0;
  while (matchIndex >= 0 && keyIdx < 32) {
    if (matchIndex > cursor) {
      parts.push(lineText.slice(cursor, matchIndex));
    }
    parts.push(
      <mark key={keyIdx++} className="wfe-grep-mark">
        {lineText.slice(matchIndex, matchIndex + needle.length)}
      </mark>,
    );
    cursor = matchIndex + needle.length;
    matchIndex = haystack.indexOf(needle, cursor);
  }
  if (cursor < lineText.length) {
    parts.push(lineText.slice(cursor));
  }
  return parts.length > 0 ? parts : lineText;
}

async function runWorkspaceGrep(
  api: ApiClient,
  projectId: string,
  options: { q: string; caseSensitive: boolean; pathGlob?: string },
  signal: AbortSignal,
): Promise<RawGrepResponse> {
  const grepApi = api as GrepCapableApi;
  if (typeof grepApi.grepWorkspaceFiles === 'function') {
    return grepApi.grepWorkspaceFiles(projectId, options, signal);
  }
  // Fallback direct transport call if api.ts hasn't exposed grepWorkspaceFiles yet.
  const params = new URLSearchParams({ q: options.q });
  if (options.caseSensitive) params.set('case_sensitive', '1');
  if (options.pathGlob) params.set('path_glob', options.pathGlob);
  const url = `${api.baseUrl}/projects/${encodeURIComponent(projectId)}/files/grep?${params}`;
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
    throw new ApiError('grep_unavailable', '当前本地服务版本尚未启用工作区全文搜索接口。', response.status);
  }
  let payload: unknown = null;
  try {
    payload = await response.json();
  } catch {
    throw new ApiError('invalid_response', '全文搜索返回了无法解析的响应。', response.status);
  }
  if (!response.ok) {
    const err = (payload as { error?: { code?: string; message?: string } } | null)?.error;
    throw new ApiError(err?.code ?? 'grep_failed', err?.message ?? '工作区全文搜索失败，请重试。', response.status);
  }
  return (payload ?? {}) as RawGrepResponse;
}

export function WorkspaceFileExplorer({
  api,
  projectId,
  activePath = null,
  connected,
  visible = true,
  onOpenFile,
  onQuotePath,
  onQuoteFile,
  onOpenDiagrams,
  searchModeRequest = 0,
  activeFilePaths,
  gitFileStatuses,
}: WorkspaceFileExplorerProps): ReactElement {
  const [mode, setMode] = useState<ExplorerMode>('tree');
  const [query, setQuery] = useState('');
  const [debouncedQuery, setDebouncedQuery] = useState('');
  const [items, setItems] = useState<WorkspaceFileMatch[]>([]);
  const [truncated, setTruncated] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [searchLoaded, setSearchLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [refreshTick, setRefreshTick] = useState(0);
  const [dirEntries, setDirEntries] = useState<Record<string, WorkspaceDirEntry[]>>({});
  const [dirTruncated, setDirTruncated] = useState<Record<string, boolean>>({});
  const [loadingDirs, setLoadingDirs] = useState<Set<string>>(() => new Set());
  const [dirErrors, setDirErrors] = useState<Record<string, string>>({});
  const [expanded, setExpanded] = useState<Set<string>>(() => {
    const saved = readPersistedExpanded(projectId);
    const activeAncestors = ancestorDirs(activePath ? normalizePath(activePath) : null);
    return new Set([...(saved ?? []), ...activeAncestors]);
  });
  const [searchCollapsed, setSearchCollapsed] = useState<Set<string>>(() => new Set());
  const [revealingPath, setRevealingPath] = useState<string | null>(null);
  const [openingTerminal, setOpeningTerminal] = useState(false);
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);

  // Full-text grep state
  const [grepQuery, setGrepQuery] = useState('');
  const [debouncedGrepQuery, setDebouncedGrepQuery] = useState('');
  const [grepCaseSensitive, setGrepCaseSensitive] = useState(false);
  const [grepGlobOpen, setGrepGlobOpen] = useState(false);
  const [grepGlob, setGrepGlob] = useState('');
  const [debouncedGrepGlob, setDebouncedGrepGlob] = useState('');
  const [grepGroups, setGrepGroups] = useState<WorkspaceGrepFileGroup[]>([]);
  const [grepTotalMatches, setGrepTotalMatches] = useState(0);
  const [grepTruncated, setGrepTruncated] = useState(false);
  const [grepLoading, setGrepLoading] = useState(false);
  const [grepLoaded, setGrepLoaded] = useState(false);
  const [grepError, setGrepError] = useState('');
  const [grepCollapsedFiles, setGrepCollapsedFiles] = useState<Set<string>>(() => new Set());
  const [grepRefreshTick, setGrepRefreshTick] = useState(0);

  const rootRef = useRef<HTMLElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const treeRef = useRef<HTMLUListElement>(null);
  const grepInputRef = useRef<HTMLInputElement>(null);
  const contextTriggerRef = useRef<HTMLElement | null>(null);
  const seededProject = useRef<string | null>(null);
  const lastSearchModeReqRef = useRef(0);
  const pendingSearchFocusRef = useRef(false);
  const typeaheadRef = useRef<{ buffer: string; timer: number | null }>({ buffer: '', timer: null });
  const dirAbortMapRef = useRef<Map<string, AbortController>>(new Map());
  const dirEntriesRef = useRef(dirEntries);
  dirEntriesRef.current = dirEntries;
  const loadingDirsRef = useRef(loadingDirs);
  loadingDirsRef.current = loadingDirs;
  const expandedRef = useRef(expanded);
  expandedRef.current = expanded;
  const connectedRef = useRef(connected);
  connectedRef.current = connected;
  const directorySessionRef = useRef(0);
  const lastDirectoryLoadRef = useRef<{ projectId: string; api: ApiClient; refreshTick: number } | null>(null);

  const hasDirectoryEntriesApi = typeof (api as EntriesCapableApi).listWorkspaceEntries === 'function';
  const filtering = debouncedQuery.length > 0;
  const useDirectoryEntries = !filtering && hasDirectoryEntriesApi;

  const abortAllDirRequests = useCallback(() => {
    for (const controller of dirAbortMapRef.current.values()) {
      controller.abort();
    }
    dirAbortMapRef.current.clear();
  }, []);

  const fetchDirectory = useCallback(
    (dirPath: string, options?: { force?: boolean; session?: number }) => {
      const key = dirPath ? normalizePath(dirPath) : '';
      const listEntries = (api as EntriesCapableApi).listWorkspaceEntries;
      if (!connectedRef.current || typeof listEntries !== 'function') return;
      if (
        !options?.force &&
        (Object.prototype.hasOwnProperty.call(dirEntriesRef.current, key) ||
          loadingDirsRef.current.has(key) ||
          dirAbortMapRef.current.has(key))
      ) {
        return;
      }
      dirAbortMapRef.current.get(key)?.abort();
      const controller = new AbortController();
      dirAbortMapRef.current.set(key, controller);
      const session = options?.session ?? directorySessionRef.current;

      setLoadingDirs(prev => {
        if (prev.has(key)) return prev;
        const next = new Set(prev);
        next.add(key);
        loadingDirsRef.current = next;
        return next;
      });
      setDirErrors(prev => {
        if (!Object.prototype.hasOwnProperty.call(prev, key)) return prev;
        const next = { ...prev };
        delete next[key];
        return next;
      });
      if (key === '') {
        setLoading(true);
        setError('');
      }

      listEntries
        .call(api, projectId, key, controller.signal)
        .then(result => {
          if (directorySessionRef.current !== session || controller.signal.aborted) return;
          const nextEntries = Array.isArray(result.items) ? result.items : [];
          const nextTruncated = Boolean(result.truncated);
          setDirEntries(prev => {
            const next = { ...prev, [key]: nextEntries };
            dirEntriesRef.current = next;
            return next;
          });
          setDirTruncated(prev => ({ ...prev, [key]: nextTruncated }));
          if (key === '') {
            setLoaded(true);
          }
        })
        .catch(failed => {
          if (directorySessionRef.current !== session || controller.signal.aborted) return;
          const err = asApiError(failed);
          if (err.code === 'aborted') return;
          // Raw text only: the screen shows a fixed sentence and keeps this behind 「详情」.
          const raw = errorDetail(failed) || err.message;
          if (key === '') {
            setError(raw);
          } else {
            setDirErrors(prev => ({ ...prev, [key]: raw }));
          }
        })
        .finally(() => {
          if (dirAbortMapRef.current.get(key) === controller) {
            dirAbortMapRef.current.delete(key);
          }
          if (directorySessionRef.current !== session) return;
          setLoadingDirs(prev => {
            if (!prev.has(key)) return prev;
            const next = new Set(prev);
            next.delete(key);
            loadingDirsRef.current = next;
            return next;
          });
          if (key === '') {
            setLoading(false);
          }
        });
    },
    [api, projectId],
  );

  const retryDirectory = useCallback(
    (dirPath: string) => {
      if (!connectedRef.current) return;
      fetchDirectory(dirPath, { force: true, session: directorySessionRef.current });
    },
    [fetchDirectory],
  );

  // Clean up any in-flight directory requests on unmount.
  useEffect(() => () => {
    directorySessionRef.current += 1;
    abortAllDirRequests();
  }, [abortAllDirRequests]);

  // Reset per-project state while restoring persisted expansion memory.
  useEffect(() => {
    directorySessionRef.current += 1;
    abortAllDirRequests();
    lastDirectoryLoadRef.current = null;
    seededProject.current = null;
    const saved = readPersistedExpanded(projectId);
    const activeAncestors = ancestorDirs(activePath ? normalizePath(activePath) : null);
    setQuery('');
    setDebouncedQuery('');
    setItems([]);
    setTruncated(false);
    setDirEntries(() => {
      dirEntriesRef.current = {};
      return {};
    });
    setDirTruncated({});
    setLoadingDirs(() => {
      const empty = new Set<string>();
      loadingDirsRef.current = empty;
      return empty;
    });
    setDirErrors({});
    setLoaded(false);
    setSearchLoaded(false);
    setLoading(false);
    setError('');
    setExpanded(new Set([...(saved ?? []), ...activeAncestors]));
    setSearchCollapsed(new Set());
    setContextMenu(null);
    setGrepGroups([]);
    setGrepTotalMatches(0);
    setGrepTruncated(false);
    setGrepLoaded(false);
    setGrepError('');
    setGrepCollapsedFiles(new Set());
  }, [projectId, abortAllDirRequests]);

  useEffect(() => {
    if (!visible) setContextMenu(null);
  }, [visible]);

  // External Ctrl+Shift+F request switches straight into focused full-text search.
  useEffect(() => {
    if (searchModeRequest === lastSearchModeReqRef.current) return;
    lastSearchModeReqRef.current = searchModeRequest;
    pendingSearchFocusRef.current = true;
    setMode('search');
    if (visible) {
      pendingSearchFocusRef.current = false;
      window.requestAnimationFrame(() => {
        grepInputRef.current?.focus();
        grepInputRef.current?.select();
      });
    }
  }, [searchModeRequest, visible]);

  // Focus grep input when user switches into search mode (or becomes visible with pending Ctrl+Shift+F).
  useEffect(() => {
    if (!visible || mode !== 'search') return;
    const selectAll = pendingSearchFocusRef.current;
    pendingSearchFocusRef.current = false;
    const frame = window.requestAnimationFrame(() => {
      grepInputRef.current?.focus();
      if (selectAll) grepInputRef.current?.select();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [mode, visible]);

  // Debounce filename filter
  useEffect(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      setDebouncedQuery('');
      setSearchCollapsed(new Set());
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedQuery(trimmed);
      setSearchCollapsed(new Set());
    }, 180);
    return () => window.clearTimeout(timer);
  }, [query]);

  // Debounce full-text grep inputs
  useEffect(() => {
    const trimmedQ = grepQuery.trim();
    const trimmedGlob = grepGlob.trim();
    if (!trimmedQ) {
      setDebouncedGrepQuery('');
      setDebouncedGrepGlob(trimmedGlob);
      setGrepGroups([]);
      setGrepTotalMatches(0);
      setGrepTruncated(false);
      setGrepLoaded(false);
      setGrepError('');
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedGrepQuery(trimmedQ);
      setDebouncedGrepGlob(trimmedGlob);
    }, 240);
    return () => window.clearTimeout(timer);
  }, [grepQuery, grepGlob]);

  // Load workspace file tree (lazy directory entries when unfiltered, full search when filtering or mocked).
  useEffect(() => {
    if (useDirectoryEntries) {
      if (!connected) {
        directorySessionRef.current += 1;
        abortAllDirRequests();
        setLoadingDirs(() => {
          const empty = new Set<string>();
          loadingDirsRef.current = empty;
          return empty;
        });
        setLoading(false);
        return;
      }

      const prevLoad = lastDirectoryLoadRef.current;
      const isFreshContext = !prevLoad || prevLoad.projectId !== projectId || prevLoad.api !== api;
      const isManualRefresh = Boolean(prevLoad && !isFreshContext && prevLoad.refreshTick !== refreshTick);
      lastDirectoryLoadRef.current = { projectId, api, refreshTick };

      if (isFreshContext || isManualRefresh) {
        const visibleExpanded = isManualRefresh
          ? collectVisibleExpandedDirs(dirEntriesRef.current, expandedRef.current)
          : [];
        directorySessionRef.current += 1;
        abortAllDirRequests();
        const session = directorySessionRef.current;
        dirEntriesRef.current = {};
        setDirEntries({});
        setDirTruncated({});
        setDirErrors({});
        loadingDirsRef.current = new Set();
        setLoadingDirs(new Set());
        setLoaded(false);
        fetchDirectory('', { force: true, session });
        for (const dir of visibleExpanded) {
          fetchDirectory(dir, { force: true, session });
        }
      } else if (!Object.prototype.hasOwnProperty.call(dirEntriesRef.current, '')) {
        fetchDirectory('');
      } else {
        setLoading(false);
      }
      return;
    }

    // Abort any in-flight directory fetches while searching/disconnected without discarding completed cache.
    directorySessionRef.current += 1;
    abortAllDirRequests();
    setLoadingDirs(prev => {
      if (prev.size === 0) return prev;
      const empty = new Set<string>();
      loadingDirsRef.current = empty;
      return empty;
    });

    if (!connected) {
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    let active = true;
    const isFilterQuery = debouncedQuery.length > 0;
    if (isFilterQuery) setSearchLoaded(false);
    setLoading(true);
    setError('');
    api.workspaceFileSearch(projectId, debouncedQuery, controller.signal)
      .then(result => {
        if (!active) return;
        setItems(result.items);
        setTruncated(result.truncated);
        if (isFilterQuery) {
          setSearchLoaded(true);
        } else {
          setLoaded(true);
          if (seededProject.current !== projectId) {
            seededProject.current = projectId;
            const persisted = readPersistedExpanded(projectId);
            if (persisted !== null) {
              const merged = new Set([...persisted, ...ancestorDirs(activePath)]);
              setExpanded(merged);
            } else {
              const { topDirs } = buildTree(result.items);
              const initial = new Set([...topDirs, ...ancestorDirs(activePath)]);
              setExpanded(initial);
              writePersistedExpanded(projectId, initial);
            }
          }
        }
      })
      .catch(failed => {
        if (!active || controller.signal.aborted) return;
        const err = asApiError(failed);
        if (err.code === 'aborted') return;
        setError(errorDetail(failed) || err.message);
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
      controller.abort();
    };
  }, [api, projectId, debouncedQuery, connected, refreshTick, useDirectoryEntries, abortAllDirRequests, fetchDirectory]);

  // Lazily fetch visible expanded subdirectories that have not yet been cached or errored.
  useEffect(() => {
    if (!useDirectoryEntries || !connected) return;
    if (!Object.prototype.hasOwnProperty.call(dirEntries, '')) return;
    const visibleOpen = collectVisibleExpandedDirs(dirEntries, expanded);
    for (const dir of visibleOpen) {
      if (
        !Object.prototype.hasOwnProperty.call(dirEntries, dir) &&
        !loadingDirs.has(dir) &&
        !dirAbortMapRef.current.has(dir) &&
        !Object.prototype.hasOwnProperty.call(dirErrors, dir)
      ) {
        fetchDirectory(dir);
      }
    }
  }, [useDirectoryEntries, connected, dirEntries, expanded, loadingDirs, dirErrors, fetchDirectory]);

  // Execute workspace full-text grep when in search mode with query
  useEffect(() => {
    if (mode !== 'search' || !debouncedGrepQuery) {
      setGrepLoading(false);
      return;
    }
    if (!connected) {
      setGrepLoading(false);
      return;
    }
    const controller = new AbortController();
    let active = true;
    setGrepLoading(true);
    setGrepError('');
    runWorkspaceGrep(
      api,
      projectId,
      {
        q: debouncedGrepQuery,
        caseSensitive: grepCaseSensitive,
        ...(debouncedGrepGlob ? { pathGlob: debouncedGrepGlob } : {}),
      },
      controller.signal,
    )
      .then(payload => {
        if (!active) return;
        const parsed = normalizeGrepResponse(payload);
        setGrepGroups(parsed.groups);
        setGrepTotalMatches(parsed.totalMatches);
        setGrepTruncated(parsed.truncated);
        setGrepLoaded(true);
        setGrepCollapsedFiles(new Set());
      })
      .catch(failed => {
        if (!active || controller.signal.aborted) return;
        setGrepError(errorDetail(failed) || asApiError(failed).message);
      })
      .finally(() => {
        if (active) setGrepLoading(false);
      });
    return () => {
      active = false;
      controller.abort();
    };
  }, [api, projectId, mode, debouncedGrepQuery, debouncedGrepGlob, grepCaseSensitive, connected, grepRefreshTick]);

  const normalizedActive = useMemo(() => (activePath ? normalizePath(activePath) : null), [activePath]);

  // Reveal active file's ancestor directories automatically & persist.
  useEffect(() => {
    if (!normalizedActive) return;
    const dirs = ancestorDirs(normalizedActive);
    if (!dirs.length) return;
    setExpanded(current => {
      if (dirs.every(dir => current.has(dir))) return current;
      const next = new Set(current);
      for (const dir of dirs) next.add(dir);
      writePersistedExpanded(projectId, next);
      return next;
    });
  }, [normalizedActive, projectId]);

  // Dismiss context menu on outside pointerdown or Escape.
  useEffect(() => {
    if (!contextMenu) return;
    const frame = window.requestAnimationFrame(() => {
      const popover = rootRef.current?.querySelector<HTMLElement>('.wfe-context-popover');
      popover?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus({ preventScroll: true });
      popover?.scrollIntoView({ block: 'nearest' });
    });
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      const popover = rootRef.current?.querySelector('.wfe-context-popover');
      if (popover?.contains(target)) return;
      setContextMenu(null);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setContextMenu(null);
        contextTriggerRef.current?.focus();
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.cancelAnimationFrame(frame);
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [contextMenu]);

  // Clean up typeahead timeout on unmount
  useEffect(() => () => {
    if (typeaheadRef.current.timer !== null) {
      window.clearTimeout(typeaheadRef.current.timer);
    }
  }, []);

  // Derived normalized activity + Git maps (for files AND ancestor folders!)
  const { normalizedActivity, dirActivity } = useMemo(() => {
    const files = new Map<string, 'read' | 'write'>();
    const dirs = new Map<string, 'read' | 'write'>();
    if (!activeFilePaths || activeFilePaths.size === 0) {
      return { normalizedActivity: files, dirActivity: dirs };
    }
    for (const [rawPath, kind] of activeFilePaths.entries()) {
      const norm = normalizePath(rawPath);
      if (!norm) continue;
      const prev = files.get(norm);
      if (prev !== 'write') files.set(norm, kind);
      for (const ancestor of ancestorDirs(norm)) {
        const prevDir = dirs.get(ancestor);
        if (prevDir !== 'write') dirs.set(ancestor, kind);
      }
    }
    return { normalizedActivity: files, dirActivity: dirs };
  }, [activeFilePaths]);

  const { normalizedGit, dirtyDirs } = useMemo(() => {
    const files = new Map<string, string>();
    const dirs = new Set<string>();
    if (!gitFileStatuses || gitFileStatuses.size === 0) {
      return { normalizedGit: files, dirtyDirs: dirs };
    }
    for (const [rawPath, rawCode] of gitFileStatuses.entries()) {
      const norm = normalizePath(rawPath);
      const code = normalizeGitBadge(rawCode);
      if (!norm || !code) continue;
      files.set(norm, code);
      for (const ancestor of ancestorDirs(norm)) {
        dirs.add(ancestor);
      }
    }
    return { normalizedGit: files, dirtyDirs: dirs };
  }, [gitFileStatuses]);

  const searchTree = useMemo(() => buildTree(items), [items]);
  const lazyTree = useMemo(
    () => (useDirectoryEntries ? buildLazyTree(dirEntries, dirTruncated, loadingDirs, dirErrors, expanded) : null),
    [useDirectoryEntries, dirEntries, dirTruncated, loadingDirs, dirErrors, expanded],
  );
  const tree = lazyTree ?? searchTree;
  const activeLoaded = filtering ? searchLoaded : loaded;
  const lazyStats = useMemo(() => {
    const rootCount = dirEntries['']?.length ?? 0;
    let totalLoadedCount = 0;
    let anyTruncated = false;
    for (const key of Object.keys(dirEntries)) {
      totalLoadedCount += dirEntries[key]?.length ?? 0;
      if (dirTruncated[key]) anyTruncated = true;
    }
    return {
      rootCount,
      totalLoadedCount,
      rootTruncated: Boolean(dirTruncated['']),
      anyTruncated,
    };
  }, [dirEntries, dirTruncated]);

  const isDirOpen = useCallback(
    (dirPath: string) => (filtering ? !searchCollapsed.has(dirPath) : expanded.has(dirPath)),
    [filtering, searchCollapsed, expanded],
  );

  const toggleDir = useCallback(
    (dirPath: string) => {
      if (filtering) {
        setSearchCollapsed(current => {
          const next = new Set(current);
          if (next.has(dirPath)) next.delete(dirPath);
          else next.add(dirPath);
          return next;
        });
        return;
      }
      setExpanded(current => {
        const next = new Set(current);
        if (next.has(dirPath)) next.delete(dirPath);
        else next.add(dirPath);
        writePersistedExpanded(projectId, next);
        return next;
      });
    },
    [filtering, projectId],
  );

  const setDirExpanded = useCallback(
    (dirPath: string, open: boolean) => {
      if (filtering) {
        setSearchCollapsed(current => {
          const next = new Set(current);
          if (open) next.delete(dirPath);
          else next.add(dirPath);
          return next;
        });
        return;
      }
      setExpanded(current => {
        if (current.has(dirPath) === open) return current;
        const next = new Set(current);
        if (open) next.add(dirPath);
        else next.delete(dirPath);
        writePersistedExpanded(projectId, next);
        return next;
      });
    },
    [filtering, projectId],
  );

  function collapseAll() {
    if (filtering) {
      setSearchCollapsed(new Set(tree.allDirs));
    } else {
      const empty = new Set<string>();
      setExpanded(empty);
      writePersistedExpanded(projectId, empty);
    }
  }

  function handleQuote(rawPath: string, line?: number) {
    if (onQuoteFile) {
      onQuoteFile(rawPath, line);
      return;
    }
    if (onQuotePath) {
      onQuotePath(line ? `${rawPath}:${line}` : rawPath);
    }
  }

  async function copyPath(rawPath: string) {
    try {
      if (!navigator.clipboard?.writeText) throw new Error('clipboard_unavailable');
      await navigator.clipboard.writeText(rawPath);
      publishToast({ message: '已复制路径', tone: 'success', durationMs: 2000 });
    } catch {
      publishToast({ message: '复制路径失败，请检查剪贴板权限。', tone: 'error', durationMs: 3200 });
    }
  }

  async function revealPath(targetPath?: string) {
    if (!connected || revealingPath !== null) return;
    setRevealingPath(targetPath ?? '__root__');
    try {
      const result = await api.revealWorkspacePath(projectId, targetPath);
      if (!result.opened) {
        publishToast({ message: '打开文件夹失败，请重试。', tone: 'error', durationMs: 3200 });
        return;
      }
      publishToast({ message: '已在文件夹中显示', tone: 'success', durationMs: 2200 });
    } catch (failed) {
      publishToast({ message: '打开文件夹失败，请重试。', tone: 'error', durationMs: 3400, detail: errorDetail(failed) });
    } finally {
      setRevealingPath(null);
    }
  }

  async function openInEditor(targetPath: string) {
    if (!connected) return;
    try {
      const result = await api.openWorkspaceFileEditor(projectId, { path: targetPath });
      if (!result.opened) {
        publishToast({ message: '打开编辑器失败，请复制路径后手动打开。', tone: 'error', durationMs: 3400, detail: result.message });
        return;
      }
      publishToast({
        message: result.editor ? `已发送到 ${result.editor}` : '已发送到编辑器',
        tone: 'success',
        durationMs: 2200,
      });
    } catch (failed) {
      publishToast({
        message: asApiError(failed).code === 'editor_unavailable' ? '没有找到编辑器，请复制路径后手动打开。' : '打开编辑器失败，请复制路径后手动打开。',
        tone: 'error',
        durationMs: 3400,
        detail: errorDetail(failed),
      });
    }
  }

  async function openTerminalAt(targetPath?: string) {
    if (!connected || openingTerminal) return;
    setOpeningTerminal(true);
    try {
      const result = await api.openWorkspaceTerminal(projectId, targetPath);
      if (!result.opened) {
        publishToast({ message: '打开终端失败，请重试。', tone: 'error', durationMs: 3200 });
        return;
      }
      publishToast({
        message: result.terminal ? `已在 ${result.terminal} 中打开` : '已在终端中打开',
        tone: 'success',
        durationMs: 2400,
      });
    } catch (failed) {
      publishToast({ message: '打开终端失败，请重试。', tone: 'error', durationMs: 3400, detail: errorDetail(failed) });
    } finally {
      setOpeningTerminal(false);
    }
  }

  function openRowContextMenu(
    kind: 'dir' | 'file',
    path: string,
    rawPath: string,
    name: string,
    rowElement: HTMLElement,
  ) {
    const body = bodyRef.current;
    let placement: 'top' | 'bottom' = 'bottom';
    if (body) {
      const rowRect = rowElement.getBoundingClientRect();
      const bodyRect = body.getBoundingClientRect();
      const spaceBelow = bodyRect.bottom - rowRect.bottom;
      const spaceAbove = rowRect.top - bodyRect.top;
      if (spaceBelow < 180 && spaceAbove > spaceBelow) {
        placement = 'top';
      }
    }
    contextTriggerRef.current = rowElement.querySelector<HTMLElement>('.wfe-row-trigger') ?? rowElement;
    setContextMenu({ kind, path, rawPath, name, placement });
  }

  function closeContextMenu(restoreFocus = false) {
    setContextMenu(null);
    if (restoreFocus) {
      window.requestAnimationFrame(() => contextTriggerRef.current?.focus());
    }
  }

  function handleContextMenuKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];
    if (!buttons.length) return;
    const idx = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      buttons[idx < 0 ? 0 : (idx + 1) % buttons.length]?.focus();
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      buttons[idx < 0 ? buttons.length - 1 : (idx - 1 + buttons.length) % buttons.length]?.focus();
    } else if (event.key === 'Home') {
      event.preventDefault();
      buttons[0]?.focus();
    } else if (event.key === 'End') {
      event.preventDefault();
      buttons[buttons.length - 1]?.focus();
    }
  }

  // Local Ctrl+Shift+F shortcut inside the explorer container
  function handleRootKeyDown(event: KeyboardEvent<HTMLElement>) {
    if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === 'f') {
      event.preventDefault();
      setMode('search');
      window.requestAnimationFrame(() => {
        grepInputRef.current?.focus();
        grepInputRef.current?.select();
      });
    }
  }

  // Tree keyboard navigation: Arrows, Home/End, and alphanumeric typeahead jumping.
  function handleTreeKeyDown(event: KeyboardEvent<HTMLUListElement>) {
    if (contextMenu) return;
    const target = event.target as HTMLElement | null;
    if (!target || !target.classList.contains('wfe-row-trigger')) return;

    const triggers = [...(treeRef.current?.querySelectorAll<HTMLButtonElement>('.wfe-row-trigger') ?? [])];
    if (triggers.length === 0) return;
    const currentIndex = triggers.indexOf(target as HTMLButtonElement);
    if (currentIndex < 0) return;

    if (event.key === 'ArrowDown') {
      event.preventDefault();
      triggers[(currentIndex + 1) % triggers.length]?.focus();
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      triggers[(currentIndex - 1 + triggers.length) % triggers.length]?.focus();
      return;
    }
    if (event.key === 'Home') {
      event.preventDefault();
      triggers[0]?.focus();
      return;
    }
    if (event.key === 'End') {
      event.preventDefault();
      triggers[triggers.length - 1]?.focus();
      return;
    }

    const nodeKind = target.dataset.nodeKind;
    const nodePath = target.dataset.nodePath;
    if (event.key === 'ArrowRight' && nodeKind === 'dir' && nodePath) {
      event.preventDefault();
      if (!isDirOpen(nodePath)) {
        setDirExpanded(nodePath, true);
      } else {
        const next = triggers[currentIndex + 1];
        if (next && next.dataset.nodePath?.startsWith(`${nodePath}/`)) {
          next.focus();
        }
      }
      return;
    }
    if (event.key === 'ArrowLeft' && nodePath) {
      if (nodeKind === 'dir' && isDirOpen(nodePath)) {
        event.preventDefault();
        setDirExpanded(nodePath, false);
        return;
      }
      const slash = nodePath.lastIndexOf('/');
      if (slash > 0) {
        const parentPath = nodePath.slice(0, slash);
        const parentTrigger = triggers.find(
          btn => btn.dataset.nodeKind === 'dir' && btn.dataset.nodePath === parentPath,
        );
        if (parentTrigger) {
          event.preventDefault();
          parentTrigger.focus();
        }
      }
      return;
    }

    // Alphanumeric typeahead jump
    if (
      event.key.length === 1 &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      /^[a-zA-Z0-9._-]$/.test(event.key)
    ) {
      event.preventDefault();
      const state = typeaheadRef.current;
      if (state.timer !== null) window.clearTimeout(state.timer);
      const char = event.key.toLowerCase();
      state.buffer = state.buffer === char ? char : state.buffer + char;
      state.timer = window.setTimeout(() => {
        typeaheadRef.current.buffer = '';
        typeaheadRef.current.timer = null;
      }, 700);

      const searchPrefix = state.buffer;
      const startOffset = searchPrefix.length === 1 ? 1 : 0;
      for (let step = startOffset; step < triggers.length + startOffset; step += 1) {
        const candidate = triggers[(currentIndex + step) % triggers.length];
        const candidateName = (candidate.dataset.nodeName ?? '').toLowerCase();
        if (candidateName.startsWith(searchPrefix)) {
          candidate.focus();
          return;
        }
      }
      // Fallback: single-character match if accumulated prefix had no match
      if (searchPrefix.length > 1) {
        state.buffer = char;
        for (let step = 1; step <= triggers.length; step += 1) {
          const candidate = triggers[(currentIndex + step) % triggers.length];
          const candidateName = (candidate.dataset.nodeName ?? '').toLowerCase();
          if (candidateName.startsWith(char)) {
            candidate.focus();
            return;
          }
        }
      }
    }
  }

  const canQuote = Boolean(onQuoteFile || onQuotePath);

  function renderNodes(nodes: readonly TreeNode[], depth: number): ReactElement[] {
    const clampedDepth = String(Math.min(depth, 10));
    return nodes.map(node => {
      if (node.kind === 'dir') {
        const open = isDirOpen(node.path);
        const FolderIcon = open ? FolderOpen : Folder;
        const activity = dirActivity.get(node.path);
        const isDirtyDir = dirtyDirs.has(node.path);
        const menuOpen = contextMenu?.kind === 'dir' && contextMenu.path === node.path;
        const childDepth = String(Math.min(depth + 1, 10));
        const hasLazyStatus =
          useDirectoryEntries &&
          (node.isLoading ||
            Boolean(node.error) ||
            (node.isLoaded && (node.children.length === 0 || node.isTruncated)) ||
            (!connected && !node.isLoaded));
        const hasChildList = node.children.length > 0 || hasLazyStatus;

        return (
          <li key={`dir:${node.path}`} role="treeitem" aria-expanded={open}>
            <div
              className={`wfe-row is-dir${open ? ' is-open' : ''}`}
              data-depth={clampedDepth}
              data-ftype="dir"
              data-noise={node.isNoise ? 'true' : undefined}
              data-has-git={isDirtyDir ? 'true' : undefined}
              data-agent-activity={activity}
              data-menu-open={menuOpen ? 'true' : undefined}
              onContextMenu={event => {
                event.preventDefault();
                event.stopPropagation();
                openRowContextMenu('dir', node.path, node.rawPath, node.name, event.currentTarget);
              }}
            >
              <button
                type="button"
                className="wfe-row-trigger"
                data-node-kind="dir"
                data-node-path={node.path}
                data-node-name={node.name}
                title={node.rawPath}
                onClick={() => toggleDir(node.path)}
              >
                <ChevronRight className="wfe-chevron" size={12} strokeWidth={1.75} aria-hidden />
                <FolderIcon className="wfe-icon" data-ftype="dir" size={14} strokeWidth={1.75} aria-hidden />
                <span className="wfe-name">{node.name}</span>
                {activity && (
                  <span
                    className="wfe-activity-dot"
                    data-agent-activity={activity}
                    title={activity === 'write' ? 'Agent 正在写入' : 'Agent 正在读取'}
                    aria-label={activity === 'write' ? 'Agent 正在写入' : 'Agent 正在读取'}
                  />
                )}
                {isDirtyDir && (
                  <span className="wfe-git-dir-dot" title="包含 Git 变更" aria-label="包含 Git 变更" />
                )}
                {node.fileCount !== undefined && <span className="wfe-count">{node.fileCount}</span>}
              </button>
              <div className="wfe-row-actions">
                <button
                  type="button"
                  className="wfe-quick-action"
                  aria-label={`在文件夹中显示 ${node.name}`}
                  title="在文件夹中显示"
                  disabled={!connected || revealingPath !== null}
                  onClick={() => void revealPath(node.rawPath)}
                >
                  <FolderOpen size={16} strokeWidth={1.75} aria-hidden />
                </button>
              </div>
              {menuOpen && (
                <div
                  className="menu wfe-context-popover"
                  role="menu"
                  aria-label={`${node.name} 目录操作`}
                  data-placement={contextMenu.placement}
                  onKeyDown={handleContextMenuKeyDown}
                >
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      closeContextMenu(true);
                      toggleDir(node.path);
                    }}
                  >
                    <FolderOpen size={14} strokeWidth={1.75} aria-hidden />
                    <span>{open ? '折叠文件夹' : '展开文件夹'}</span>
                  </button>
                  {canQuote && (
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      onClick={() => {
                        closeContextMenu(true);
                        handleQuote(node.rawPath);
                      }}
                    >
                      <AtSign size={14} strokeWidth={1.75} aria-hidden />
                      <span>引用到对话</span>
                    </button>
                  )}
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      closeContextMenu(true);
                      void copyPath(node.rawPath);
                    }}
                  >
                    <Copy size={14} strokeWidth={1.75} aria-hidden />
                    <span>复制路径</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    disabled={!connected || revealingPath !== null}
                    onClick={() => {
                      closeContextMenu(true);
                      void revealPath(node.rawPath);
                    }}
                  >
                    <FolderOpen size={14} strokeWidth={1.75} aria-hidden />
                    <span>在文件夹中显示</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    disabled={!connected || openingTerminal}
                    onClick={() => {
                      closeContextMenu(true);
                      void openTerminalAt(node.rawPath);
                    }}
                  >
                    <Terminal size={14} strokeWidth={1.75} aria-hidden />
                    <span>在终端中打开</span>
                  </button>
                </div>
              )}
            </div>
            {open && hasChildList && (
              <ul className="wfe-tree" role="group" data-depth={childDepth}>
                {node.children.length > 0 && renderNodes(node.children, depth + 1)}
                {useDirectoryEntries && node.isLoading && (
                  <li role="none">
                    <div className="wfe-dir-status" data-depth={childDepth} role="status">
                      <LoaderCircle size={12} strokeWidth={1.75} className="spin" aria-hidden />
                      <span className="wfe-dir-status-text">正在读取…</span>
                    </div>
                  </li>
                )}
                {useDirectoryEntries && !node.isLoading && node.error && (
                  <li role="none">
                    <div className="wfe-dir-status is-error" data-depth={childDepth} role="alert">
                      <span className="wfe-dir-status-text">没有载入，请重试。</span>
                      <button
                        type="button"
                        className="wfe-dir-retry"
                        disabled={!connected}
                        onClick={() => retryDirectory(node.path)}
                      >
                        重试
                      </button>
                      <ErrorDetail text={node.error} />
                    </div>
                  </li>
                )}
                {useDirectoryEntries &&
                  !node.isLoading &&
                  !node.error &&
                  !connected &&
                  !node.isLoaded && (
                    <li role="none">
                      <div className="wfe-dir-status" data-depth={childDepth}>
                        <span className="wfe-dir-status-text">连接恢复后可读取。</span>
                      </div>
                    </li>
                  )}
                {useDirectoryEntries &&
                  !node.isLoading &&
                  !node.error &&
                  node.isLoaded &&
                  node.children.length === 0 && (
                    <li role="none">
                      <div className="wfe-dir-status" data-depth={childDepth}>
                        <span className="wfe-dir-status-text">空文件夹</span>
                      </div>
                    </li>
                  )}
                {useDirectoryEntries && !node.isLoading && node.isLoaded && node.isTruncated && (
                  <li role="none">
                    <div className="wfe-dir-status" data-depth={childDepth}>
                      <span className="wfe-dir-status-text">条目过多，已截断。</span>
                    </div>
                  </li>
                )}
              </ul>
            )}
          </li>
        );
      }

      const Icon = fileIconFor(node.name, node.ftype);
      const isActive = normalizedActive !== null && normalizedActive === node.path;
      const activity = normalizedActivity.get(node.path);
      const gitCode = normalizedGit.get(node.path);
      const menuOpen = contextMenu?.kind === 'file' && contextMenu.path === node.path;

      return (
        <li key={`file:${node.path}`} role="treeitem" aria-selected={isActive}>
          <div
            className={`wfe-row is-file${isActive ? ' is-active' : ''}`}
            data-depth={clampedDepth}
            data-ftype={node.ftype}
            data-noise={node.isNoise ? 'true' : undefined}
            data-secret={node.isSecret ? 'true' : undefined}
            data-git-dirty={gitCode ? 'true' : undefined}
            data-agent-activity={activity}
            data-menu-open={menuOpen ? 'true' : undefined}
            draggable={!menuOpen}
            onDragStart={event => {
              const target = event.target as HTMLElement | null;
              if (target?.closest('.wfe-context-popover, .wfe-row-actions')) {
                event.preventDefault();
                return;
              }
              event.dataTransfer.effectAllowed = 'copy';
              event.dataTransfer.setData(
                PRISMLAB_WORKSPACE_FILE_MIME,
                JSON.stringify({ path: node.path, name: node.name }),
              );
              event.dataTransfer.setData('text/plain', `@${node.path}`);
            }}
            onContextMenu={event => {
              event.preventDefault();
              event.stopPropagation();
              openRowContextMenu('file', node.path, node.rawPath, node.name, event.currentTarget);
            }}
          >
            <button
              type="button"
              className="wfe-row-trigger"
              data-node-kind="file"
              data-node-path={node.path}
              data-node-name={node.name}
              title={node.isSecret ? `${node.rawPath}（敏感凭据文件）` : node.rawPath}
              aria-current={isActive ? 'true' : undefined}
              onClick={() => onOpenFile(node.rawPath)}
            >
              <span className="wfe-file-spacer" aria-hidden />
              <Icon className="wfe-icon" data-ftype={node.ftype} size={14} strokeWidth={1.75} aria-hidden />
              <span className="wfe-name">{node.name}</span>
              {activity && (
                <span
                  className="wfe-activity-dot"
                  data-agent-activity={activity}
                  title={activity === 'write' ? 'Agent 正在写入' : 'Agent 正在读取'}
                  aria-label={activity === 'write' ? 'Agent 正在写入' : 'Agent 正在读取'}
                />
              )}
              {gitCode && (
                <span
                  className="wfe-git-badge"
                  data-git-status={gitCode}
                  title={gitStatusTitle(gitCode)}
                  aria-label={gitStatusTitle(gitCode)}
                >
                  {gitCode}
                </span>
              )}
            </button>
            <div className="wfe-row-actions">
              {canQuote && (
                <button
                  type="button"
                  className="wfe-quick-action"
                  aria-label={`引用 ${node.name} 到对话`}
                  title="引用到对话"
                  onClick={() => handleQuote(node.rawPath)}
                >
                  <AtSign size={16} strokeWidth={1.75} aria-hidden />
                </button>
              )}
              <button
                type="button"
                className="wfe-quick-action"
                aria-label={`在文件夹中显示 ${node.name}`}
                title="在文件夹中显示"
                disabled={!connected || revealingPath !== null}
                onClick={() => void revealPath(node.rawPath)}
              >
                <FolderOpen size={16} strokeWidth={1.75} aria-hidden />
              </button>
              <button
                type="button"
                className="wfe-quick-action"
                aria-label={`复制路径 ${node.name}`}
                title="复制路径"
                onClick={() => void copyPath(node.rawPath)}
              >
                <Copy size={16} strokeWidth={1.75} aria-hidden />
              </button>
            </div>
            {menuOpen && (
              <div
                className="menu wfe-context-popover"
                role="menu"
                aria-label={`${node.name} 文件操作`}
                data-placement={contextMenu.placement}
                onKeyDown={handleContextMenuKeyDown}
              >
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    closeContextMenu(false);
                    onOpenFile(node.rawPath);
                  }}
                >
                  <FileText size={14} strokeWidth={1.75} aria-hidden />
                  <span>打开文件</span>
                </button>
                {canQuote && (
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      closeContextMenu(true);
                      handleQuote(node.rawPath);
                    }}
                  >
                    <AtSign size={14} strokeWidth={1.75} aria-hidden />
                    <span>引用到对话</span>
                  </button>
                )}
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    closeContextMenu(true);
                    void copyPath(node.rawPath);
                  }}
                >
                  <Copy size={14} strokeWidth={1.75} aria-hidden />
                  <span>复制路径</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  disabled={!connected || revealingPath !== null}
                  onClick={() => {
                    closeContextMenu(true);
                    void revealPath(node.rawPath);
                  }}
                >
                  <FolderOpen size={14} strokeWidth={1.75} aria-hidden />
                  <span>在文件夹中显示</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  disabled={!connected}
                  onClick={() => {
                    closeContextMenu(true);
                    void openInEditor(node.rawPath);
                  }}
                >
                  <ExternalLink size={14} strokeWidth={1.75} aria-hidden />
                  <span>在编辑器中打开</span>
                </button>
              </div>
            )}
          </div>
        </li>
      );
    });
  }

  const canCollapse =
    tree.allDirs.length > 0 &&
    (filtering ? searchCollapsed.size < tree.allDirs.length : tree.allDirs.some(dir => expanded.has(dir)));

  return (
    <section
      ref={rootRef}
      className="wfe-root"
      aria-label="工作区文件"
      onKeyDown={handleRootKeyDown}
    >
      <div className="wfe-mode-bar">
        <div className="wfe-mode-pills" role="tablist" aria-label="浏览模式">
          <button
            type="button"
            role="tab"
            className="wfe-mode-pill"
            aria-selected={mode === 'tree'}
            onClick={() => setMode('tree')}
          >
            <FolderTree size={14} strokeWidth={1.75} aria-hidden />
            <span>文件树</span>
          </button>
          <button
            type="button"
            role="tab"
            className="wfe-mode-pill"
            aria-selected={mode === 'search'}
            title="全文搜索（Ctrl+Shift+F）"
            onClick={() => setMode('search')}
          >
            <TextSearch size={14} strokeWidth={1.75} aria-hidden />
            <span>全文搜索</span>
          </button>
        </div>

        <div className="wfe-header-actions">
          {onOpenDiagrams && (
            <IconButton
              size="sm"
              label="新建图表"
              icon={<Workflow size={16} strokeWidth={1.75} />}
              disabled={!connected}
              onClick={onOpenDiagrams}
            />
          )}
          <IconButton
            size="sm"
            label="在文件夹中显示"
            icon={<FolderOpen size={16} strokeWidth={1.75} />}
            disabled={!connected || revealingPath !== null}
            busy={revealingPath === '__root__'}
            onClick={() => void revealPath()}
          />
          <IconButton
            size="sm"
            label="在终端中打开"
            icon={<Terminal size={16} strokeWidth={1.75} />}
            disabled={!connected || openingTerminal}
            busy={openingTerminal}
            onClick={() => void openTerminalAt()}
          />
          {mode === 'tree' && (
            <IconButton
              size="sm"
              label="全部折叠"
              icon={<ChevronsDownUp size={16} strokeWidth={1.75} />}
              disabled={!canCollapse}
              onClick={collapseAll}
            />
          )}
          <IconButton
            size="sm"
            label="刷新"
            icon={<RefreshCw size={16} strokeWidth={1.75} />}
            disabled={!connected || (mode === 'tree' ? loading : grepLoading)}
            busy={mode === 'tree' ? loading : grepLoading}
            onClick={() => {
              if (mode === 'tree') setRefreshTick(count => count + 1);
              else setGrepRefreshTick(count => count + 1);
            }}
          />
        </div>
      </div>

      {mode === 'tree' ? (
        <header className="wfe-header">
          <div className="wfe-search">
            <Search className="wfe-search-icon" size={14} strokeWidth={1.75} aria-hidden />
            <input
              type="search"
              value={query}
              aria-label="筛选文件"
              placeholder="筛选文件名或路径…"
              disabled={!connected && !loaded && !searchLoaded}
              onChange={event => setQuery(event.target.value)}
            />
            {query && (
              <button
                type="button"
                className="wfe-search-clear"
                aria-label="清空筛选"
                onClick={() => setQuery('')}
              >
                <X size={16} strokeWidth={1.75} aria-hidden />
              </button>
            )}
          </div>
        </header>
      ) : (
        <div className="wfe-grep-controls">
          <div className="wfe-grep-row">
            <div className="wfe-search">
              <Search className="wfe-search-icon" size={14} strokeWidth={1.75} aria-hidden />
              <input
                ref={grepInputRef}
                type="search"
                value={grepQuery}
                aria-label="全文搜索"
                placeholder="搜索文件内容…"
                disabled={!connected}
                onChange={event => setGrepQuery(event.target.value)}
                onKeyDown={event => {
                  if (event.key === 'Enter') {
                    event.preventDefault();
                    setDebouncedGrepQuery(grepQuery.trim());
                    setDebouncedGrepGlob(grepGlob.trim());
                    setGrepRefreshTick(count => count + 1);
                  }
                }}
              />
              {grepQuery && (
                <button
                  type="button"
                  className="wfe-search-clear"
                  aria-label="清空搜索"
                  onClick={() => {
                    setGrepQuery('');
                    grepInputRef.current?.focus();
                  }}
                >
                  <X size={16} strokeWidth={1.75} aria-hidden />
                </button>
              )}
            </div>
            <button
              type="button"
              className="wfe-grep-toggle"
              aria-pressed={grepCaseSensitive}
              aria-label="区分大小写"
              title="区分大小写"
              onClick={() => setGrepCaseSensitive(value => !value)}
            >
              <CaseSensitive size={16} strokeWidth={1.75} aria-hidden />
            </button>
            <button
              type="button"
              className="wfe-grep-toggle"
              aria-pressed={grepGlobOpen || grepGlob.trim().length > 0}
              aria-label="路径过滤"
              title="路径过滤"
              onClick={() => setGrepGlobOpen(value => !value)}
            >
              <Filter size={16} strokeWidth={1.75} aria-hidden />
            </button>
          </div>
          {(grepGlobOpen || grepGlob.trim().length > 0) && (
            <div className="wfe-grep-glob">
              <input
                type="text"
                value={grepGlob}
                aria-label="路径过滤模式"
                placeholder="路径过滤，如 *.ts, src/**"
                disabled={!connected}
                onChange={event => setGrepGlob(event.target.value)}
              />
              {grepGlob && (
                <button
                  type="button"
                  className="wfe-search-clear"
                  aria-label="清空路径过滤"
                  onClick={() => setGrepGlob('')}
                >
                  <X size={16} strokeWidth={1.75} aria-hidden />
                </button>
              )}
            </div>
          )}
        </div>
      )}

      <div ref={bodyRef} className="wfe-body">
        {mode === 'tree' ? (
          <>
            {!connected && (
              <Notice compact tone="warning">
                {activeLoaded ? '连接已中断，已加载的文件列表保留。' : '连接恢复后可浏览。'}
              </Notice>
            )}
            {error && (
              <Notice
                compact
                tone="error"
                role="alert"
                detail={error}
                action={
                  <Button size="sm" variant="quiet" disabled={!connected || loading} onClick={() => setRefreshTick(count => count + 1)}>
                    重试
                  </Button>
                }
              >
                {filtering ? '筛选失败，请重试。' : '文件列表没有载入，请重试。'}
              </Notice>
            )}
            {loading && !activeLoaded ? (
              <InlineLoading>{filtering ? '正在筛选…' : '正在读取文件…'}</InlineLoading>
            ) : !loading && activeLoaded && !error && tree.roots.length === 0 ? (
              <EmptyState
                compact
                icon={<Folder size={24} strokeWidth={1.75} />}
                title={filtering ? '没有匹配的文件' : '工作区还没有文件'}
                action={filtering ? <Button size="sm" variant="quiet" onClick={() => setQuery('')}>清除筛选</Button> : undefined}
              />
            ) : tree.roots.length > 0 ? (
              <ul
                ref={treeRef}
                className="wfe-tree"
                role="tree"
                aria-label="工作区目录树"
                onKeyDown={handleTreeKeyDown}
              >
                {renderNodes(tree.roots, 0)}
              </ul>
            ) : null}
          </>
        ) : (
          <div className="wfe-grep-results" role="region" aria-label="全文搜索结果">
            {!connected && (
              <Notice compact tone="warning">连接恢复后可搜索。</Notice>
            )}
            {grepError && (
              <Notice
                compact
                tone="error"
                role="alert"
                detail={grepError}
                action={
                  <Button size="sm" variant="quiet" disabled={!connected || grepLoading} onClick={() => setGrepRefreshTick(c => c + 1)}>
                    重试
                  </Button>
                }
              >
                搜索失败，请重试。
              </Notice>
            )}
            {!debouncedGrepQuery ? (
              <EmptyState compact icon={<TextSearch size={24} strokeWidth={1.75} />} title="输入关键词开始搜索" />
            ) : grepLoading && !grepLoaded ? (
              <InlineLoading>正在搜索…</InlineLoading>
            ) : grepGroups.length === 0 && !grepLoading && !grepError ? (
              <EmptyState compact icon={<Search size={24} strokeWidth={1.75} />} title="没有找到匹配内容" />
            ) : (
              <div className="wfe-grep-group-list">
                {grepGroups.map(group => {
                  const norm = normalizePath(group.path);
                  const slash = norm.lastIndexOf('/');
                  const baseName = slash >= 0 ? norm.slice(slash + 1) : norm;
                  const dirPrefix = slash >= 0 ? norm.slice(0, slash) : '';
                  const ftype = classifyFileChannel(baseName);
                  const FileIcon = fileIconFor(baseName, ftype);
                  const collapsed = grepCollapsedFiles.has(group.path);

                  return (
                    <section key={group.path} className="wfe-grep-group">
                      <header className="wfe-grep-group-header">
                        <button
                          type="button"
                          className="wfe-grep-group-toggle"
                          aria-expanded={!collapsed}
                          title={group.path}
                          onClick={() => {
                            setGrepCollapsedFiles(prev => {
                              const next = new Set(prev);
                              if (next.has(group.path)) next.delete(group.path);
                              else next.add(group.path);
                              return next;
                            });
                          }}
                        >
                          <ChevronRight className={`wfe-chevron${!collapsed ? ' is-open' : ''}`} size={12} strokeWidth={1.75} aria-hidden />
                          <FileIcon className="wfe-icon" data-ftype={ftype} size={14} strokeWidth={1.75} aria-hidden />
                          <span className="wfe-grep-file-name">{baseName}</span>
                          {dirPrefix && <span className="wfe-grep-file-dir">{dirPrefix}</span>}
                          <span className="wfe-grep-file-count tabular-nums">{group.matches.length}</span>
                        </button>
                      </header>
                      {!collapsed && (
                        <ul className="wfe-grep-matches">
                          {group.matches.map((match, idx) => (
                            <li key={`${group.path}:${match.line}:${idx}`} className="wfe-grep-match-row">
                              <button
                                type="button"
                                className="wfe-grep-match-trigger"
                                title={`${group.path}:${match.line}`}
                                onClick={() => onOpenFile(group.path, match.line)}
                              >
                                <span className="wfe-grep-line-no tabular-nums">{match.line}</span>
                                <code className="wfe-grep-excerpt">
                                  {renderHighlightedExcerpt(match.text.trimStart(), debouncedGrepQuery, grepCaseSensitive)}
                                </code>
                              </button>
                              {canQuote && (
                                <button
                                  type="button"
                                  className="wfe-quick-action wfe-grep-cite"
                                  aria-label={`引用 ${baseName} 第 ${match.line} 行到对话`}
                                  title="引用到对话"
                                  onClick={() => handleQuote(group.path, match.line)}
                                >
                                  <AtSign size={16} strokeWidth={1.75} aria-hidden />
                                </button>
                              )}
                            </li>
                          ))}
                        </ul>
                      )}
                    </section>
                  );
                })}
              </div>
            )}
          </div>
        )}
      </div>

      {mode === 'tree' && activeLoaded && (
        <footer className="wfe-footer">
          {useDirectoryEntries ? (
            <>
              <span>
                {lazyStats.totalLoadedCount > lazyStats.rootCount
                  ? `顶层 ${lazyStats.rootCount} 项 · 已加载 ${lazyStats.totalLoadedCount} 项`
                  : `${lazyStats.rootCount} 项`}
                {lazyStats.rootTruncated ? '+' : ''}
              </span>
              {lazyStats.anyTruncated && (
                <span className="wfe-footer-note">部分目录已截断，可筛选查找</span>
              )}
            </>
          ) : (
            <>
              <span>{items.length} 个文件{truncated ? '+' : ''}</span>
              {truncated && <span className="wfe-footer-note">仅显示前 {items.length} 项</span>}
            </>
          )}
        </footer>
      )}

      {mode === 'search' && debouncedGrepQuery && grepLoaded && !grepError && (
        <footer className="wfe-footer">
          <span>{grepGroups.length} 个文件 · {grepTotalMatches} 处匹配{grepTruncated ? '+' : ''}</span>
          {grepTruncated && <span className="wfe-footer-note">结果已截断，请缩小范围</span>}
        </footer>
      )}
    </section>
  );
}

export default WorkspaceFileExplorer;
