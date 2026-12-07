import { useMemo, useState } from 'react';
import { Send, Trash2 } from 'lucide-react';
import type {
  BrowserActionLedgerEntry,
  BrowserActionLedgerPhaseFilter,
  BrowserAgentActionPhase,
  BrowserRect,
} from './types';

export type BrowserActionLedgerProps = {
  entries: BrowserActionLedgerEntry[];
  pageUrl?: string;
  onClear?: () => void;
  onSendToChat?: (markdown: string) => void;
  onHoverRect?: (rect: BrowserRect | null) => void;
};

const PHASE_FILTERS: readonly { id: BrowserActionLedgerPhaseFilter; label: string }[] = [
  { id: 'all', label: '全部' },
  { id: 'running', label: '进行中' },
  { id: 'done', label: '已完成' },
  { id: 'error', label: '失败' },
];

function formatLedgerTime(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return '--:--:--';
  const date = new Date(timestampMs);
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  const ss = String(date.getSeconds()).padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}

function phaseLabel(phase: BrowserAgentActionPhase): string {
  if (phase === 'running') return '进行中';
  if (phase === 'error') return '失败';
  return '已完成';
}

function formatActionRect(rect: BrowserRect | null | undefined): string | null {
  if (!rect) return null;
  if (
    !Number.isFinite(rect.x) ||
    !Number.isFinite(rect.y) ||
    !Number.isFinite(rect.width) ||
    !Number.isFinite(rect.height)
  ) {
    return null;
  }
  return `(${Math.round(rect.x)}, ${Math.round(rect.y)}) ${Math.round(rect.width)}×${Math.round(rect.height)}`;
}

/** Formats observed factual browser agent actions as clean Markdown for chat reporting. */
export function formatActionLedgerMarkdown(
  pageUrl: string,
  entries: BrowserActionLedgerEntry[],
): string {
  const trimmedUrl = pageUrl.trim();
  const lines: string[] = ['### 内置浏览器操作轨迹'];
  if (trimmedUrl) {
    lines.push(`- 页面：${trimmedUrl}`);
  }
  lines.push(`- 记录数：${entries.length}`);

  if (entries.length === 0) {
    lines.push('');
    lines.push('暂无浏览器操作记录。');
    return lines.join('\n');
  }

  lines.push('');
  for (const entry of entries) {
    const time = formatLedgerTime(entry.timestamp_ms);
    const status = phaseLabel(entry.phase);
    const rectText = formatActionRect(entry.rect);
    const parts = [
      `- [${time}]`,
      `[${status}]`,
      entry.actor_label,
      `\`${entry.tool}\``,
    ];
    const summary = entry.summary.trim();
    if (summary) {
      parts.push(`— ${summary}`);
    }
    if (rectText) {
      parts.push(`\`${rectText}\``);
    }
    lines.push(parts.join(' '));
  }

  return lines.join('\n');
}

