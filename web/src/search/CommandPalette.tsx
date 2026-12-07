import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { ArrowUpRight, Clock, Command as CommandIcon, FileText, FolderOpen, MessageSquare, Search, X, type LucideIcon } from 'lucide-react';
import { asApiError, type ApiClient } from '../api';
import { Button, EmptyState, IconButton, InlineLoading, Modal, TextButton } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import type { ProjectSearchItem, ProjectSearchResult } from './types';
import {
  filterAndGroupCommands,
  isMac,
  isPrimaryModifier,
  type CommandCategoryId,
  type ResolvedCommand,
  type ShortcutId,
} from './commands';

export type SearchKind = 'all' | ProjectSearchItem['kind'] | 'files';
type InternalSearchKind = 'all' | ProjectSearchItem['kind'];

export type PaletteAction = {
  id: string;
  label: string;
  category?: CommandCategoryId;
  detail?: string;
  keywords?: string | readonly string[];
  shortcut?: string;
  shortcutBadge?: string;
  shortcutId?: ShortcutId;
  searchOnly?: boolean;
  icon?: LucideIcon;
  disabled?: boolean;
  disabledReason?: string;
  onSelect: () => void;
};

export type PaletteRecentItem = {
  id: string;
  title: string;
  subtitle?: string;
  onSelect: () => void;
};

export type RecentQuickOpenFile = {
  path: string;
  line?: number | null;
};

type PaletteRow =
  | { key: string; section: 'recent'; sectionKey: 'recent'; sectionLabel: string; recent: PaletteRecentItem; recentIndex: number }
  | { key: string; section: 'action'; sectionKey: `action:${CommandCategoryId}`; sectionLabel: string; action: ResolvedCommand<LucideIcon> }
  | { key: string; section: 'recent-file' | 'result'; sectionKey: 'recent-file' | 'result'; sectionLabel: string; item: ProjectSearchItem };

const KINDS: Record<ProjectSearchItem['kind'], string> = { conversation: '对话', message: '消息', task: '任务', material: '资料', file: '文件' };
const RECENT_FILES_STORAGE_KEY = 'prismlab:recent-quick-open-files';
const MAX_RECENT_FILES = 15;
const MAX_RECENT_PROJECTS = 20;

const resultKey = (item: ProjectSearchItem) => JSON.stringify([item.kind, item.conversation_id, item.id, item.path, item.line]);

function normalizeSearchKind(value?: SearchKind): InternalSearchKind {
  if (!value) return 'all';
  return value === 'files' ? 'file' : value;
}

function fileBaseName(filePath: string): string {
  const normalized = filePath.replace(/\\/g, '/');
  const slash = normalized.lastIndexOf('/');
  return slash >= 0 ? normalized.slice(slash + 1) || normalized : normalized;
}

