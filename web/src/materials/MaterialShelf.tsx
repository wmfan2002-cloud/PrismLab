import { useEffect, useId, useRef, useState } from 'react';
import { BookOpen, Library, Plus, RefreshCw, Search, X } from 'lucide-react';
import { ApiClient, type ApiError } from '../api';
import { Button, EmptyState, IconButton, InlineLoading, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import MaterialRow from './MaterialRow';
import { matchesMaterialSearch } from './materialBrowsing';
import { materialRef } from './presentation';
import { useMaterialCollection } from './useMaterialCollection';
import type { MaterialRef } from './types';

/** A current-conversation shelf. Selecting a row pins its displayed version, never an implicit latest version. */
export default function MaterialShelf({ api, projectId, connected, active, selected, onOpen, onManage, onShared, onFailure, embedded = false }: {
  api: ApiClient; projectId: string; connected: boolean; active: boolean; selected?: MaterialRef;
  onOpen: (target: MaterialRef) => void; onManage: () => void; onShared?: () => void; onFailure: (error: ApiError) => void;
  embedded?: boolean;
}) {
  const [query, setQuery] = useState(''); const searchInput = useRef<HTMLInputElement>(null); const searchId = useId();
  const filtering = !!query.trim();
  const { page, loaded, loading, loadingMore, error, refresh: reload, loadMore, retry } = useMaterialCollection({ api, projectId, connected, active, searching: filtering, onFailure });
  useEffect(() => { setQuery(''); }, [api, projectId]);
  const partial = page.next_after !== null || page.items.length !== page.total;
  const incomplete = partial || !loaded || !!error || loading;
  const finding = filtering && active && connected && !error && (loading || loadingMore);
  const items = page.items.filter(item => matchesMaterialSearch(item, query));
  const gap = loaded && page.next_after === null && page.items.length !== page.total;
  function clear() { setQuery(''); searchInput.current?.focus(); }
  const refresh = <IconButton label="刷新成果列表" icon={<RefreshCw size={16}/>} disabled={!connected || !active || loading || loadingMore} busy={loading} onClick={reload}/>;
  return <section className="material-shelf" aria-label="聊天旁的资料与成果">
    {!embedded && <div className="side-section-heading"><div><span className="eyebrow">本对话</span><h3>资料与成果</h3></div>{refresh}</div>}
    <div className="shelf-search"><Search size={14}/><label htmlFor={searchId} className="sr-only">搜索成果</label><input ref={searchInput} id={searchId} type="search" value={query} onChange={event => setQuery(event.target.value)} placeholder="搜索标题、类别或标签"/>{query && <IconButton className="shelf-search-clear" label="清空成果搜索" size="sm" icon={<X size={14}/>} onClick={clear}/>}</div>
    <div className="shelf-actions"><Button size="sm" icon={<Plus size={14}/>} onClick={onManage} disabled={!connected}>管理资料</Button>{onShared && <Button size="sm" variant="quiet" icon={<Library size={14}/>} onClick={onShared} disabled={!connected}>共享成果</Button>}{embedded && refresh}</div>
    {!connected && <Notice compact tone="warning">连接中断，已载入的成果保留。</Notice>}
    {error && <ErrorNotice compact tone="error" role="alert" summary="成果列表读取失败，请重试。" detail={error}><Button size="sm" onClick={retry} disabled={!connected || !active || loading || loadingMore}>{filtering ? '继续查找' : '重新读取成果'}</Button></ErrorNotice>}
    {filtering && <p className="material-shelf-results" role="status">{incomplete ? '暂找到' : '找到'} {items.length} 份{finding && ' · 查找中…'}</p>}
    {gap && !error && !loading && !loadingMore && <div className="material-index-recovery" role="status"><span>{page.items.length < page.total ? '资料有更新，可刷新列表补齐' : '资料数量有变化，请刷新核对'}</span><Button size="sm" variant="quiet" onClick={reload} disabled={!connected || !active}>刷新补齐</Button></div>}
    {!page.items.length && loading && <InlineLoading>正在读取成果…</InlineLoading>}
    {items.length > 0 && <ul className="shelf-list">{items.map(item => <li key={item.material_id}><MaterialRow value={item} selected={selected?.material_id === item.material_id && selected.version === item.version} onClick={() => onOpen(materialRef(item))}/>{selected?.material_id === item.material_id && selected.version !== item.version && <p className="material-index-version">已固定 v{selected.version} · 列表为 v{item.version}</p>}</li>)}</ul>}
    {!items.length && !loading && (loaded || filtering && !!error) && (filtering || !error) && <EmptyState compact icon={<BookOpen size={28}/>} title={filtering ? incomplete ? '已载入成果中没有匹配项' : '没有匹配的成果' : partial ? '尚未载入成果' : '还没有资料'} action={filtering && <Button size="sm" onClick={clear}>清空搜索</Button>}>{finding ? '正在继续查找后续资料。' : filtering ? incomplete ? '可以清空搜索，先查看已载入的成果。' : '试试其他标题、类别或标签。' : partial ? '继续加载即可查看。' : '从“管理资料”添加记录、文件或链接。'}</EmptyState>}
    {loaded && <footer className="shelf-footer material-shelf-pagination"><span>{partial ? `已载入 ${page.items.length} / ${page.total} 份` : `${page.items.length} 份资料`}</span>{page.next_after && !error && <Button size="sm" onClick={loadMore} disabled={!connected || !active || loading || loadingMore} busy={loadingMore}>{filtering ? '继续查找' : '加载更多资料'}</Button>}</footer>}
  </section>;
}
