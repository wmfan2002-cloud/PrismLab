import { CornerDownLeft, Crosshair, Trash2, X } from 'lucide-react';
import type { BrowserDesignIntent, BrowserPickedReference } from './types';

export const DESIGN_QUICK_INTENTS: readonly BrowserDesignIntent[] = [
  { id: 'style', label: '调整样式', instruction: '调整样式：优化视觉外观与层级' },
  { id: 'layout', label: '对齐与间距', instruction: '对齐与间距：修正元素对齐与留白' },
  { id: 'interaction', label: '修复交互', instruction: '修复交互：排查点击与状态反馈异常' },
  { id: 'a11y', label: '无障碍检查', instruction: '无障碍检查：核查对比度、焦点与可访问性' },
];

export function hasDesignIntentInNote(note: string, intent: BrowserDesignIntent): boolean {
  return note.includes(intent.instruction);
}

export function toggleDesignIntentInNote(note: string, intent: BrowserDesignIntent): string {
  const trimmed = note.trim();
  if (hasDesignIntentInNote(trimmed, intent)) {
    const idx = trimmed.indexOf(intent.instruction);
    const before = trimmed.slice(0, idx).replace(/[；;]\s*$/, '').trimEnd();
    const after = trimmed
      .slice(idx + intent.instruction.length)
      .replace(/^\s*[；;]\s*/, '')
      .trimStart();
    if (before && after) return `${before}；${after}`;
    return before || after;
  }
  if (!trimmed) return intent.instruction;
  const cleanBase = trimmed.replace(/[；;]\s*$/, '');
  return `${cleanBase}；${intent.instruction}`;
}

export type BrowserReferenceTrayProps = {
  references: BrowserPickedReference[];
  highlightedId: string | null;
  onHighlight: (id: string | null) => void;
  onUpdateNote: (id: string, note: string) => void;
  onRemove: (id: string) => void;
  onClear: () => void;
  onCiteAll: (text: string, attachmentPaths: string[]) => void;
  onCiteOne?: (id: string, text: string, attachmentPaths: string[]) => void;
};

function excerpt(raw: string, maxLen: number): string {
  const compact = raw.replace(/\s+/g, ' ').trim();
  if (compact.length <= maxLen) return compact;
  return `${compact.slice(0, maxLen - 1)}…`;
}

export function formatPickedReferencesMarkdown(references: BrowserPickedReference[]): {
  text: string;
  attachmentPaths: string[];
} {
  const attachmentPaths: string[] = [];
  const lines: string[] = [];

  if (references.length === 1) {
    lines.push('以下是我在内置浏览器中框选的页面元素：');
  } else {
    lines.push(`以下是我在内置浏览器中框选的 ${references.length} 个页面元素：`);
  }

  references.forEach((ref, index) => {
    const { result } = ref;
    if (result.screenshot_path && !attachmentPaths.includes(result.screenshot_path)) {
      attachmentPaths.push(result.screenshot_path);
    }
    lines.push('');
    lines.push(
      `${index + 1}. \`<${result.tag.toLowerCase()}>\` · \`${result.selector}\``,
    );
    if (ref.page_url) {
      lines.push(`   - 页面：${ref.page_title ? `${ref.page_title} (${ref.page_url})` : ref.page_url}`);
    }
    const textSnippet = excerpt(result.text, 160);
    if (textSnippet) {
      lines.push(`   - 文本：「${textSnippet}」`);
    }
    const rect = result.rect;
    lines.push(
      `   - 位置：(${Math.round(rect.x)}, ${Math.round(rect.y)}) ${Math.round(rect.width)}×${Math.round(rect.height)}`,
    );
    if (result.outer_html_excerpt) {
      const htmlSnippet = excerpt(result.outer_html_excerpt, 200);
      if (htmlSnippet) {
        lines.push(`   - HTML：\`${htmlSnippet.replace(/`/g, "'")}\``);
      }
    }
    if (ref.note.trim()) {
      lines.push(`   - 说明：${ref.note.trim()}`);
    }
  });

  return { text: lines.join('\n'), attachmentPaths };
}