/** Parses `path:42` or `path:42:10` quick-open syntax without breaking URLs (`http://`) or bare `:42`. */
export function parseQuickOpenQuery(raw: string): { pathQuery: string; line: number | null } {
  const trimmed = raw.trim();
  if (!trimmed) return { pathQuery: '', line: null };
  const match = /^(.+?):([1-9]\d*)(?::\d+)?$/.exec(trimmed);
  if (!match) return { pathQuery: trimmed, line: null };
  const prefix = match[1].trim();
  if (!prefix || prefix.endsWith(':') || prefix.endsWith('/') || /^[a-z][a-z0-9+.-]*:\/\//i.test(prefix)) return { pathQuery: trimmed, line: null };
  const parsedLine = Number.parseInt(match[2], 10);
  return Number.isFinite(parsedLine) && parsedLine > 0
    ? { pathQuery: prefix, line: parsedLine }
    : { pathQuery: trimmed, line: null };
}

export function loadStoredRecentFiles(projectId?: string): RecentQuickOpenFile[] {
  if (!projectId || typeof window === 'undefined') return [];
  try {
    const raw = window.localStorage.getItem(RECENT_FILES_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return [];
    const list = (parsed as Record<string, unknown>)[projectId];
    if (!Array.isArray(list)) return [];
    return list
      .filter((entry): entry is RecentQuickOpenFile => (
        !!entry
        && typeof entry === 'object'
        && typeof (entry as RecentQuickOpenFile).path === 'string'
        && (entry as RecentQuickOpenFile).path.trim().length > 0
      ))
      .map(entry => ({
        path: entry.path,
        line: typeof entry.line === 'number' && Number.isFinite(entry.line) && entry.line > 0 ? entry.line : null,
      }))
      .slice(0, MAX_RECENT_FILES);
  } catch {
    return [];
  }
}

export function recordStoredRecentFile(projectId: string | undefined, path: string | undefined, line?: number | null): void {
  if (!projectId || !path || typeof window === 'undefined') return;
  try {
    const raw = window.localStorage.getItem(RECENT_FILES_STORAGE_KEY);
    const parsed = raw ? JSON.parse(raw) as unknown : null;
    const map: Record<string, RecentQuickOpenFile[]> =
      parsed && typeof parsed === 'object' && !Array.isArray(parsed)
        ? { ...(parsed as Record<string, RecentQuickOpenFile[]>) }
        : {};
    const existing = Array.isArray(map[projectId]) ? map[projectId] : [];
    const normalizedLine = typeof line === 'number' && Number.isFinite(line) && line > 0 ? line : null;
    const next = [
      { path, line: normalizedLine },
      ...existing.filter(entry => entry && typeof entry.path === 'string' && entry.path !== path),
    ].slice(0, MAX_RECENT_FILES);
    delete map[projectId];
    map[projectId] = next;
    const keys = Object.keys(map);
    const bounded: Record<string, RecentQuickOpenFile[]> = {};
    for (const key of keys.slice(-MAX_RECENT_PROJECTS)) bounded[key] = map[key];
    window.localStorage.setItem(RECENT_FILES_STORAGE_KEY, JSON.stringify(bounded));
  } catch {
    // Ignore storage quota or private-mode errors cleanly.
  }
}

function recentShortcutCaps(index: number): string[] {
  const digit = String(index + 1);
  return isMac() ? ['⌘', digit] : ['Ctrl', digit];
}

/** Search is user-only. Picking a result explicitly opens its owner; no search text is sent to an Agent. */
export default function CommandPalette({
  api,
  projectId,
  projectName,
  connected,
  actions,
  initialKind,
  recentItems,
  recentFiles,
  onResult,
  onClose,
}: {
  api: ApiClient;
  projectId?: string;
  projectName?: string;
  connected: boolean;
  actions: PaletteAction[];
  initialKind?: SearchKind;
  recentItems?: PaletteRecentItem[];
  recentFiles?: RecentQuickOpenFile[];
  onResult: (item: ProjectSearchItem) => void;
  onClose: () => void;
}) {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState('');
  const [composing, setComposing] = useState(false);
  const [result, setResult] = useState<{ query: string; mode: 'file' | 'project'; data: ProjectSearchResult } | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const [selected, setSelected] = useState(0);
  const [kind, setKind] = useState<InternalSearchKind>(() => normalizeSearchKind(initialKind));

  useEffect(() => {
    setKind(normalizeSearchKind(initialKind));
    setSelected(0);
  }, [initialKind]);

  const commandOnly = query.startsWith('>');
  const trimmedQuery = query.trim();
  const needle = query.replace(/^>\s*/, '').trim();
  const fileQuickOpen = kind === 'file' && !commandOnly;
  const parsedFile = useMemo(
    () => (fileQuickOpen ? parseQuickOpenQuery(trimmedQuery) : { pathQuery: trimmedQuery, line: null }),
    [fileQuickOpen, trimmedQuery],
  );

  const groupedActions = useMemo(
    () => (kind === 'all' || commandOnly ? filterAndGroupCommands(actions, needle) : []),
    [kind, commandOnly, actions, needle],
  );

  const visibleRecents = useMemo(
    () => (!trimmedQuery && !commandOnly && kind === 'all' && recentItems?.length ? recentItems.slice(0, 9) : []),
    [trimmedQuery, commandOnly, kind, recentItems],
  );

  const mergedRecentFiles = useMemo<ProjectSearchItem[]>(() => {
    if (!projectId || !fileQuickOpen || trimmedQuery.length > 0) return [];
    const seen = new Set<string>();
    const combined = [...(recentFiles ?? []), ...loadStoredRecentFiles(projectId)];
    const items: ProjectSearchItem[] = [];
    for (const entry of combined) {
      if (!entry.path || seen.has(entry.path)) continue;
      seen.add(entry.path);
      items.push({
        kind: 'file',
        id: `recent-file:${entry.path}`,
        title: fileBaseName(entry.path),
        snippet: entry.path,
        path: entry.path,
        line: entry.line ?? null,
      });
      if (items.length >= MAX_RECENT_FILES) break;
    }
    return items;
  }, [projectId, fileQuickOpen, trimmedQuery, recentFiles]);

  const expectedMode: 'file' | 'project' = fileQuickOpen ? 'file' : 'project';
  const expectedQuery = fileQuickOpen ? parsedFile.pathQuery : trimmedQuery;
  const current = result && result.mode === expectedMode && result.query === expectedQuery ? result.data : null;
  const items = useMemo<ProjectSearchItem[]>(() => {
    if (commandOnly || !current) return [];
    const filtered = current.items.filter(item => kind === 'all' || item.kind === kind);
    if (fileQuickOpen && parsedFile.line !== null) {
      return filtered.map(item => ({ ...item, line: parsedFile.line }));
    }
    return filtered;
  }, [commandOnly, current, kind, fileQuickOpen, parsedFile.line]);

  const rows = useMemo<PaletteRow[]>(() => {
    const next: PaletteRow[] = [];
    visibleRecents.forEach((recent, recentIndex) => {
      next.push({
        key: `recent:${recent.id}`,
        section: 'recent',
        sectionKey: 'recent',
        sectionLabel: '最近访问',
        recent,
        recentIndex,
      });
    });
    mergedRecentFiles.forEach(item => {
      next.push({
        key: `recent-file:${item.path}`,
        section: 'recent-file',
        sectionKey: 'recent-file',
        sectionLabel: '最近打开的文件',
        item,
      });
    });
    groupedActions.forEach(group => {
      group.commands.forEach(action => {
        next.push({
          key: `action:${action.id}`,
          section: 'action',
          sectionKey: `action:${group.category}`,
          sectionLabel: group.label,
          action,
        });
      });
    });
    const resultLabel = fileQuickOpen ? '工作区文件' : '搜索结果';
    items.forEach(item => {
      next.push({
        key: resultKey(item),
        section: 'result',
        sectionKey: 'result',
        sectionLabel: resultLabel,
        item,
      });
    });
    return next;
  }, [visibleRecents, mergedRecentFiles, groupedActions, fileQuickOpen, items]);

  const isRowDisabled = (row: PaletteRow | undefined): boolean =>
    Boolean(row && row.section === 'action' && row.action.disabled);

  const active = useMemo(() => {
    if (!rows.length) return -1;
    const clamped = Math.min(Math.max(0, selected), rows.length - 1);
    if (!isRowDisabled(rows[clamped])) return clamped;
    return rows.findIndex(row => !isRowDisabled(row));
  }, [rows, selected]);

  useEffect(() => {
    if (!projectId || !connected || !expectedQuery || commandOnly || composing) {
      setLoading(false);
      setError('');
      return;
    }
    let currentRequest = true;
    const controller = new AbortController();
    setLoading(true);
    setError('');
    const timer = window.setTimeout(() => {
      const request = fileQuickOpen && typeof api.workspaceFileSearch === 'function'
        ? api.workspaceFileSearch(projectId, expectedQuery, controller.signal).then<ProjectSearchResult>(found => ({
            truncated: found.truncated,
            items: found.items.map(match => ({
              kind: 'file',
              id: match.path,
              title: fileBaseName(match.path),
              snippet: match.preview ?? match.path,
              path: match.path,
              line: match.line ?? null,
            })),
          }))
        : api.projectSearch(projectId, expectedQuery, controller.signal);

      request.then(data => {
        if (currentRequest) setResult({ query: expectedQuery, mode: expectedMode, data });
      }).catch(failed => {
        if (currentRequest && !controller.signal.aborted) setError(asApiError(failed).message);
      }).finally(() => {
        if (currentRequest) setLoading(false);
      });
    }, 180);
    return () => {
      currentRequest = false;
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [api, projectId, connected, expectedQuery, expectedMode, fileQuickOpen, commandOnly, composing, retry]);

  useEffect(() => {
    if (active < 0) return;
    document.getElementById(`${id}-option-${active}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [id, active]);

  // Direct Ctrl+1..9 (⌘1..9 on macOS) quick jump for recent items while palette is open.
  useEffect(() => {
    if (!visibleRecents.length) return;
    function onWindowKeyDown(event: KeyboardEvent) {
      if (composing || event.isComposing || event.keyCode === 229 || event.defaultPrevented) return;
      if (!isPrimaryModifier(event) || event.altKey || event.shiftKey) return;
      if (!/^[1-9]$/.test(event.key)) return;
      const slot = Number.parseInt(event.key, 10) - 1;
      const target = visibleRecents[slot];
      if (!target) return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
      target.onSelect();
    }
    window.addEventListener('keydown', onWindowKeyDown, true);
    return () => window.removeEventListener('keydown', onWindowKeyDown, true);
  }, [visibleRecents, composing, onClose]);

  function choose(index: number) {
    if (index < 0) return;
    const row = rows[index];
    if (!row) return;
    if (row.section === 'action') {
      if (row.action.disabled) return;
      onClose();
      void row.action.onSelect();
      return;
    }
    if (row.section === 'recent') {
      onClose();
      row.recent.onSelect();
      return;
    }
    if (row.item.kind === 'file' && row.item.path) {
      recordStoredRecentFile(projectId, row.item.path, row.item.line ?? null);
    }
    onClose();
    onResult(row.item);
  }

  function move(step: number) {
    if (!rows.length) return;
    if (!rows.some(row => !isRowDisabled(row))) return;
    let next = active < 0 ? (step > 0 ? -1 : 0) : active;
    for (let count = 0; count < rows.length; count++) {
      next = (next + step + rows.length) % rows.length;
      if (!isRowDisabled(rows[next])) {
        setSelected(next);
        return;
      }
    }
  }

  function jumpBoundary(edge: 'first' | 'last') {
    if (!rows.length) return;
    if (edge === 'first') {
      const index = rows.findIndex(row => !isRowDisabled(row));
      if (index >= 0) setSelected(index);
      return;
    }
    for (let index = rows.length - 1; index >= 0; index -= 1) {
      if (!isRowDisabled(rows[index])) {
        setSelected(index);
        return;
      }
    }
  }

  const placeholder = fileQuickOpen
    ? '文件名或 路径:行号；> 查命令'
    : projectId
      ? '搜索项目内容；> 查命令'
      : '搜索命令、设置与快捷键';

  const hasEnabledRows = rows.some(row => !isRowDisabled(row));
  const showSectionHeaders = rows.length > 0;

  return <Modal title={fileQuickOpen ? '快速打开文件' : '搜索与快速打开'} subtitle={projectName} onClose={onClose} trackWork={false} className="command-palette">
    <div className="command-palette-input">
      <Search size={17} aria-hidden/>
      {commandOnly && <span className="command-palette-mode-pill">命令</span>}
      <input
        ref={input}
        data-autofocus
        value={query}
        placeholder={placeholder}
        aria-label={fileQuickOpen ? '快速打开工作区文件' : '搜索内容或操作'}
        role="combobox"
        aria-expanded={rows.length > 0}
        aria-autocomplete="list"
        aria-controls={`${id}-results`}
        aria-activedescendant={active >= 0 ? `${id}-option-${active}` : undefined}
        onChange={event => { setQuery(event.target.value); setSelected(0); }}
        onCompositionStart={() => setComposing(true)}
        onCompositionEnd={() => setComposing(false)}
        onKeyDown={event => {
          if (composing || event.nativeEvent.isComposing || event.keyCode === 229) {
            if (event.key === 'Enter' || event.key === 'Escape') event.stopPropagation();
            return;
          }
          if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            move(event.key === 'ArrowDown' ? 1 : -1);
          } else if (event.key === 'Home') {
            event.preventDefault();
            jumpBoundary('first');
          } else if (event.key === 'End') {
            event.preventDefault();
            jumpBoundary('last');
          } else if (event.key === 'Enter') {
            event.preventDefault();
            if (hasEnabledRows && active >= 0) choose(active);
          }
        }}
      />
      {fileQuickOpen && parsedFile.line !== null && (
        <span className="command-palette-line-chip">:{parsedFile.line}</span>
      )}
      {query && <IconButton size="sm" label="清空搜索" icon={<X size={16}/>} onClick={() => { setQuery(''); setSelected(0); input.current?.focus(); }}/>}
    </div>
    {projectId && !commandOnly && <div className="command-palette-filters" role="group" aria-label="搜索范围">
      {(['all', 'conversation', 'message', 'task', 'material', 'file'] as const).map(value => (
        <button type="button" key={value} aria-pressed={kind === value} onClick={() => { setKind(value); setSelected(0); input.current?.focus(); }}>
          {value === 'all' ? '全部' : KINDS[value]}
        </button>
      ))}
    </div>}
    <div className="command-palette-results" id={`${id}-results`} role="listbox" aria-label="匹配的内容与操作" aria-busy={loading || undefined}>
      {rows.map((row, index) => {
        const prevSectionKey = index > 0 ? rows[index - 1].sectionKey : null;
        const renderHeader = showSectionHeaders && row.sectionKey !== prevSectionKey;
        const header = renderHeader ? (
          <div className="command-palette-section-label" role="presentation" key={`section:${row.sectionKey}`}>
            <span>{row.sectionLabel}</span>
          </div>
        ) : null;

        if (row.section === 'recent') {
          const caps = recentShortcutCaps(row.recentIndex);
          return (
            <div className="command-palette-entry" key={row.key}>
              {header}
              <button
                type="button"
                role="option"
                id={`${id}-option-${index}`}
                aria-selected={active === index}
                tabIndex={-1}
                className="command-palette-option"
                onPointerMove={() => setSelected(index)}
                onClick={() => choose(index)}
              >
                <Clock size={16} aria-hidden/>
                <span className="command-palette-option-main">
                  <strong>{row.recent.title}</strong>
                  {row.recent.subtitle && <small>{row.recent.subtitle}</small>}
                </span>
                <span className="command-palette-shortcuts" aria-label={caps.join(' + ')}>
                  {caps.map((cap, capIndex) => (
                    <kbd key={`${row.recent.id}-kbd-${capIndex}`} className="command-palette-kbd command-palette-hotkey">{cap}</kbd>
                  ))}
                </span>
                <ArrowUpRight size={14} aria-hidden/>
              </button>
            </div>
          );
        }

        if (row.section === 'action') {
          const Icon = row.action.icon ?? CommandIcon;
          const disabled = Boolean(row.action.disabled);
          const caps = row.action.shortcutCaps;
          return (
            <div className="command-palette-entry" key={row.key}>
              {header}
              <button
                type="button"
                role="option"
                id={`${id}-option-${index}`}
                aria-selected={!disabled && active === index}
                aria-disabled={disabled || undefined}
                tabIndex={-1}
                className="command-palette-option"
                onPointerMove={() => { if (!disabled) setSelected(index); }}
                onClick={() => choose(index)}
              >
                <Icon size={16} aria-hidden/>
                <span className="command-palette-option-main">
                  <strong>{row.action.label}</strong>
                  {row.action.detail && <small>{row.action.detail}</small>}
                  {disabled && row.action.disabledReason && (
                    <small className="command-palette-disabled-reason">{row.action.disabledReason}</small>
                  )}
                </span>
                {caps.length > 0 && (
                  <span className="command-palette-shortcuts" aria-label={caps.join(' + ')}>
                    {caps.map((cap, capIndex) => (
                      <kbd key={`${row.action.id}-kbd-${capIndex}`} className="command-palette-kbd">{cap}</kbd>
                    ))}
                  </span>
                )}
                {!disabled && <ArrowUpRight size={14} aria-hidden/>}
              </button>
            </div>
          );
        }

        const Icon = row.item.kind === 'conversation' || row.item.kind === 'message'
          ? MessageSquare
          : row.item.kind === 'file'
            ? FolderOpen
            : FileText;
        const secondary = row.item.kind === 'file' && row.item.path && row.item.snippet !== row.item.path
          ? `${row.item.path}${row.item.snippet ? ` · ${row.item.snippet}` : ''}`
          : row.item.snippet ?? row.item.path;

        return (
          <div className="command-palette-entry" key={row.key}>
            {header}
            <button
              type="button"
              role="option"
              id={`${id}-option-${index}`}
              aria-selected={active === index}
              tabIndex={-1}
              className="command-palette-option"
              onPointerMove={() => setSelected(index)}
              onClick={() => choose(index)}
            >
              <Icon size={16} aria-hidden/>
              <span className="command-palette-option-main">
                <strong>
                  {row.item.title}
                  {row.item.kind === 'file' && row.item.line != null && (
                    <span className="command-palette-inline-line">:{row.item.line}</span>
                  )}
                </strong>
                {secondary && <small>{secondary}</small>}
              </span>
              <em>{row.section === 'recent-file' ? '最近' : KINDS[row.item.kind]}</em>
              <ArrowUpRight size={14} aria-hidden/>
            </button>
          </div>
        );
      })}
      {loading && <InlineLoading>{fileQuickOpen ? '正在检索工作区文件…' : '正在搜索项目…'}</InlineLoading>}
      {error && (
        <ErrorNotice
          compact
          tone="error"
          role="alert"
          summary={fileQuickOpen ? '文件检索失败，请重试。' : '搜索失败，请重试。'}
          detail={error}
          action={<TextButton onClick={() => setRetry(value => value + 1)}>重试</TextButton>}
        />
      )}
      {!loading && !error && !rows.length && (
        <EmptyState
          compact
          role="status"
          media="plain"
          icon={<Search size={16}/>}
          title={!connected && projectId
            ? '连接恢复后可搜索项目'
            : fileQuickOpen && !trimmedQuery
              ? '输入文件名或 路径:行号'
              : trimmedQuery
                ? `没有匹配“${trimmedQuery}”的结果`
                : '打开项目后可搜索对话、任务与文件'}
          action={trimmedQuery ? (
            <Button size="sm" onClick={() => { setQuery(''); setSelected(0); input.current?.focus(); }}>清空搜索条件</Button>
          ) : undefined}
        >
          {!trimmedQuery && !connected && projectId ? '本地服务未连接，命令仍可用。' : undefined}
        </EmptyState>
      )}
    </div>
    <footer className="command-palette-footer">
      <div className="command-palette-footer-hints">
        {current?.truncated ? (
          <span>仅显示部分结果，请缩小关键词。</span>
        ) : (
          <>
            <span className="command-palette-hint-group">
              <kbd className="command-palette-kbd">↑</kbd>
              <kbd className="command-palette-kbd">↓</kbd>
              <span>选择</span>
            </span>
            <span className="command-palette-hint-group">
              <kbd className="command-palette-kbd">Enter</kbd>
              <span>执行</span>
            </span>
            <span className="command-palette-hint-group">
              <kbd className="command-palette-kbd">Esc</kbd>
              <span>关闭</span>
            </span>
            {visibleRecents.length > 0 && (
              <span className="command-palette-hint-group command-palette-hint-extra">
                <kbd className="command-palette-kbd">{isMac() ? '⌘1–9' : 'Ctrl+1–9'}</kbd>
                <span>直达最近</span>
              </span>
            )}
            {fileQuickOpen && (
              <span className="command-palette-hint-group command-palette-hint-extra">支持 路径:行号 定位</span>
            )}
          </>
        )}
      </div>
      {projectName && <span className="command-palette-footer-scope" title={projectName}>{projectName}</span>}
    </footer>
  </Modal>;
}
