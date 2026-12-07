import { useEffect, useRef, useState } from 'react';
import {
  BookmarkPlus,
  ChevronDown,
  Code2,
  Download,
  GitBranch,
  Hand,
  LayoutGrid,
  Maximize2,
  MessageSquareQuote,
  Minimize2,
  Minus,
  MousePointer2,
  Plus,
  Redo2,
  Scan,
  Shapes,
  Undo2,
  Workflow,
  X,
} from 'lucide-react';
import {
  SHAPE_LABELS,
  type DiagramPage,
  type DiagramSyncStatus,
  type LayoutDirection,
  type ShapeKind,
  type ToolMode,
} from './types';

export interface DiagramToolbarProps {
  pages: DiagramPage[];
  activePageId: string;
  viewMode: 'canvas' | 'xml';
  toolMode: ToolMode;
  syncStatus: DiagramSyncStatus;
  zoomScale: number;
  selectionCount: number;
  canUndo: boolean;
  canRedo: boolean;
  readOnly?: boolean;
  expanded?: boolean;
  registeringMaterial?: boolean;
  onSelectPage: (pageId: string) => void;
  onAddPage: () => void;
  onRenamePage: (pageId: string, name: string) => void;
  onDeletePage: (pageId: string) => void;
  onViewModeChange: (mode: 'canvas' | 'xml') => void;
  onToolModeChange: (mode: ToolMode) => void;
  onInsertShape: (shape: ShapeKind) => void;
  onUndo: () => void;
  onRedo: () => void;
  onAutoLayout: (direction: LayoutDirection) => void;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onResetZoom: () => void;
  onFitToView: () => void;
  onCiteSelection?: () => void;
  onRegisterMaterial?: () => void;
  onExportDrawio: () => void;
  onExportSvg: () => void;
  onExportPng: () => void;
  onToggleExpand?: () => void;
  onClose?: () => void;
}

const ALL_SHAPES: readonly ShapeKind[] = [
  'rounded',
  'rectangle',
  'ellipse',
  'diamond',
  'cylinder',
  'actor',
  'cloud',
  'container',
  'swimlane',
  'note',
];

function ShapeGlyph({ shape }: { shape: ShapeKind }) {
  switch (shape) {
    case 'rectangle':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <rect x="2" y="4" width="12" height="8" rx="1" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      );
    case 'rounded':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <rect x="2" y="4" width="12" height="8" rx="3" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      );
    case 'ellipse':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <ellipse cx="8" cy="8" rx="6" ry="4.2" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      );
    case 'diamond':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M 8 2.2 L 13.8 8 L 8 13.8 L 2.2 8 Z" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
        </svg>
      );
    case 'cylinder':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <ellipse cx="8" cy="4.2" rx="4.8" ry="1.9" fill="none" stroke="currentColor" strokeWidth="1.3" />
          <path d="M 3.2 4.2 L 3.2 11.8 A 4.8 1.9 0 0 0 12.8 11.8 L 12.8 4.2" fill="none" stroke="currentColor" strokeWidth="1.3" />
        </svg>
      );
    case 'actor':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <circle cx="8" cy="4" r="2" fill="none" stroke="currentColor" strokeWidth="1.3" />
          <path d="M 8 6 L 8 10.2 M 4.6 7.8 L 11.4 7.8 M 8 10.2 L 5.2 14 M 8 10.2 L 10.8 14" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
        </svg>
      );
    case 'cloud':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M 4.5 12 H 11.8 A 2.6 2.6 0 0 0 12.1 6.9 A 3.6 3.6 0 0 0 5.3 6.2 A 2.8 2.8 0 0 0 4.5 12 Z" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
        </svg>
      );
    case 'container':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <rect x="2" y="2.5" width="12" height="11" rx="2" fill="none" stroke="currentColor" strokeWidth="1.3" strokeDasharray="3 2" />
        </svg>
      );
    case 'swimlane':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <rect x="2" y="2.5" width="12" height="11" rx="1.8" fill="none" stroke="currentColor" strokeWidth="1.3" />
          <path d="M 2 6 L 14 6" stroke="currentColor" strokeWidth="1.3" />
        </svg>
      );
    case 'note':
      return (
        <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <path d="M 3 2.5 H 10.2 L 13 5.3 V 13.5 H 3 Z" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
          <path d="M 10.2 2.5 V 5.3 H 13" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" />
        </svg>
      );
  }
}

