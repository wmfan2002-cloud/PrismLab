import { useEffect, useRef, useState } from 'react';
import {
  AlignCenterHorizontal,
  AlignCenterVertical,
  AlignEndHorizontal,
  AlignEndVertical,
  AlignHorizontalSpaceAround,
  AlignStartHorizontal,
  AlignStartVertical,
  AlignVerticalSpaceAround,
  ArrowDownToLine,
  ArrowUpToLine,
  MessageSquareQuote,
  RotateCcw,
  Trash2,
  X,
} from 'lucide-react';
import {
  ARROW_LABELS,
  DIAGRAM_COLOR_PRESETS,
  ROUTING_LABELS,
  SHAPE_LABELS,
  type AlignMode,
  type ArrowKind,
  type DiagramEdge,
  type DiagramNode,
  type DistributeAxis,
  type RoutingKind,
  type ShapeKind,
} from './types';

export interface DiagramInspectorProps {
  selectedNodes: DiagramNode[];
  selectedEdges: DiagramEdge[];
  readOnly?: boolean;
  onUpdateNodes: (patch: Partial<DiagramNode>) => void;
  onUpdateEdges: (patch: Partial<DiagramEdge>) => void;
  onLayerAction: (direction: 'forward' | 'backward') => void;
  onAlignNodes: (mode: AlignMode) => void;
  onDistributeNodes: (axis: DistributeAxis) => void;
  onDeleteSelection: () => void;
  onClearSelection: () => void;
  onCiteSelection?: () => void;
}

const SHAPE_OPTIONS: readonly ShapeKind[] = [
  'rectangle',
  'rounded',
  'ellipse',
  'diamond',
  'cylinder',
  'actor',
  'cloud',
  'container',
  'swimlane',
  'note',
];

const ROUTING_OPTIONS: readonly RoutingKind[] = ['orthogonal', 'curved', 'straight'];
const ARROW_OPTIONS: readonly ArrowKind[] = ['none', 'classic', 'open', 'block', 'diamond', 'oval'];
const STROKE_WIDTHS: readonly number[] = [1, 1.5, 2, 3];

const TEXT_SWATCHES: ReadonlyArray<{ id: string; label: string; hex: string; border: string }> = [
  { id: 'ink', label: '深墨', hex: '#0f172a', border: '#475569' },
  { id: 'slate', label: '灰蓝', hex: '#475569', border: '#64748b' },
  { id: 'blue', label: '研究蓝', hex: '#1e3a8a', border: '#3b82f6' },
  { id: 'emerald', label: '青绿', hex: '#065f46', border: '#10b981' },
  { id: 'amber', label: '琥珀', hex: '#78350f', border: '#f59e0b' },
  { id: 'rose', label: '珊瑚红', hex: '#7f1d1d', border: '#ef4444' },
  { id: 'violet', label: '靛紫', hex: '#4c1d95', border: '#8b5cf6' },
  { id: 'light', label: '浅白', hex: '#f8fafc', border: '#94a3b8' },
];