export function BrowserReferenceTray({
  references,
  highlightedId,
  onHighlight,
  onUpdateNote,
  onRemove,
  onClear,
  onCiteAll,
  onCiteOne,
}: BrowserReferenceTrayProps) {
  if (references.length === 0) return null;

  const handleInsertAll = () => {
    const { text, attachmentPaths } = formatPickedReferencesMarkdown(references);
    onCiteAll(text, attachmentPaths);
  };

  const handleInsertSingle = (ref: BrowserPickedReference) => {
    const { text, attachmentPaths } = formatPickedReferencesMarkdown([ref]);
    if (onCiteOne) {
      onCiteOne(ref.id, text, attachmentPaths);
    } else {
      onCiteAll(text, attachmentPaths);
    }
  };

  return (
    <section className="bp-ref-tray" aria-label="已框选的元素">
      <div className="bp-ref-header">
        <div className="bp-ref-heading">
          <Crosshair size={12} aria-hidden="true" />
          <span>已框选 {references.length} 个元素</span>
        </div>
        <div className="bp-ref-header-actions">
          <button
            type="button"
            className="bp-tray-btn-quiet"
            onClick={onClear}
          >
            <Trash2 size={12} aria-hidden="true" />
            <span>清空</span>
          </button>
          <button
            type="button"
            className="bp-tray-btn-primary"
            onClick={handleInsertAll}
          >
            <CornerDownLeft size={12} aria-hidden="true" />
            <span>全部发到对话</span>
          </button>
        </div>
      </div>

      <div className="bp-ref-list">
        {references.map(ref => {
          const isHighlighted = ref.id === highlightedId;
          const textSnippet = excerpt(ref.result.text, 110);
          const rect = ref.result.rect;
          const rectMeta = `${Math.round(rect.width)}×${Math.round(rect.height)} @ ${Math.round(rect.x)},${Math.round(rect.y)}`;
          return (
            <div
              key={ref.id}
              className="bp-ref-card"
              data-highlighted={isHighlighted ? 'true' : undefined}
              onMouseEnter={() => onHighlight(ref.id)}
              onMouseLeave={() => onHighlight(null)}
            >
              {ref.crop_data_url ? (
                <div className="bp-ref-thumb-wrap">
                  <img
                    className="bp-ref-thumb"
                    src={ref.crop_data_url}
                    alt={`元素 ${ref.result.selector} 缩略图`}
                  />
                </div>
              ) : null}

              <div className="bp-ref-body">
                <div className="bp-ref-top">
                  <span className="bp-ref-tag">&lt;{ref.result.tag.toLowerCase()}&gt;</span>
                  <code className="bp-ref-selector" title={ref.result.selector}>
                    {ref.result.selector}
                  </code>
                  <span className="bp-ref-rect-badge">{rectMeta}</span>
                  <button
                    type="button"
                    className="bp-ref-cite-one"
                    aria-label={`${ref.result.selector} 发到对话`}
                    title="发到对话"
                    onClick={() => handleInsertSingle(ref)}
                  >
                    <CornerDownLeft size={16} aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    className="bp-ref-remove"
                    aria-label={`移除元素 ${ref.result.selector}`}
                    title="移除"
                    onClick={() => onRemove(ref.id)}
                  >
                    <X size={16} aria-hidden="true" />
                  </button>
                </div>

                {textSnippet ? (
                  <p className="bp-ref-snippet" title={ref.result.text}>
                    {textSnippet}
                  </p>
                ) : null}

                <div className="bp-ref-intents" role="group" aria-label={`元素 ${ref.result.selector} 的设计意图`}>
                  {DESIGN_QUICK_INTENTS.map(intent => {
                    const active = hasDesignIntentInNote(ref.note, intent);
                    return (
                      <button
                        key={intent.id}
                        type="button"
                        className="bp-ref-intent-chip"
                        data-active={active ? 'true' : undefined}
                        aria-pressed={active}
                        onClick={() => onUpdateNote(ref.id, toggleDesignIntentInNote(ref.note, intent))}
                      >
                        {intent.label}
                      </button>
                    );
                  })}
                </div>

                <input
                  type="text"
                  className="bp-ref-note"
                  aria-label={`元素 ${ref.result.selector} 的补充说明`}
                  placeholder="补充说明（可选）"
                  value={ref.note}
                  onFocus={() => onHighlight(ref.id)}
                  onChange={event => onUpdateNote(ref.id, event.target.value)}
                />
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}