export function BrowserActionLedger({
  entries,
  pageUrl = '',
  onClear,
  onSendToChat,
  onHoverRect,
}: BrowserActionLedgerProps) {
  const [phaseFilter, setPhaseFilter] = useState<BrowserActionLedgerPhaseFilter>('all');
  const [actorFilter, setActorFilter] = useState<string>('all');

  const actors = useMemo(() => {
    const seen = new Set<string>();
    const list: string[] = [];
    for (const entry of entries) {
      const label = entry.actor_label.trim();
      if (label && !seen.has(label)) {
        seen.add(label);
        list.push(label);
      }
    }
    return list;
  }, [entries]);

  const effectiveActorFilter = actorFilter !== 'all' && actors.includes(actorFilter) ? actorFilter : 'all';

  const filteredEntries = useMemo(() => {
    return entries.filter(entry => {
      if (phaseFilter !== 'all' && entry.phase !== phaseFilter) return false;
      if (effectiveActorFilter !== 'all' && entry.actor_label.trim() !== effectiveActorFilter) return false;
      return true;
    });
  }, [entries, phaseFilter, effectiveActorFilter]);

  return (
    <div className="bp-ledger" aria-label="浏览器操作轨迹">
      <div className="bp-ledger-toolbar">
        <div className="bp-ledger-filter-groups">
          <div className="bp-diag-filters" role="group" aria-label="操作状态筛选">
            {PHASE_FILTERS.map(option => (
              <button
                key={option.id}
                type="button"
                className="bp-filter-pill"
                data-active={phaseFilter === option.id ? 'true' : undefined}
                aria-pressed={phaseFilter === option.id}
                onClick={() => setPhaseFilter(option.id)}
              >
                {option.label}
              </button>
            ))}
          </div>

          {actors.length > 1 ? (
            <div className="bp-ledger-actor-filters" role="group" aria-label="Agent 筛选">
              <button
                type="button"
                className="bp-filter-pill bp-ledger-actor-pill"
                data-active={effectiveActorFilter === 'all' ? 'true' : undefined}
                aria-pressed={effectiveActorFilter === 'all'}
                onClick={() => setActorFilter('all')}
              >
                全部 Agent
              </button>
              {actors.map(actor => (
                <button
                  key={actor}
                  type="button"
                  className="bp-filter-pill bp-ledger-actor-pill"
                  data-active={effectiveActorFilter === actor ? 'true' : undefined}
                  aria-pressed={effectiveActorFilter === actor}
                  onClick={() => setActorFilter(actor)}
                >
                  {actor}
                </button>
              ))}
            </div>
          ) : null}
        </div>

        <div className="bp-ledger-actions">
          {onSendToChat ? (
            <button
              type="button"
              className="bp-ledger-send-btn"
              disabled={filteredEntries.length === 0}
              onClick={() => onSendToChat(formatActionLedgerMarkdown(pageUrl, filteredEntries))}
            >
              <Send size={12} aria-hidden="true" />
              <span>轨迹发到对话</span>
            </button>
          ) : null}

          {onClear ? (
            <button
              type="button"
              className="bp-ledger-clear-btn"
              disabled={entries.length === 0}
              onClick={onClear}
            >
              <Trash2 size={12} aria-hidden="true" />
              <span>清空记录</span>
            </button>
          ) : null}
        </div>
      </div>

      <div className="bp-ledger-scroll">
        {entries.length === 0 ? (
          <div className="bp-diag-empty">还没有操作记录</div>
        ) : filteredEntries.length === 0 ? (
          <div className="bp-diag-empty">没有符合筛选的记录</div>
        ) : (
          <ul className="bp-ledger-list" aria-label="浏览器操作轨迹列表">
            {filteredEntries.map(entry => {
              const rectText = formatActionRect(entry.rect);
              const targetRect = entry.rect ?? null;
              return (
                <li
                  key={entry.id}
                  className="bp-ledger-row"
                  data-phase={entry.phase}
                  data-has-rect={targetRect ? 'true' : undefined}
                  onMouseEnter={() => {
                    if (targetRect && onHoverRect) onHoverRect(targetRect);
                  }}
                  onMouseLeave={() => {
                    if (targetRect && onHoverRect) onHoverRect(null);
                  }}
                >
                  <span className="bp-ledger-time">{formatLedgerTime(entry.timestamp_ms)}</span>
                  <span className="bp-ledger-phase" data-phase={entry.phase}>
                    <span className="bp-ledger-phase-dot" aria-hidden="true" />
                    <span>{phaseLabel(entry.phase)}</span>
                  </span>
                  <span className="bp-ledger-actor" title={entry.actor_label}>
                    {entry.actor_label}
                  </span>
                  <code className="bp-ledger-tool" title={entry.tool}>
                    {entry.tool}
                  </code>
                  <span className="bp-ledger-summary" title={entry.summary}>
                    {entry.summary || '—'}
                  </span>
                  {rectText ? (
                    <span className="bp-ledger-rect">{rectText}</span>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