function ColorPaletteRow({
  label,
  value,
  swatches,
  allowNone = false,
  disabled = false,
  onChange,
}: {
  label: string;
  value?: string;
  swatches: ReadonlyArray<{ id: string; label: string; hex: string; border: string }>;
  allowNone?: boolean;
  disabled?: boolean;
  onChange: (hex: string | undefined) => void;
}) {
  const [hexDraft, setHexDraft] = useState(value ?? '');

  useEffect(() => {
    setHexDraft(value ?? '');
  }, [value]);

  const normalizedVal = (value ?? '').toLowerCase();

  const commitHex = () => {
    const trimmed = hexDraft.trim();
    if (!trimmed) {
      onChange(undefined);
      return;
    }
    if (trimmed.toLowerCase() === 'none') {
      onChange('none');
      return;
    }
    const candidate = trimmed.startsWith('#') ? trimmed : `#${trimmed}`;
    if (/^#[0-9a-fA-F]{6}$/.test(candidate) || /^#[0-9a-fA-F]{3}$/.test(candidate)) {
      onChange(candidate.toLowerCase());
    } else {
      setHexDraft(value ?? '');
    }
  };

  return (
    <div className="ds-prop-group">
      <div className="ds-prop-header">
        <span className="ds-prop-label">{label}</span>
        <input
          type="text"
          className="ds-hex-input"
          value={hexDraft}
          disabled={disabled}
          placeholder="#hex"
          aria-label={`${label} 十六进制色值`}
          onChange={e => setHexDraft(e.target.value)}
          onBlur={commitHex}
          onKeyDown={e => {
            if (e.key === 'Enter') {
              e.preventDefault();
              commitHex();
            }
          }}
        />
      </div>
      <div className="ds-swatch-row" role="group" aria-label={label}>
        {allowNone && (
          <button
            type="button"
            className="ds-swatch-btn"
            disabled={disabled}
            aria-pressed={normalizedVal === 'none'}
            title="透明（无填充）"
            aria-label="透明（无填充）"
            onClick={() => onChange('none')}
          >
            <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
              <rect x="1" y="1" width="14" height="14" rx="3" fill="#ffffff" stroke="#94a3b8" strokeWidth="1" />
              <path d="M 3 13 L 13 3" stroke="#ef4444" strokeWidth="1.4" strokeLinecap="round" />
            </svg>
          </button>
        )}
        {swatches.map(swatch => {
          const isActive = normalizedVal === swatch.hex.toLowerCase();
          return (
            <button
              key={swatch.id}
              type="button"
              className="ds-swatch-btn"
              disabled={disabled}
              aria-pressed={isActive}
              title={`${swatch.label} (${swatch.hex})`}
              aria-label={`${swatch.label} ${swatch.hex}`}
              onClick={() => onChange(swatch.hex)}
            >
              <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
                <rect
                  x="1"
                  y="1"
                  width="14"
                  height="14"
                  rx="3"
                  fill={swatch.hex}
                  stroke={swatch.border}
                  strokeWidth="1.2"
                />
              </svg>
            </button>
          );
        })}
      </div>
    </div>
  );
}

