import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { IconButton } from '../ui';

const CARD_WIDTH = 236;
const GAP = 12;
type GridColumns = 1 | 2 | 3 | 4;

function resolveCardMetrics(element: HTMLElement): { cardWidth: number; cardHeight: number; gap: number } {
  const styles = getComputedStyle(element);
  const rawWidth = parseFloat(styles.getPropertyValue('--resource-card-min-width'));
  const rawHeight = parseFloat(styles.getPropertyValue('--resource-card-height'));
  const rawGap = parseFloat(styles.getPropertyValue('--resource-grid-gap'));
  // Fall back to legacy 236x188 when no stylesheet is loaded (e.g. unit test JSDOM).
  return {
    cardWidth: Number.isFinite(rawWidth) && rawWidth > 0 ? rawWidth : CARD_WIDTH,
    cardHeight: Number.isFinite(rawHeight) && rawHeight > 0 ? rawHeight : 188,
    gap: Number.isFinite(rawGap) && rawGap >= 0 ? rawGap : GAP,
  };
}

/** One page fills complete rows in the space actually available to this view. */
export default function ResourceGrid<T>({ items, getId, renderItem, scopeKey, offset, onOffsetChange, ready, label, empty, reveal }: {
  items: T[]; getId: (item: T) => string; renderItem: (item: T) => ReactNode; scopeKey: string;
  offset: number; onOffsetChange: (offset: number) => void; ready: boolean;
  label: string; empty: ReactNode; reveal?: { id: string; request: number };
}) {
  const viewport = useRef<HTMLDivElement>(null); const frame = useRef<HTMLDivElement>(null);
  const [layout, setLayout] = useState<{ columns: GridColumns; rows: number }>({ columns: 1, rows: 1 });
  const [focusId, setFocusId] = useState<string | null>(null);
  const revealed = useRef<string | null>(null);
  const capacity = layout.columns * layout.rows;
  const pages = Math.max(1, Math.ceil(items.length / capacity));
  const page = Math.min(pages - 1, Math.floor(offset / capacity));
  const start = page * capacity; const visible = items.slice(start, start + capacity);
  useLayoutEffect(() => {
    const element = viewport.current; if (!element) return;
    const measure = () => {
      const padding = getComputedStyle(element);
      const { cardWidth, cardHeight, gap } = resolveCardMetrics(frame.current ?? element);
      const width = element.clientWidth - (parseFloat(padding.paddingLeft) || 0) - (parseFloat(padding.paddingRight) || 0);
      const height = element.clientHeight - (parseFloat(padding.paddingTop) || 0) - (parseFloat(padding.paddingBottom) || 0);
      const columns = Math.max(1, Math.min(4, Math.floor((width + gap) / (cardWidth + gap)))) as GridColumns;
      const rows = Math.max(1, Math.floor((height + gap) / (cardHeight + gap)));
      setLayout(current => current.columns === columns && current.rows === rows ? current : { columns, rows });
    };
    measure(); const observer = new ResizeObserver(measure); observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    // The empty list shown during a fresh read must not erase the remembered page.
    if (ready && offset >= pages * capacity) onOffsetChange(start);
  }, [ready, offset, pages, capacity, start, onOffsetChange]);
  useEffect(() => { viewport.current?.scrollTo({ top: 0 }); }, [scopeKey, start]);
  useEffect(() => {
    if (!reveal) return;
    const request = `${scopeKey}/${reveal.id}/${reveal.request}`; if (revealed.current === request) return;
    const index = items.findIndex(item => getId(item) === reveal.id);
    if (index >= 0) { revealed.current = request; onOffsetChange(index); setFocusId(reveal.id); }
  }, [reveal?.id, reveal?.request, items, scopeKey]);
  useEffect(() => {
    if (!focusId) return;
    const card = [...frame.current?.querySelectorAll<HTMLElement>('[data-resource-id]') ?? []].find(element => element.dataset.resourceId === focusId);
    const target = card?.querySelector<HTMLElement>('button.resource-card-open, button, h3');
    if (target) { target.focus(); target.scrollIntoView({ block: 'nearest' }); setFocusId(null); }
  }, [focusId, start, visible]);
  function go(next: number) { onOffsetChange(Math.max(0, Math.min(pages - 1, next)) * capacity); }
  return <div className="resource-paged" ref={frame} data-columns={layout.columns}>
    <div className="resource-grid-viewport" ref={viewport}>{items.length ? <ul className="resource-card-grid" data-columns={layout.columns} aria-label={label}>{visible.map(item => <li key={getId(item)} data-resource-id={getId(item)}>{renderItem(item)}</li>)}</ul> : empty}</div>
    {items.length > 0 && <nav className="resource-pagination" aria-label={`${label}分页`}><span role="status">{start + 1}–{Math.min(start + capacity, items.length)} / {items.length}</span><div className="resource-page-controls"><IconButton size="sm" label="上一页" icon={<ChevronLeft size={16}/>} disabled={page === 0} onClick={() => go(page - 1)}/><label><span className="sr-only">资源页码</span><select value={page + 1} onChange={event => go(Number(event.target.value) - 1)}>{Array.from({ length: pages }, (_, index) => <option key={index} value={index + 1}>{index + 1} / {pages}</option>)}</select></label><IconButton size="sm" label="下一页" disabled={page + 1 >= pages} onClick={() => go(page + 1)} icon={<ChevronRight size={16}/>} /></div></nav>}
  </div>;
}