function getSyncPillMeta(status: DiagramSyncStatus, readOnly: boolean): { label: string; tone: string } {
  if (readOnly) {
    return { label: '只读预览', tone: 'neutral' };
  }
  switch (status) {
    case 'loading':
      return { label: '加载中…', tone: 'neutral' };
    case 'saving':
      return { label: '保存中…', tone: 'live' };
    case 'dirty':
      return { label: '未保存', tone: 'warning' };
    case 'agent-updated':
      return { label: 'Agent 刚更新', tone: 'live' };
    case 'conflict':
      return { label: '有外部更新', tone: 'warning' };
    case 'error':
      return { label: '同步失败', tone: 'danger' };
    case 'synced':
    case 'idle':
    default:
      return { label: '已同步', tone: 'synced' };
  }
}

export function DiagramToolbar({
  pages,
  activePageId,
  viewMode,
  toolMode,
  syncStatus,
  zoomScale,
  selectionCount,
  canUndo,
  canRedo,
  readOnly = false,
  expanded = false,
  registeringMaterial = false,
  onSelectPage,
  onAddPage,
  onRenamePage,
  onDeletePage,
  onViewModeChange,
  onToolModeChange,
  onInsertShape,
  onUndo,
  onRedo,
  onAutoLayout,
  onZoomIn,
  onZoomOut,
  onResetZoom,
  onFitToView,
  onCiteSelection,
  onRegisterMaterial,
  onExportDrawio,
  onExportSvg,
  onExportPng,
  onToggleExpand,
  onClose,
}: DiagramToolbarProps) {
  const [openMenu, setOpenMenu] = useState<'shapes' | 'layout' | 'export' | null>(null);
  const [renamingPageId, setRenamingPageId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const toolbarRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!openMenu) return;
    const onPointerDown = (event: MouseEvent) => {
      if (toolbarRef.current && !toolbarRef.current.contains(event.target as Node)) {
        setOpenMenu(null);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setOpenMenu(null);
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [openMenu]);

  const syncPill = getSyncPillMeta(syncStatus, readOnly);
  const zoomPercent = `${Math.round(zoomScale * 100)}%`;

  const commitRename = () => {
    if (renamingPageId) {
      const next = renameDraft.trim();
      if (next) {
        onRenamePage(renamingPageId, next);
      }
      setRenamingPageId(null);
    }
  };

  return (
    <div ref={toolbarRef} className="ds-toolbar-shell">
      {/* Row 1: Page tabs + sync status + view switch */}
      <div className="ds-topbar">
        <div className="ds-page-tabs" role="tablist" aria-label="图表页面">
          {pages.map(page => {
            const isActive = page.id === activePageId;
            const isRenaming = renamingPageId === page.id;
            return (
              <div
                key={page.id}
                className={isActive ? 'ds-page-tab ds-page-tab-active' : 'ds-page-tab'}
                role="tab"
                aria-selected={isActive}
              >
                {isRenaming ? (
                  <input
                    className="ds-page-rename-input"
                    value={renameDraft}
                    autoFocus
                    aria-label="重命名页面"
                    onChange={e => setRenameDraft(e.target.value)}
                    onBlur={commitRename}
                    onKeyDown={e => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        commitRename();
                      } else if (e.key === 'Escape') {
                        e.preventDefault();
                        setRenamingPageId(null);
                      }
                    }}
                  />
                ) : (
                  <button
                    type="button"
                    className="ds-page-tab-btn"
                    onClick={() => onSelectPage(page.id)}
                    onDoubleClick={() => {
                      if (readOnly) return;
                      setRenamingPageId(page.id);
                      setRenameDraft(page.name);
                    }}
                    title={readOnly ? page.name : `${page.name}（双击重命名）`}
                  >
                    <span className="ds-page-tab-name">{page.name}</span>
                  </button>
                )}
                {!readOnly && pages.length > 1 && !isRenaming && (
                  <button
                    type="button"
                    className="ds-page-tab-close"
                    aria-label={`删除页面 ${page.name}`}
                    title="删除页面"
                    onClick={e => {
                      e.stopPropagation();
                      onDeletePage(page.id);
                    }}
                  >
                    <X size={11} aria-hidden="true" />
                  </button>
                )}
              </div>
            );
          })}
          {!readOnly && (
            <button
              type="button"
              className="ds-icon-btn ds-add-page-btn"
              onClick={onAddPage}
              title="新增页面"
              aria-label="新增页面"
            >
              <Plus size={14} aria-hidden="true" />
            </button>
          )}
        </div>

        <div className="ds-topbar-right">
          <span className="ds-sync-pill" data-tone={syncPill.tone} role="status">
            <span className="ds-sync-dot" aria-hidden="true" />
            <span>{syncPill.label}</span>
          </span>

          <div className="ds-segmented" role="group" aria-label="视图切换">
            <button
              type="button"
              className="ds-seg-btn"
              aria-pressed={viewMode === 'canvas'}
              onClick={() => onViewModeChange('canvas')}
              title="画布"
            >
              <Workflow size={14} aria-hidden="true" />
              <span>画布</span>
            </button>
            <button
              type="button"
              className="ds-seg-btn"
              aria-pressed={viewMode === 'xml'}
              onClick={() => onViewModeChange('xml')}
              title="XML 源码"
            >
              <Code2 size={14} aria-hidden="true" />
              <span>XML 源码</span>
            </button>
          </div>

          {onToggleExpand && (
            <button
              type="button"
              className="ds-icon-btn"
              onClick={onToggleExpand}
              title={expanded ? '退出全屏' : '展开全屏'}
              aria-label={expanded ? '退出全屏' : '展开全屏'}
            >
              {expanded ? <Minimize2 size={16} aria-hidden="true" /> : <Maximize2 size={16} aria-hidden="true" />}
            </button>
          )}
          {onClose && (
            <button
              type="button"
              className="ds-icon-btn"
              onClick={onClose}
              title="关闭图表"
              aria-label="关闭图表"
            >
              <X size={16} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>

      {/* Row 2: Action toolbar (visible in Canvas view) */}
      {viewMode === 'canvas' && (
        <div className="ds-actionbar" role="toolbar" aria-label="图表编辑工具栏">
          <div className="ds-action-group">
            {/* Interaction mode selector */}
            <div className="ds-segmented" role="group" aria-label="操作模式">
              <button
                type="button"
                className="ds-seg-btn"
                aria-pressed={toolMode === 'select'}
                onClick={() => onToolModeChange('select')}
                title="选择（V）"
              >
                <MousePointer2 size={14} aria-hidden="true" />
                <span className="ds-btn-label">选择</span>
              </button>
              <button
                type="button"
                className="ds-seg-btn"
                aria-pressed={toolMode === 'pan'}
                onClick={() => onToolModeChange('pan')}
                title="平移（H）"
              >
                <Hand size={14} aria-hidden="true" />
                <span className="ds-btn-label">平移</span>
              </button>
              {!readOnly && (
                <button
                  type="button"
                  className="ds-seg-btn"
                  aria-pressed={toolMode === 'connect'}
                  onClick={() => onToolModeChange('connect')}
                  title="连线（C）"
                >
                  <GitBranch size={14} aria-hidden="true" />
                  <span className="ds-btn-label">连线</span>
                </button>
              )}
            </div>

            {!readOnly && (
              <>
                <span className="ds-divider" aria-hidden="true" />

                {/* Shape insert menu */}
                <div className="ds-menu-anchor">
                  <button
                    type="button"
                    className="ds-tool-btn"
                    aria-expanded={openMenu === 'shapes'}
                    onClick={() => setOpenMenu(curr => (curr === 'shapes' ? null : 'shapes'))}
                    title="图形"
                  >
                    <Shapes size={14} aria-hidden="true" />
                    <span className="ds-btn-label">图形</span>
                    <ChevronDown size={12} aria-hidden="true" />
                  </button>
                  {openMenu === 'shapes' && (
                    <div className="ds-popover ds-shape-popover" role="menu" aria-label="插入图形">
                      <div className="ds-shape-grid">
                        {ALL_SHAPES.map(shape => (
                          <button
                            key={shape}
                            type="button"
                            className="ds-shape-item"
                            role="menuitem"
                            onClick={() => {
                              onInsertShape(shape);
                              setOpenMenu(null);
                            }}
                          >
                            <ShapeGlyph shape={shape} />
                            <span>{SHAPE_LABELS[shape]}</span>
                          </button>
                        ))}
                      </div>
                    </div>
                  )}
                </div>

                {/* Undo / Redo */}
                <div className="ds-btn-pair">
                  <button
                    type="button"
                    className="ds-icon-btn"
                    disabled={!canUndo}
                    onClick={onUndo}
                    title="撤销（Ctrl+Z）"
                    aria-label="撤销"
                  >
                    <Undo2 size={16} aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    className="ds-icon-btn"
                    disabled={!canRedo}
                    onClick={onRedo}
                    title="重做（Ctrl+Shift+Z）"
                    aria-label="重做"
                  >
                    <Redo2 size={16} aria-hidden="true" />
                  </button>
                </div>

                {/* Auto-Layout dropdown */}
                <div className="ds-menu-anchor">
                  <button
                    type="button"
                    className="ds-tool-btn"
                    aria-expanded={openMenu === 'layout'}
                    onClick={() => setOpenMenu(curr => (curr === 'layout' ? null : 'layout'))}
                    title="自动布局"
                  >
                    <LayoutGrid size={14} aria-hidden="true" />
                    <span className="ds-btn-label">自动布局</span>
                    <ChevronDown size={12} aria-hidden="true" />
                  </button>
                  {openMenu === 'layout' && (
                    <div className="ds-popover ds-list-popover" role="menu" aria-label="自动布局方向">
                      <button
                        type="button"
                        className="ds-menu-item"
                        role="menuitem"
                        onClick={() => {
                          onAutoLayout('LR');
                          setOpenMenu(null);
                        }}
                      >
                        <span>横排（左 → 右）</span>
                      </button>
                      <button
                        type="button"
                        className="ds-menu-item"
                        role="menuitem"
                        onClick={() => {
                          onAutoLayout('TB');
                          setOpenMenu(null);
                        }}
                      >
                        <span>竖排（上 → 下）</span>
                      </button>
                    </div>
                  )}
                </div>
              </>
            )}

            <span className="ds-divider" aria-hidden="true" />

            {/* Zoom controls */}
            <div className="ds-zoom-cluster" role="group" aria-label="缩放控制">
              <button
                type="button"
                className="ds-icon-btn"
                onClick={onZoomOut}
                title="缩小（-）"
                aria-label="缩小"
              >
                <Minus size={16} aria-hidden="true" />
              </button>
              <button
                type="button"
                className="ds-zoom-readout"
                onClick={onResetZoom}
                title="重置缩放"
              >
                {zoomPercent}
              </button>
              <button
                type="button"
                className="ds-icon-btn"
                onClick={onZoomIn}
                title="放大（+）"
                aria-label="放大"
              >
                <Plus size={16} aria-hidden="true" />
              </button>
              <button
                type="button"
                className="ds-icon-btn"
                onClick={onFitToView}
                title="适应画布（0）"
                aria-label="适应画布"
              >
                <Scan size={16} aria-hidden="true" />
              </button>
            </div>
          </div>

          <div className="ds-action-group ds-action-group-right">
            {onCiteSelection && (
              <button
                type="button"
                className="ds-tool-btn"
                onClick={onCiteSelection}
                title="引用到对话"
              >
                <MessageSquareQuote size={14} aria-hidden="true" />
                <span className="ds-btn-label">
                  {selectionCount > 0 ? `引用选中 ${selectionCount}` : '引用到对话'}
                </span>
              </button>
            )}

            {onRegisterMaterial && (
              <button
                type="button"
                className="ds-tool-btn"
                disabled={registeringMaterial}
                onClick={onRegisterMaterial}
                title="登记为资料"
              >
                <BookmarkPlus size={14} aria-hidden="true" />
                <span className="ds-btn-label">{registeringMaterial ? '登记中…' : '登记为资料'}</span>
              </button>
            )}

            {/* Export dropdown */}
            <div className="ds-menu-anchor">
              <button
                type="button"
                className="ds-tool-btn"
                aria-expanded={openMenu === 'export'}
                onClick={() => setOpenMenu(curr => (curr === 'export' ? null : 'export'))}
                title="导出"
              >
                <Download size={14} aria-hidden="true" />
                <span className="ds-btn-label">导出</span>
                <ChevronDown size={12} aria-hidden="true" />
              </button>
              {openMenu === 'export' && (
                <div className="ds-popover ds-list-popover ds-popover-right" role="menu" aria-label="导出格式">
                  <button
                    type="button"
                    className="ds-menu-item"
                    role="menuitem"
                    onClick={() => {
                      onExportDrawio();
                      setOpenMenu(null);
                    }}
                  >
                    <span>导出 .drawio</span>
                  </button>
                  <button
                    type="button"
                    className="ds-menu-item"
                    role="menuitem"
                    onClick={() => {
                      onExportSvg();
                      setOpenMenu(null);
                    }}
                  >
                    <span>导出 .svg</span>
                  </button>
                  <button
                    type="button"
                    className="ds-menu-item"
                    role="menuitem"
                    onClick={() => {
                      onExportPng();
                      setOpenMenu(null);
                    }}
                  >
                    <span>导出 .png（2×）</span>
                  </button>
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