export function DiagramInspector({
  selectedNodes,
  selectedEdges,
  readOnly = false,
  onUpdateNodes,
  onUpdateEdges,
  onLayerAction,
  onAlignNodes,
  onDistributeNodes,
  onDeleteSelection,
  onClearSelection,
  onCiteSelection,
}: DiagramInspectorProps) {
  const nodeCount = selectedNodes.length;
  const edgeCount = selectedEdges.length;
  const isNodePrimary = nodeCount > 0;
  const primaryNode = selectedNodes[0];
  const primaryEdge = selectedEdges[0];

  const [nodeLabelDraft, setNodeLabelDraft] = useState(primaryNode?.label ?? '');
  const [edgeLabelDraft, setEdgeLabelDraft] = useState(primaryEdge?.label ?? '');
  const nodeCommitRef = useRef(onUpdateNodes);
  nodeCommitRef.current = onUpdateNodes;
  const edgeCommitRef = useRef(onUpdateEdges);
  edgeCommitRef.current = onUpdateEdges;

  useEffect(() => {
    setNodeLabelDraft(primaryNode?.label ?? '');
  }, [primaryNode?.id, primaryNode?.label]);

  useEffect(() => {
    setEdgeLabelDraft(primaryEdge?.label ?? '');
  }, [primaryEdge?.id, primaryEdge?.label]);

  if (nodeCount === 0 && edgeCount === 0) return null;

  const fillSwatches = DIAGRAM_COLOR_PRESETS.map(p => ({
    id: p.id,
    label: p.label,
    hex: p.fill,
    border: p.stroke,
  }));
  const strokeSwatches = DIAGRAM_COLOR_PRESETS.map(p => ({
    id: p.id,
    label: p.label,
    hex: p.stroke,
    border: p.stroke,
  }));

  const headerTitle =
    nodeCount > 0 && edgeCount > 0
      ? `已选 ${nodeCount} 个节点 · ${edgeCount} 条连线`
      : nodeCount === 1
        ? SHAPE_LABELS[primaryNode.shape]
        : nodeCount > 1
          ? `已选 ${nodeCount} 个节点`
          : edgeCount === 1
            ? '连线属性'
            : `已选 ${edgeCount} 条连线`;

  return (
    <aside className="ds-inspector" aria-label="元素属性检查器">
      <div className="ds-inspector-header">
        <span className="ds-inspector-title">{headerTitle}</span>
        <button
          type="button"
          className="ds-icon-btn ds-inspector-close"
          onClick={onClearSelection}
          title="取消选中"
          aria-label="取消选中"
        >
          <X size={13} aria-hidden="true" />
        </button>
      </div>

      <div className="ds-inspector-body">
        {isNodePrimary && primaryNode && (
          <>
            {nodeCount === 1 && (
              <div className="ds-prop-group ds-prop-span">
                <label className="ds-prop-label" htmlFor="ds-node-label-field">
                  文本标签
                </label>
                <textarea
                  id="ds-node-label-field"
                  className="ds-inspector-textarea"
                  rows={2}
                  disabled={readOnly}
                  value={nodeLabelDraft}
                  placeholder="输入节点文字…"
                  onChange={e => setNodeLabelDraft(e.target.value)}
                  onBlur={() => {
                    if (!readOnly && nodeLabelDraft !== primaryNode.label) {
                      nodeCommitRef.current({ label: nodeLabelDraft });
                    }
                  }}
                  onKeyDown={e => {
                    if (e.nativeEvent.isComposing) return;
                    if (e.key === 'Escape') {
                      e.stopPropagation();
                      setNodeLabelDraft(primaryNode.label);
                      e.currentTarget.blur();
                    } else if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                      e.preventDefault();
                      e.currentTarget.blur();
                    }
                  }}
                />
              </div>
            )}

            <div className="ds-prop-group">
              <label className="ds-prop-label" htmlFor="ds-node-shape-select">
                图形类型
              </label>
              <select
                id="ds-node-shape-select"
                className="ds-inspector-select"
                disabled={readOnly}
                value={primaryNode.shape}
                onChange={e => onUpdateNodes({ shape: e.target.value as ShapeKind })}
              >
                {SHAPE_OPTIONS.map(shape => (
                  <option key={shape} value={shape}>
                    {SHAPE_LABELS[shape]}
                  </option>
                ))}
              </select>
            </div>

            <ColorPaletteRow
              label="填充颜色"
              value={primaryNode.fillColor}
              swatches={fillSwatches}
              allowNone
              disabled={readOnly}
              onChange={hex => onUpdateNodes({ fillColor: hex })}
            />

            <ColorPaletteRow
              label="边框颜色"
              value={primaryNode.strokeColor}
              swatches={strokeSwatches}
              disabled={readOnly}
              onChange={hex => onUpdateNodes({ strokeColor: hex })}
            />

            <ColorPaletteRow
              label="文字颜色"
              value={primaryNode.fontColor}
              swatches={TEXT_SWATCHES}
              disabled={readOnly}
              onChange={hex => onUpdateNodes({ fontColor: hex })}
            />

            <div className="ds-prop-group">
              <span className="ds-prop-label">线宽与样式</span>
              <div className="ds-inline-controls">
                <div className="ds-segmented" role="group" aria-label="边框线宽">
                  {STROKE_WIDTHS.map(w => (
                    <button
                      key={w}
                      type="button"
                      className="ds-seg-btn"
                      disabled={readOnly}
                      aria-pressed={(primaryNode.strokeWidth ?? 1.5) === w}
                      onClick={() => onUpdateNodes({ strokeWidth: w })}
                    >
                      {w}
                    </button>
                  ))}
                </div>
                <button
                  type="button"
                  className="ds-chip-toggle"
                  disabled={readOnly}
                  aria-pressed={Boolean(primaryNode.dashed)}
                  onClick={() => onUpdateNodes({ dashed: !primaryNode.dashed })}
                >
                  虚线
                </button>
              </div>
            </div>

            {!readOnly && (
              <div className="ds-prop-group">
                <span className="ds-prop-label">图层顺序</span>
                <div className="ds-inline-controls">
                  <button
                    type="button"
                    className="ds-mini-btn"
                    onClick={() => onLayerAction('forward')}
                    title="上移一层"
                  >
                    <ArrowUpToLine size={13} aria-hidden="true" />
                    <span>上移</span>
                  </button>
                  <button
                    type="button"
                    className="ds-mini-btn"
                    onClick={() => onLayerAction('backward')}
                    title="下移一层"
                  >
                    <ArrowDownToLine size={13} aria-hidden="true" />
                    <span>下移</span>
                  </button>
                </div>
              </div>
            )}

            {!readOnly && nodeCount >= 2 && (
              <div className="ds-prop-group ds-prop-span">
                <span className="ds-prop-label">对齐与分布</span>
                <div className="ds-align-row">
                  <button type="button" className="ds-icon-btn" title="左对齐" aria-label="左对齐" onClick={() => onAlignNodes('left')}>
                    <AlignStartVertical size={13} aria-hidden="true" />
                  </button>
                  <button type="button" className="ds-icon-btn" title="水平居中" aria-label="水平居中" onClick={() => onAlignNodes('center')}>
                    <AlignCenterVertical size={13} aria-hidden="true" />
                  </button>
                  <button type="button" className="ds-icon-btn" title="右对齐" aria-label="右对齐" onClick={() => onAlignNodes('right')}>
                    <AlignEndVertical size={13} aria-hidden="true" />
                  </button>
                  <button type="button" className="ds-icon-btn" title="顶对齐" aria-label="顶对齐" onClick={() => onAlignNodes('top')}>
                    <AlignStartHorizontal size={13} aria-hidden="true" />
                  </button>
                  <button type="button" className="ds-icon-btn" title="垂直居中" aria-label="垂直居中" onClick={() => onAlignNodes('middle')}>
                    <AlignCenterHorizontal size={13} aria-hidden="true" />
                  </button>
                  <button type="button" className="ds-icon-btn" title="底对齐" aria-label="底对齐" onClick={() => onAlignNodes('bottom')}>
                    <AlignEndHorizontal size={13} aria-hidden="true" />
                  </button>
                  {nodeCount >= 3 && (
                    <>
                      <button type="button" className="ds-icon-btn" title="水平等距分布" aria-label="水平等距分布" onClick={() => onDistributeNodes('horizontal')}>
                        <AlignHorizontalSpaceAround size={13} aria-hidden="true" />
                      </button>
                      <button type="button" className="ds-icon-btn" title="垂直等距分布" aria-label="垂直等距分布" onClick={() => onDistributeNodes('vertical')}>
                        <AlignVerticalSpaceAround size={13} aria-hidden="true" />
                      </button>
                    </>
                  )}
                </div>
              </div>
            )}
          </>
        )}

        {!isNodePrimary && primaryEdge && (
          <>
            {edgeCount === 1 && (
              <div className="ds-prop-group ds-prop-span">
                <label className="ds-prop-label" htmlFor="ds-edge-label-field">
                  连线标签
                </label>
                <input
                  id="ds-edge-label-field"
                  type="text"
                  className="ds-inspector-input"
                  disabled={readOnly}
                  value={edgeLabelDraft}
                  placeholder="输入连线说明…"
                  onChange={e => setEdgeLabelDraft(e.target.value)}
                  onBlur={() => {
                    if (!readOnly && edgeLabelDraft !== primaryEdge.label) {
                      edgeCommitRef.current({ label: edgeLabelDraft });
                    }
                  }}
                  onKeyDown={e => {
                    if (e.nativeEvent.isComposing) return;
                    if (e.key === 'Escape') {
                      e.stopPropagation();
                      setEdgeLabelDraft(primaryEdge.label);
                      e.currentTarget.blur();
                    } else if (e.key === 'Enter') {
                      e.preventDefault();
                      e.currentTarget.blur();
                    }
                  }}
                />
              </div>
            )}

            <div className="ds-prop-group">
              <label className="ds-prop-label" htmlFor="ds-edge-routing-select">
                路由样式
              </label>
              <select
                id="ds-edge-routing-select"
                className="ds-inspector-select"
                disabled={readOnly}
                value={primaryEdge.routing}
                onChange={e => onUpdateEdges({ routing: e.target.value as RoutingKind })}
              >
                {ROUTING_OPTIONS.map(r => (
                  <option key={r} value={r}>
                    {ROUTING_LABELS[r]}
                  </option>
                ))}
              </select>
            </div>

            <div className="ds-prop-group">
              <label className="ds-prop-label" htmlFor="ds-edge-start-arrow">
                起点箭头
              </label>
              <select
                id="ds-edge-start-arrow"
                className="ds-inspector-select"
                disabled={readOnly}
                value={primaryEdge.startArrow}
                onChange={e => onUpdateEdges({ startArrow: e.target.value as ArrowKind })}
              >
                {ARROW_OPTIONS.map(a => (
                  <option key={a} value={a}>
                    {ARROW_LABELS[a]}
                  </option>
                ))}
              </select>
            </div>

            <div className="ds-prop-group">
              <label className="ds-prop-label" htmlFor="ds-edge-end-arrow">
                终点箭头
              </label>
              <select
                id="ds-edge-end-arrow"
                className="ds-inspector-select"
                disabled={readOnly}
                value={primaryEdge.endArrow}
                onChange={e => onUpdateEdges({ endArrow: e.target.value as ArrowKind })}
              >
                {ARROW_OPTIONS.map(a => (
                  <option key={a} value={a}>
                    {ARROW_LABELS[a]}
                  </option>
                ))}
              </select>
            </div>

            <ColorPaletteRow
              label="线条颜色"
              value={primaryEdge.strokeColor}
              swatches={strokeSwatches}
              disabled={readOnly}
              onChange={hex => onUpdateEdges({ strokeColor: hex })}
            />

            <div className="ds-prop-group">
              <span className="ds-prop-label">线宽与样式</span>
              <div className="ds-inline-controls">
                <div className="ds-segmented" role="group" aria-label="连线线宽">
                  {STROKE_WIDTHS.map(w => (
                    <button
                      key={w}
                      type="button"
                      className="ds-seg-btn"
                      disabled={readOnly}
                      aria-pressed={(primaryEdge.strokeWidth ?? 1.5) === w}
                      onClick={() => onUpdateEdges({ strokeWidth: w })}
                    >
                      {w}
                    </button>
                  ))}
                </div>
                <button
                  type="button"
                  className="ds-chip-toggle"
                  disabled={readOnly}
                  aria-pressed={Boolean(primaryEdge.dashed)}
                  onClick={() => onUpdateEdges({ dashed: !primaryEdge.dashed })}
                >
                  虚线
                </button>
              </div>
            </div>

            {!readOnly && primaryEdge.waypoints.length > 0 && (
              <div className="ds-prop-group">
                <button
                  type="button"
                  className="ds-mini-btn"
                  onClick={() => onUpdateEdges({ waypoints: [] })}
                >
                  <RotateCcw size={12} aria-hidden="true" />
                  <span>重置手动拐点</span>
                </button>
              </div>
            )}
          </>
        )}

        <div className="ds-inspector-actions">
          {onCiteSelection && (
            <button
              type="button"
              className="ds-mini-btn ds-mini-btn-accent"
              onClick={onCiteSelection}
            >
              <MessageSquareQuote size={13} aria-hidden="true" />
              <span>引用此元素到对话</span>
            </button>
          )}
          {!readOnly && (
            <button
              type="button"
              className="ds-mini-btn ds-mini-btn-danger"
              onClick={onDeleteSelection}
            >
              <Trash2 size={13} aria-hidden="true" />
              <span>删除选中</span>
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}
