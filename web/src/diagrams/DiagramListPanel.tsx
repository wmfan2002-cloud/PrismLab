import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Check, FileCode2, FolderOpen, LoaderCircle, Pencil, Plus, RefreshCw, Search, Trash2, X } from 'lucide-react';
import { TextButton, publishToast } from '../ui';
import { ErrorNotice } from '../settings/ErrorNotice';
import { subscribeServiceEvent } from '../events/serviceEventStream';
import { createDiagramFromTemplate, serializeDrawioXml } from './mxCodec';
import type { DiagramSummary, DiagramSyncClient, DiagramTemplateId } from './types';

const CREATE_FAILED = '创建图表失败，请重试。';
const RENAME_FAILED = '重命名失败，请重试。';
const DELETE_FAILED = '删除失败，请重试。';

export interface DiagramListPanelProps {
  projectId: string;
  client: DiagramSyncClient;
  activePath?: string | null;
  onOpenDiagram: (path: string) => void;
  onCreatedDiagram?: (path: string) => void;
  onRenamedDiagram?: (oldPath: string, newPath: string) => void;
  onDeletedDiagram?: (path: string) => void;
  onCountChange?: (count: number) => void;
  className?: string;
}

interface TemplateOption {
  id: DiagramTemplateId;
  title: string;
  description: string;
  defaultFile: string;
}

const TEMPLATE_OPTIONS: readonly TemplateOption[] = [
  {
    id: 'blank',
    title: '空白画布',
    description: '从零自由绘制任意图表',
    defaultFile: 'diagrams/untitled.drawio',
  },
  {
    id: 'architecture',
    title: '系统架构',
    description: '客户端、网关、多 Agent 执行层与存储',
    defaultFile: 'diagrams/system-architecture.drawio',
  },
  {
    id: 'experiment',
    title: '实验流程',
    description: '三泳道数据准备、模型消融与论文评估',
    defaultFile: 'diagrams/experiment-pipeline.drawio',
  },
  {
    id: 'flowchart',
    title: '算法流程图',
    description: '迭代训练、收敛分支判断与注释卡片',
    defaultFile: 'diagrams/algorithm-flowchart.drawio',
  },
];

function TemplateThumb({ id }: { id: DiagramTemplateId }) {
  switch (id) {
    case 'blank':
      return (
        <svg className="ds-tpl-thumb" width="44" height="30" viewBox="0 0 44 30" aria-hidden="true">
          <rect x="2" y="2" width="40" height="26" rx="4" fill="none" stroke="currentColor" strokeWidth="1.2" strokeDasharray="3 2" />
          <path d="M 22 10 V 20 M 17 15 H 27" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
        </svg>
      );
    case 'architecture':
      return (
        <svg className="ds-tpl-thumb" width="44" height="30" viewBox="0 0 44 30" aria-hidden="true">
          <rect x="3" y="10" width="9" height="10" rx="2" fill="none" stroke="currentColor" strokeWidth="1.2" />
          <rect x="17" y="4" width="12" height="22" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.1" strokeDasharray="2.5 1.5" />
          <rect x="19" y="7" width="8" height="5" rx="1" fill="none" stroke="currentColor" strokeWidth="1.1" />
          <rect x="19" y="16" width="8" height="5" rx="1" fill="none" stroke="currentColor" strokeWidth="1.1" />
          <ellipse cx="37" cy="15" rx="4" ry="6" fill="none" stroke="currentColor" strokeWidth="1.2" />
          <path d="M 12 15 H 17 M 29 15 H 33" stroke="currentColor" strokeWidth="1.1" />
        </svg>
      );
    case 'experiment':
      return (
        <svg className="ds-tpl-thumb" width="44" height="30" viewBox="0 0 44 30" aria-hidden="true">
          <rect x="3" y="4" width="11" height="22" rx="1.8" fill="none" stroke="currentColor" strokeWidth="1.1" />
          <path d="M 3 9 H 14" stroke="currentColor" strokeWidth="1.1" />
          <rect x="16.5" y="4" width="11" height="22" rx="1.8" fill="none" stroke="currentColor" strokeWidth="1.1" />
          <path d="M 16.5 9 H 27.5" stroke="currentColor" strokeWidth="1.1" />
          <rect x="30" y="4" width="11" height="22" rx="1.8" fill="none" stroke="currentColor" strokeWidth="1.1" />
          <path d="M 30 9 H 41" stroke="currentColor" strokeWidth="1.1" />
          <path d="M 14 17 H 16.5 M 27.5 17 H 30" stroke="currentColor" strokeWidth="1.2" />
        </svg>
      );
    case 'flowchart':
      return (
        <svg className="ds-tpl-thumb" width="44" height="30" viewBox="0 0 44 30" aria-hidden="true">
          <rect x="14" y="2.5" width="16" height="6" rx="3" fill="none" stroke="currentColor" strokeWidth="1.2" />
          <path d="M 22 11 L 28.5 16 L 22 21 L 15.5 16 Z" fill="none" stroke="currentColor" strokeWidth="1.2" />
          <rect x="15" y="23.5" width="14" height="4.5" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.2" />
          <path d="M 22 8.5 V 11 M 22 21 V 23.5" stroke="currentColor" strokeWidth="1.1" />
        </svg>
      );
  }
}

