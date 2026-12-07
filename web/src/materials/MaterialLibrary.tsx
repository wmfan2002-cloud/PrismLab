import { useRef, useState, type RefObject } from 'react';
import { BookOpen, Files, Library, Link, NotebookPen, RefreshCw, Search, X } from 'lucide-react';
import { Button, EmptyState, Field, IconButton, InlineLoading } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import MaterialRow from './MaterialRow';
import { EMPTY_MATERIAL_FILTERS, hasMaterialFilters, matchesMaterialFilters, type MaterialFilters } from './materialBrowsing';
import { materialCategoryLabel, materialRef } from './presentation';
import type { MaterialContent, MaterialPage, MaterialRef } from './types';

const TYPES = [
  { value: '', label: '全部资料', Icon: Library },
  { value: 'markdown', label: '记录', Icon: NotebookPen },
  { value: 'workspace_file', label: '文件', Icon: Files },
  { value: 'external_link', label: '链接', Icon: Link },
] as const;

/** The index stays separate from the exact saved version being read. Filters never navigate the reader. */
export default function MaterialLibrary({ page, loaded, loading, loadingMore, error, connected, locked, conversationScoped, selected, libraryRef, onOpen, onCreate, onRefresh, onLoadMore, onRetry = onRefresh, browsing }: {
  page: MaterialPage; loaded: boolean; loading: boolean; loadingMore: boolean; error: string; connected: boolean; locked: boolean; conversationScoped: boolean;
  selected: MaterialRef | null; libraryRef: RefObject<HTMLElement | null>; onOpen: (value: MaterialRef) => void; onCreate: (kind: MaterialContent['kind']) => void;
  onRefresh: () => void; onLoadMore: () => void; onRetry?: () => void;
  browsing?: { filters: MaterialFilters; onChange: (filters: MaterialFilters) => void };
}) {
  const [localFilters, setLocalFilters] = useState(EMPTY_MATERIAL_FILTERS); const searchInput = useRef<HTMLInputElement>(null);
  const filters = browsing?.filters ?? localFilters; const setFilters = browsing?.onChange ?? setLocalFilters;
  const { search, kind, category } = filters; const filtering = hasMaterialFilters(filters);
  const filtered = page.items.filter(item => matchesMaterialFilters(item, filters));
  const categories = [...new Set([...page.items.map(item => item.category), ...(category ? [category] : [])])].sort((a, b) => a.localeCompare(b));
  const partial = page.next_after !== null || page.items.length !== page.total;
  const finding = filtering && connected && !error && (loading || loadingMore);
  const incomplete = partial || !loaded || !!error || loading;
  const gap = loaded && page.next_after === null && page.items.length !== page.total;
  function clear() { setFilters(EMPTY_MATERIAL_FILTERS); searchInput.current?.focus(); }

  return <aside ref={libraryRef} className="materials-library" aria-label={conversationScoped ? '本对话资料列表' : '项目资料列表'}>
    <div className="materials-filters">
      <div className="material-library-search-row"><Field className="material-library-search" label={<span className="sr-only">搜索资料</span>}><span className="material-search-control"><Search size={14}/><input ref={searchInput} value={search} onChange={event => setFilters({ ...filters, search: event.target.value })} placeholder="标题、类别或标签"/></span></Field>{search && <IconButton className="material-search-clear" label="清空资料搜索" size="sm" icon={<X size={14}/>} onClick={() => { setFilters({ ...filters, search: '' }); searchInput.current?.focus(); }}/>}</div>
      <div className="segmented material-type-navigation" role="group" aria-label="按资料类型筛选">{TYPES.map(({ value, label, Icon }) => <button key={value} type="button" aria-pressed={kind === value} onClick={() => setFilters({ ...filters, kind: value })}><Icon size={16}/><span>{label}</span><strong>{page.items.filter(item => !value || item.kind === value).length}</strong></button>)}</div>
      <Field className="material-category-filter" label={<span>按类别筛选</span>}><select value={category} onChange={event => setFilters({ ...filters, category: event.target.value })}><option value="">全部类别</option>{categories.map(item => <option key={item} value={item}>{materialCategoryLabel(item)}</option>)}</select></Field>
    </div>
    {error && <ErrorNotice tone="error" role="alert" summary="资料列表读取失败，请重试。" detail={error}><Button size="sm" onClick={onRetry} disabled={!connected || loading || loadingMore}>{filtering ? '继续查找' : '重新读取资料'}</Button></ErrorNotice>}
    {(filtering || page.items.length > 0) && <div className="material-index-heading"><span role={filtering ? 'status' : undefined}>{filtering ? `${incomplete ? '暂找到' : '找到'} ${filtered.length} 份${finding ? ' · 查找中…' : ''}` : '最近更新'}</span>{filtering && filtered.length > 0 && <button type="button" className="text-button" onClick={clear}>清除筛选</button>}</div>}
    {gap && !error && !loading && !loadingMore && <div className="material-index-recovery" role="status"><span>{page.items.length < page.total ? '资料有更新，可刷新列表补齐' : '资料数量有变化，请刷新核对'}</span><Button size="sm" variant="quiet" onClick={onRefresh} disabled={!connected}>刷新补齐</Button></div>}
    <div className="materials-list-region">{!page.items.length && loading ? <InlineLoading>{conversationScoped ? '正在读取本对话资料…' : '正在读取项目资料…'}</InlineLoading>
      : filtering && !filtered.length && (loaded || !!error) ? <EmptyState compact title={incomplete ? '已载入资料中没有匹配项' : '没有匹配的资料'} action={<Button size="sm" onClick={clear}>清除筛选</Button>}>{finding ? '正在继续查找后续资料。' : incomplete ? '可以清除筛选，先查看已载入的资料。' : '试试其他标题、类别或标签。'}</EmptyState>
        : !page.items.length ? !error && loaded && <EmptyState compact icon={<BookOpen size={30}/>} title={partial ? '尚未载入资料' : conversationScoped ? '本对话还没有资料与成果' : '项目还没有资料与成果'} action={!partial && <Button size="sm" onClick={() => onCreate('markdown')} disabled={!connected || locked}>新建第一份记录</Button>}>{partial ? '继续加载即可查看。' : '先记下目标与计划，或登记已有的报告、数据和图表。'}</EmptyState>
          : <ul className="materials-list">{filtered.map(item => <li key={item.material_id}><MaterialRow value={item} selected={selected?.material_id === item.material_id && selected.version === item.version} disabled={locked} onClick={() => onOpen(materialRef(item))}/>{selected?.material_id === item.material_id && selected.version !== item.version && <p className="material-index-version">正在阅读 v{selected.version} · 列表为 v{item.version}</p>}</li>)}</ul>}
      {page.next_after && !error && <div className="materials-load-more"><Button size="sm" className="full-width" onClick={onLoadMore} disabled={!connected || loading || loadingMore} busy={loadingMore}>{filtering ? '继续查找' : '加载更多资料'}</Button></div>}
    </div>
    <footer className="materials-library-footer"><span>{!loaded ? '尚未读取资料' : partial ? `已载入 ${page.items.length} / ${page.total}` : `${page.items.length} 份资料`}</span><IconButton label="刷新" title="刷新资料列表" icon={<RefreshCw size={16}/>} onClick={onRefresh} busy={loading} disabled={!connected || loading || loadingMore}/></footer>
  </aside>;
}