function splitPathParts(fullPath: string): { dir: string; base: string } {
  const normalized = fullPath.replace(/\\/g, '/');
  const idx = normalized.lastIndexOf('/');
  if (idx < 0) return { dir: '', base: normalized };
  return { dir: normalized.slice(0, idx), base: normalized.slice(idx + 1) };
}

function formatRelativeTime(ms?: number): string {
  if (!ms || !Number.isFinite(ms)) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diffSec < 60) return '刚刚';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  const d = new Date(ms);
  return `${d.getMonth() + 1}/${d.getDate()}`;
}

function isAbortError(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false;
  const candidate = err as { name?: unknown; code?: unknown };
  return candidate.name === 'AbortError' || candidate.code === 'aborted';
}

function normalizeNewDiagramPath(raw: string): { ok: true; path: string } | { ok: false; error: string } {
  let clean = raw.trim().replace(/\\/g, '/').replace(/^\/+/, '');
  if (!clean) {
    return { ok: false, error: '请输入图表文件名或相对路径。' };
  }
  if (clean.includes('..') || /[<>:"|?*\x00-\x1f]/.test(clean)) {
    return { ok: false, error: '路径不能包含 ".." 或非法文件名字符。' };
  }
  if (clean.endsWith('/')) {
    return { ok: false, error: '请填写完整的图表文件名。' };
  }
  if (!clean.toLowerCase().endsWith('.drawio') && !clean.toLowerCase().endsWith('.drawio.xml')) {
    clean = `${clean}.drawio`;
  }
  return { ok: true, path: clean };
}

export function DiagramListPanel({
  projectId,
  client,
  activePath,
  onOpenDiagram,
  onCreatedDiagram,
  onRenamedDiagram,
  onDeletedDiagram,
  onCountChange,
  className,
}: DiagramListPanelProps) {
  const [items, setItems] = useState<DiagramSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [hasLoaded, setHasLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState('');

  const [createOpen, setCreateOpen] = useState(false);
  const [selectedTemplate, setSelectedTemplate] = useState<DiagramTemplateId>('architecture');
  const [pathDraft, setPathDraft] = useState('diagrams/system-architecture.drawio');
  const [pathTouched, setPathTouched] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  /** Raw failure text behind CREATE_FAILED, shown only inside the collapsed 「详情」. */
  const [createFailure, setCreateFailure] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);

  const [renamingPath, setRenamingPath] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [confirmDeletePath, setConfirmDeletePath] = useState<string | null>(null);
  const [rowBusy, setRowBusy] = useState(false);
  const [rowActionError, setRowActionError] = useState<string | null>(null);
  /** Raw failure text behind RENAME_FAILED / DELETE_FAILED, shown only inside the collapsed 「详情」. */
  const [rowActionFailure, setRowActionFailure] = useState<string | null>(null);

  const panelRef = useRef<HTMLDivElement>(null);
  const renameInputRef = useRef<HTMLInputElement>(null);
  const mountedRef = useRef(true);
  const refreshTimerRef = useRef<number | undefined>(undefined);
  const listAbortRef = useRef<AbortController | null>(null);
  const onCountChangeRef = useRef(onCountChange);
  onCountChangeRef.current = onCountChange;

  const canRename = Boolean(client.renameDiagram);
  const canDelete = Boolean(client.deleteDiagram);

  useEffect(() => {
    setHasLoaded(false);
    setRenamingPath(null);
    setConfirmDeletePath(null);
    setRowActionError(null);
  }, [projectId]);

  useEffect(() => {
    if (!hasLoaded) return;
    onCountChangeRef.current?.(items.length);
  }, [hasLoaded, items.length]);

  useEffect(() => {
    if (!renamingPath) return;
    const frame = window.requestAnimationFrame(() => {
      const input = renameInputRef.current;
      if (!input) return;
      input.focus();
      const val = input.value;
      const slash = val.lastIndexOf('/');
      const start = slash >= 0 ? slash + 1 : 0;
      const extMatch = val.match(/\.drawio(?:\.xml)?$/i);
      const end = extMatch ? Math.max(start, val.length - extMatch[0].length) : val.length;
      try {
        input.setSelectionRange(start, end);
      } catch {
        input.select();
      }
    });
    return () => window.cancelAnimationFrame(frame);
  }, [renamingPath]);

  const loadList = useCallback(async (quiet = false) => {
    listAbortRef.current?.abort();
    if (!client.listDiagrams) {
      listAbortRef.current = null;
      setItems([]);
      setLoading(false);
      setHasLoaded(true);
      return;
    }
    const controller = new AbortController();
    listAbortRef.current = controller;
    if (!quiet) {
      setLoading(true);
    }
    setError(null);
    try {
      const result = await client.listDiagrams(projectId, controller.signal);
      if (!mountedRef.current || controller.signal.aborted || listAbortRef.current !== controller) return;
      setItems(result);
      setHasLoaded(true);
    } catch (err) {
      if (!mountedRef.current || controller.signal.aborted || isAbortError(err)) return;
      setError(err instanceof Error ? err.message : '读取项目图表列表失败。');
    } finally {
      if (listAbortRef.current === controller) {
        listAbortRef.current = null;
        if (mountedRef.current) setLoading(false);
      }
    }
  }, [client, projectId]);

  useEffect(() => {
    mountedRef.current = true;
    void loadList(false);
    return () => {
      mountedRef.current = false;
      listAbortRef.current?.abort();
      listAbortRef.current = null;
      window.clearTimeout(refreshTimerRef.current);
    };
  }, [loadList]);

  // Auto-refresh list on coarse conversation/resync push events (debounced >= 1200ms, never per feed token)
  useEffect(() => {
    if (!client.listDiagrams) return;
    let dirtyWhileHidden = false;
    const scheduleRefresh = () => {
      if (!mountedRef.current) return;
      if (document.visibilityState === 'hidden' || document.hidden) {
        dirtyWhileHidden = true;
        return;
      }
      window.clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = window.setTimeout(() => {
        refreshTimerRef.current = undefined;
        if (mountedRef.current && document.visibilityState !== 'hidden' && !document.hidden) {
          void loadList(true);
        }
      }, 1500);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = undefined;
        return;
      }
      if (dirtyWhileHidden && mountedRef.current) {
        dirtyWhileHidden = false;
        void loadList(true);
      }
    };
    const unsubConv = subscribeServiceEvent('conversation', payload => {
      if (payload.project_id === projectId) scheduleRefresh();
    });
    const unsubResync = subscribeServiceEvent('resync', () => {
      scheduleRefresh();
    });
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      unsubConv();
      unsubResync();
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = undefined;
    };
  }, [client, loadList, projectId]);

  // Dismiss create popover on outside click / Escape
  useEffect(() => {
    if (!createOpen) return;
    const onMouseDown = (event: MouseEvent) => {
      if (panelRef.current && !panelRef.current.contains(event.target as Node)) {
        setCreateOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        setCreateOpen(false);
      }
    };
    document.addEventListener('mousedown', onMouseDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onMouseDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [createOpen]);

  const filteredItems = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      item =>
        item.name.toLowerCase().includes(q) ||
        item.path.toLowerCase().includes(q)
    );
  }, [filter, items]);

  const chooseTemplate = (templateId: DiagramTemplateId) => {
    setSelectedTemplate(templateId);
    setCreateError(null);
    if (!pathTouched) {
      const tpl = TEMPLATE_OPTIONS.find(t => t.id === templateId);
      if (tpl) setPathDraft(tpl.defaultFile);
    }
  };

  const openCreateWithTemplate = (templateId: DiagramTemplateId) => {
    const tpl = TEMPLATE_OPTIONS.find(t => t.id === templateId) ?? TEMPLATE_OPTIONS[0];
    setSelectedTemplate(tpl.id);
    setPathDraft(tpl.defaultFile);
    setPathTouched(false);
    setCreateError(null);
    setCreateOpen(true);
  };

  const handleCreateSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const parsed = normalizeNewDiagramPath(pathDraft);
    if (!parsed.ok) {
      setCreateError(parsed.error);
      return;
    }

    // Avoid accidentally overwriting an existing file if path already exists in list
    const duplicate = items.some(
      item => item.path.replace(/\\/g, '/').toLowerCase() === parsed.path.toLowerCase()
    );
    if (duplicate) {
      setCreateError(`已存在同名文件「${parsed.path}」，请换一个文件名。`);
      return;
    }

    setCreating(true);
    setCreateError(null);
    try {
      const tpl = TEMPLATE_OPTIONS.find(t => t.id === selectedTemplate);
      const doc = createDiagramFromTemplate(selectedTemplate, tpl?.title);
      const xml = serializeDrawioXml(doc);

      if (client.createDiagram) {
        await client.createDiagram(projectId, parsed.path, xml);
      } else {
        await client.writeDiagram(projectId, parsed.path, xml, {
          mustNotExist: true,
          must_not_exist: true,
        });
      }

      if (!mountedRef.current) return;
      setCreateOpen(false);
      await loadList(true);
      onCreatedDiagram?.(parsed.path);
      onOpenDiagram(parsed.path);
    } catch (err) {
      if (!mountedRef.current) return;
      const errObj = err as { status?: unknown; code?: unknown } | null;
      if (errObj?.status === 409 || errObj?.code === 'already_exists' || errObj?.code === 'conflict') {
        setCreateError(`已存在同名文件「${parsed.path}」，请换一个文件名。`);
      } else {
        setCreateFailure(err instanceof Error ? err.message : null);
        setCreateError(CREATE_FAILED);
      }
    } finally {
      if (mountedRef.current) setCreating(false);
    }
  };

  const startRename = (item: DiagramSummary) => {
    if (!canRename || rowBusy) return;
    setConfirmDeletePath(null);
    setRowActionError(null);
    setRenamingPath(item.path);
    setRenameDraft(item.path.replace(/\\/g, '/'));
  };

  const cancelRename = () => {
    if (rowBusy) return;
    setRenamingPath(null);
    setRenameDraft('');
    setRowActionError(null);
  };

  const handleRenameSubmit = async (event: FormEvent, item: DiagramSummary) => {
    event.preventDefault();
    if (!client.renameDiagram || rowBusy) return;
    const parsed = normalizeNewDiagramPath(renameDraft);
    if (!parsed.ok) {
      setRowActionError(parsed.error);
      return;
    }
    const normalizedOld = item.path.replace(/\\/g, '/');
    if (parsed.path === normalizedOld) {
      setRenamingPath(null);
      setRowActionError(null);
      return;
    }
    const duplicate = items.some(
      other =>
        other.path !== item.path &&
        other.path.replace(/\\/g, '/').toLowerCase() === parsed.path.toLowerCase()
    );
    if (duplicate) {
      setRowActionError(`已存在同名文件「${parsed.path}」，请换一个名称。`);
      return;
    }

    setRowBusy(true);
    setRowActionError(null);
    try {
      const renamed = await client.renameDiagram(projectId, item.path, parsed.path, item.etag ?? null);
      if (!mountedRef.current) return;
      const nextPath = renamed?.path || parsed.path;
      const { base } = splitPathParts(nextPath);
      setRenamingPath(null);
      setRenameDraft('');
      setItems(prev =>
        prev.map(entry =>
          entry.path === item.path
            ? {
                ...entry,
                ...renamed,
                path: nextPath,
                name: ('name' in renamed && typeof renamed.name === 'string' && renamed.name) || base || entry.name,
              }
            : entry
        )
      );
      onRenamedDiagram?.(item.path, nextPath);
      publishToast({ message: `已重命名为 ${base || nextPath}`, tone: 'success', durationMs: 2200 });
      void loadList(true);
    } catch (err) {
      if (!mountedRef.current) return;
      setRowActionFailure(err instanceof Error ? err.message : null);
      setRowActionError(RENAME_FAILED);
    } finally {
      if (mountedRef.current) setRowBusy(false);
    }
  };

  const startDelete = (item: DiagramSummary) => {
    if (!canDelete || rowBusy) return;
    setRenamingPath(null);
    setRowActionError(null);
    setConfirmDeletePath(item.path);
  };

  const handleConfirmDelete = async (item: DiagramSummary) => {
    if (!client.deleteDiagram || rowBusy) return;
    setRowBusy(true);
    setRowActionError(null);
    try {
      await client.deleteDiagram(projectId, item.path, item.etag ?? null);
      if (!mountedRef.current) return;
      setConfirmDeletePath(null);
      setItems(prev => prev.filter(entry => entry.path !== item.path));
      onDeletedDiagram?.(item.path);
      const { base } = splitPathParts(item.path);
      publishToast({ message: `已删除图表 ${base || item.name}`, tone: 'info', durationMs: 2200 });
      void loadList(true);
    } catch (err) {
      if (!mountedRef.current) return;
      setRowActionFailure(err instanceof Error ? err.message : null);
      setRowActionError(DELETE_FAILED);
    } finally {
      if (mountedRef.current) setRowBusy(false);
    }
  };

  const rootClasses = ['ds-list-panel', className ?? ''].filter(Boolean).join(' ');

  return (
    <section ref={panelRef} className={rootClasses} aria-label="项目图表列表">
      <header className="ds-list-header">
        <div className="ds-list-title-row">
          <h3 className="ds-list-title">图表</h3>
          <span className="ds-list-count">{items.length}</span>
        </div>
        <div className="ds-list-header-actions">
          <button
            type="button"
            className="ds-icon-btn"
            onClick={() => void loadList(false)}
            title="刷新图表列表"
            aria-label="刷新图表列表"
          >
            <RefreshCw size={13} className={loading ? 'ds-spin' : undefined} aria-hidden="true" />
          </button>
          <div className="ds-menu-anchor">
            <button
              type="button"
              className="ds-create-btn"
              aria-expanded={createOpen}
              onClick={() => {
                if (!createOpen) {
                  setCreateError(null);
                  setPathTouched(false);
                }
                setCreateOpen(v => !v);
              }}
            >
              <Plus size={13} aria-hidden="true" />
              <span>新建图表</span>
            </button>

            {createOpen && (
              <form
                className="ds-popover ds-create-popover ds-popover-right"
                onSubmit={e => void handleCreateSubmit(e)}
                onKeyDown={e => {
                  if (e.key === 'Escape') {
                    e.preventDefault();
                    e.stopPropagation();
                    setCreateOpen(false);
                  }
                }}
                aria-label="新建 .drawio 图表"
              >
                <div className="ds-create-popover-header">
                  <span>新建图表</span>
                  <button
                    type="button"
                    className="ds-icon-btn"
                    aria-label="关闭新建面板"
                    onClick={() => setCreateOpen(false)}
                  >
                    <X size={13} aria-hidden="true" />
                  </button>
                </div>

                <div className="ds-template-grid" role="radiogroup" aria-label="选择图表模板">
                  {TEMPLATE_OPTIONS.map(tpl => {
                    const checked = selectedTemplate === tpl.id;
                    return (
                      <button
                        key={tpl.id}
                        type="button"
                        role="radio"
                        aria-checked={checked}
                        className={checked ? 'ds-template-card ds-template-card-active' : 'ds-template-card'}
                        onClick={() => chooseTemplate(tpl.id)}
                      >
                        <TemplateThumb id={tpl.id} />
                        <span className="ds-template-card-title">{tpl.title}</span>
                        <span className="ds-template-card-desc">{tpl.description}</span>
                      </button>
                    );
                  })}
                </div>

                <div className="ds-create-field">
                  <label className="ds-prop-label" htmlFor="ds-new-diagram-path">
                    保存路径
                  </label>
                  <input
                    id="ds-new-diagram-path"
                    type="text"
                    className="ds-inspector-input"
                    value={pathDraft}
                    placeholder="diagrams/architecture.drawio"
                    onChange={e => {
                      setPathDraft(e.target.value);
                      setPathTouched(true);
                      if (createError) setCreateError(null);
                    }}
                  />
                </div>

                {createError && (
                  <ErrorNotice
                    compact
                    tone="error"
                    role="alert"
                    summary={createError}
                    detail={createError === CREATE_FAILED ? createFailure : undefined}
                  />
                )}

                <div className="ds-create-footer">
                  <button
                    type="button"
                    className="ds-mini-btn"
                    onClick={() => setCreateOpen(false)}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    className="ds-create-btn"
                    disabled={creating}
                  >
                    {creating ? '创建中…' : '创建并打开'}
                  </button>
                </div>
              </form>
            )}
          </div>
        </div>
      </header>

      <div className="ds-list-search">
        <Search size={13} className="ds-list-search-icon" aria-hidden="true" />
        <input
          type="search"
          className="ds-list-search-input"
          value={filter}
          placeholder="筛选文件名或路径…"
          aria-label="筛选图表"
          onChange={e => setFilter(e.target.value)}
        />
      </div>

      {error && (
        <ErrorNotice
          compact
          tone="error"
          role="alert"
          className="ds-notice"
          summary="图表列表读取失败，请重试。"
          detail={error}
          action={<TextButton onClick={() => void loadList(false)}>重试</TextButton>}
        />
      )}

      <div className="ds-list-body">
        {loading && items.length === 0 ? (
          <div className="ds-list-empty" role="status">
            <LoaderCircle size={16} className="ds-spin" aria-hidden="true" />
            <span>正在读取图表…</span>
          </div>
        ) : filteredItems.length === 0 ? (
          <div className="ds-list-empty">
            <FolderOpen size={22} className="ds-list-empty-icon" aria-hidden="true" />
            <p className="ds-list-empty-title">
              {items.length === 0 ? '还没有图表' : '没有匹配的图表'}
            </p>
            {items.length === 0 && (
              <div className="ds-empty-template-pills">
                <button
                  type="button"
                  className="ds-mini-btn"
                  onClick={() => openCreateWithTemplate('architecture')}
                >
                  + 系统架构图
                </button>
                <button
                  type="button"
                  className="ds-mini-btn"
                  onClick={() => openCreateWithTemplate('experiment')}
                >
                  + 实验流程图
                </button>
                <button
                  type="button"
                  className="ds-mini-btn"
                  onClick={() => openCreateWithTemplate('flowchart')}
                >
                  + 算法流程图
                </button>
              </div>
            )}
          </div>
        ) : (
          <ul className="ds-list-items">
            {filteredItems.map(item => {
              const { dir, base } = splitPathParts(item.path);
              const isActive =
                activePath !== undefined &&
                activePath !== null &&
                activePath.replace(/\\/g, '/') === item.path.replace(/\\/g, '/');
              const metaParts: string[] = [];
              if (item.pageCount !== undefined) metaParts.push(`${item.pageCount} 页`);
              if (item.nodeCount !== undefined) metaParts.push(`${item.nodeCount} 节点`);
              if (item.edgeCount !== undefined) metaParts.push(`${item.edgeCount} 连线`);
              const timeStr = formatRelativeTime(item.modifiedAtMs);
              if (timeStr) metaParts.push(timeStr);

              const isRenaming = renamingPath === item.path;
              const isConfirmingDelete = confirmDeletePath === item.path;
              const displayName = base || item.name;
              const rowClasses = [
                'ds-list-row',
                isActive ? 'ds-list-row-active' : '',
                isRenaming ? 'ds-list-row-editing' : '',
                isConfirmingDelete ? 'ds-list-row-deleting' : '',
              ]
                .filter(Boolean)
                .join(' ');

              return (
                <li key={item.path} className={rowClasses}>
                  {isRenaming ? (
                    <form
                      className="ds-list-rename-form"
                      onSubmit={e => void handleRenameSubmit(e, item)}
                      onKeyDown={e => {
                        if (e.key === 'Escape') {
                          e.preventDefault();
                          e.stopPropagation();
                          cancelRename();
                        }
                      }}
                    >
                      <div className="ds-list-rename-row">
                        <input
                          ref={renameInputRef}
                          type="text"
                          className="ds-list-rename-input"
                          value={renameDraft}
                          disabled={rowBusy}
                          aria-label={`重命名图表 ${displayName}`}
                          onChange={e => {
                            setRenameDraft(e.target.value);
                            if (rowActionError) setRowActionError(null);
                          }}
                        />
                        <button
                          type="submit"
                          className="ds-icon-btn ds-list-row-confirm-btn"
                          disabled={rowBusy}
                          title="确认重命名（Enter）"
                          aria-label="确认重命名"
                        >
                          {rowBusy ? (
                            <LoaderCircle size={13} className="ds-spin" aria-hidden="true" />
                          ) : (
                            <Check size={13} aria-hidden="true" />
                          )}
                        </button>
                        <button
                          type="button"
                          className="ds-icon-btn"
                          disabled={rowBusy}
                          title="取消重命名（Esc）"
                          aria-label="取消重命名"
                          onClick={cancelRename}
                        >
                          <X size={13} aria-hidden="true" />
                        </button>
                      </div>
                      {rowActionError && (
                        <ErrorNotice
                          compact
                          tone="error"
                          role="alert"
                          summary={rowActionError}
                          detail={rowActionError === RENAME_FAILED ? rowActionFailure : undefined}
                        />
                      )}
                    </form>
                  ) : isConfirmingDelete ? (
                    <div
                      className="ds-list-delete-confirm"
                      role="group"
                      aria-label={`确认删除 ${displayName}`}
                      onKeyDown={e => {
                        if (e.key === 'Escape') {
                          e.preventDefault();
                          e.stopPropagation();
                          if (!rowBusy) {
                            setConfirmDeletePath(null);
                            setRowActionError(null);
                          }
                        }
                      }}
                    >
                      <div className="ds-list-delete-row">
                        <span className="ds-list-delete-text" title={item.path}>
                          删除「{displayName}」？
                        </span>
                        <div className="ds-list-delete-actions">
                          <button
                            type="button"
                            className="ds-mini-btn ds-mini-btn-danger"
                            disabled={rowBusy}
                            onClick={() => void handleConfirmDelete(item)}
                          >
                            {rowBusy ? '删除中…' : '确认删除'}
                          </button>
                          <button
                            type="button"
                            className="ds-mini-btn"
                            disabled={rowBusy}
                            onClick={() => {
                              setConfirmDeletePath(null);
                              setRowActionError(null);
                            }}
                          >
                            取消
                          </button>
                        </div>
                      </div>
                      {rowActionError && (
                        <ErrorNotice
                          compact
                          tone="error"
                          role="alert"
                          summary={rowActionError}
                          detail={rowActionError === DELETE_FAILED ? rowActionFailure : undefined}
                        />
                      )}
                    </div>
                  ) : (
                    <>
                      <button
                        type="button"
                        className={isActive ? 'ds-list-item ds-list-item-active' : 'ds-list-item'}
                        onClick={() => onOpenDiagram(item.path)}
                        aria-current={isActive ? 'true' : undefined}
                      >
                        <span className="ds-list-item-icon" aria-hidden="true">
                          <FileCode2 size={15} />
                        </span>
                        <span className="ds-list-item-main">
                          <span className="ds-list-item-name">{displayName}</span>
                          {dir && <span className="ds-list-item-dir">{dir}</span>}
                          {metaParts.length > 0 && (
                            <span className="ds-list-item-meta">{metaParts.join(' · ')}</span>
                          )}
                        </span>
                      </button>
                      {(canRename || canDelete) && (
                        <div className="ds-list-item-actions">
                          {canRename && (
                            <button
                              type="button"
                              className="ds-icon-btn ds-list-action-btn"
                              title="重命名图表"
                              aria-label={`重命名 ${displayName}`}
                              onClick={() => startRename(item)}
                            >
                              <Pencil size={12} aria-hidden="true" />
                            </button>
                          )}
                          {canDelete && (
                            <button
                              type="button"
                              className="ds-icon-btn ds-list-action-btn ds-list-action-danger"
                              title="删除图表"
                              aria-label={`删除 ${displayName}`}
                              onClick={() => startDelete(item)}
                            >
                              <Trash2 size={12} aria-hidden="true" />
                            </button>
                          )}
                        </div>
                      )}
                    </>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </section>
  );
}
