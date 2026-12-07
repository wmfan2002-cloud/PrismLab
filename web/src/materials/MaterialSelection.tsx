import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Eye, X } from 'lucide-react';
import { ApiClient, ApiError, asApiError } from '../api';
import { Button, EmptyState, Field, IconButton, TextButton } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useLatest } from '../chat/useCommand';
import { KIND_LABEL, materialCategoryLabel, materialSourceSummary } from './presentation';
import MaterialVersionPreview from './MaterialVersionPreview';
import type { MaterialRef, MaterialView } from './types';

export type MaterialOption = Pick<MaterialView, 'material_id' | 'version' | 'latest_version' | 'title' | 'category' | 'kind'> & Partial<Pick<MaterialView, 'tags' | 'change_note' | 'shared_source'>>;
type History = { items: MaterialView[]; after: string | null; error?: string; failedPage?: boolean };

/** Selects concrete saved versions; refreshing the library never upgrades an existing selection. */
export default function MaterialSelection({ api, projectId, items, selected, onChange, connected, disabled = false, onFailure, hasMore = false, loadingMore = false, onLoadMore }: {
  api: ApiClient; projectId: string; items: MaterialOption[]; selected: MaterialRef[];
  onChange: (value: MaterialRef[]) => void; connected: boolean; disabled?: boolean; onFailure: (error: ApiError) => void;
  hasMore?: boolean; loadingMore?: boolean; onLoadMore?: () => void;
}) {
  const scope = JSON.stringify([projectId, api.conversationId ?? 'default']);
  const [search, setSearch] = useState(''); const [onlySelected, setOnlySelected] = useState(false); const searchInput = useRef<HTMLInputElement>(null);
  const [loaded, setLoaded] = useState<{ scope: string; history: Record<string, History> }>({ scope, history: {} });
  const history = loaded.scope === scope ? loaded.history : {}; const historyRef = useLatest(history);
  const [loading, setLoading] = useState<string[]>([]); const [loadingPage, setLoadingPage] = useState<string | null>(null); const [retry, setRetry] = useState(0);
  const cache = useRef<Record<string, string>>({}); const cacheScope = useRef(scope); const generation = useRef(0); const failure = useLatest(onFailure);
  const [preview, setPreview] = useState<MaterialRef | null>(null); const previewOpener = useRef<HTMLElement | null>(null); const returning = useRef(false);
  const keys = useMemo(() => JSON.stringify(selected.map(ref => [ref.material_id, ref.version, items.find(item => item.material_id === ref.material_id)?.latest_version ?? ref.version])), [selected, items]);
  const itemsRef = useLatest(items);
  useLayoutEffect(() => { if (!preview && returning.current) { returning.current = false; previewOpener.current?.focus(); } }, [preview]);
  useEffect(() => { setPreview(null); setSearch(''); setOnlySelected(false); }, [scope]);
  useEffect(() => {
    const currentGeneration = ++generation.current; setLoadingPage(null);
    if (cacheScope.current !== scope) { cache.current = {}; cacheScope.current = scope; setLoaded({ scope, history: {} }); }
    if (!connected) { setLoading([]); return; }
    const entries = JSON.parse(keys) as [string, string, string][];
    const needed = entries.filter(([id, version, latest]) => cache.current[id] !== latest || !(historyRef.current[id]?.items.some(item => item.version === version) || itemsRef.current.some(item => item.material_id === id && item.version === version)));
    setLoading(needed.map(([id]) => id));
    for (const [id, version, latest] of needed) {
      void (async () => {
        const page = await api.materialVersions(projectId, id);
        if (generation.current !== currentGeneration) return;
        let values = page.items;
        if (!values.some(item => item.version === version) && !itemsRef.current.some(item => item.material_id === id && item.version === version)) {
          const exact = await api.material(projectId, id, version);
          if (exact.material_id !== id || exact.version !== version) throw new ApiError('material_version_mismatch', '返回的资料与所选版本不一致，请重新读取。');
          values = [...values, exact];
        }
        if (generation.current !== currentGeneration) return;
        cache.current[id] = latest;
        setLoaded(current => ({ scope, history: { ...(current.scope === scope ? current.history : {}), [id]: { items: values, after: page.next_after } } }));
      })().catch(error => {
        if (generation.current !== currentGeneration) return;
        const next = asApiError(error); failure.current(next);
        setLoaded(current => ({ scope, history: { ...(current.scope === scope ? current.history : {}), [id]: { ...(current.scope === scope && current.history[id] || { items: [], after: null }), error: next.message, failedPage: false } } }));
      }).finally(() => { if (generation.current === currentGeneration) setLoading(current => current.filter(item => item !== id)); });
    }
    return () => { generation.current++; };
  }, [api, projectId, scope, keys, connected, retry, failure, historyRef, itemsRef]);
  async function moreVersions(id: string) {
    const after = history[id]?.after;
    if (!connected || disabled || loadingPage || loading.includes(id) || !after) return;
    const currentGeneration = generation.current; setLoadingPage(id);
    try {
      const page = await api.materialVersions(projectId, id, after);
      if (generation.current !== currentGeneration) return;
      setLoaded(current => { const previous = current.history[id]; const versions = [...previous.items, ...page.items.filter(item => !previous.items.some(old => old.version === item.version))]; return { scope, history: { ...current.history, [id]: { items: versions, after: page.next_after } } }; });
    } catch (error) { if (generation.current === currentGeneration) { const next = asApiError(error); failure.current(next); setLoaded(current => ({ ...current, history: { ...current.history, [id]: { ...current.history[id], error: next.message, failedPage: true } } })); } }
    finally { if (generation.current === currentGeneration) setLoadingPage(null); }
  }
  const ids = [...new Set([...selected.map(ref => ref.material_id), ...items.map(item => item.material_id)])];
  const entries = ids.map(id => {
    const ref = selected.find(item => item.material_id === id); const latest = items.find(item => item.material_id === id); const versions = history[id]?.items ?? [];
    const value = ref ? versions.find(item => item.version === ref.version) ?? (latest?.version === ref.version ? latest : undefined) : latest ?? versions[0];
    const options: MaterialOption[] = [...versions]; if (latest && !options.some(item => item.version === latest.version)) options.push(latest);
    options.sort((left, right) => BigInt(left.version) > BigInt(right.version) ? -1 : BigInt(left.version) < BigInt(right.version) ? 1 : 0);
    return { id, ref, value, options, title: value?.title ?? '资料名称待读取', source: materialSourceSummary(value?.shared_source), index: latest };
  });
  const words = search.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const matches = entries.filter(entry => (!onlySelected || !!entry.ref) && words.every(word => [entry.title, entry.value?.category, materialCategoryLabel(entry.value?.category ?? ''), entry.value?.tags?.join(' '), entry.source, entry.index?.title].filter(Boolean).join(' ').toLocaleLowerCase().includes(word)));
  const hiddenSelected = selected.length - matches.filter(item => item.ref).length;
  function showAllSelected() { setSearch(''); setOnlySelected(true); }
  return <fieldset className="material-selection" disabled={disabled}>
    <div hidden={!!preview}>
      <div className="material-selection-tools"><Field label="查找可用资料" hint={hasMore ? '搜索已载入资料；可在下方继续加载。' : undefined}><span className="material-selection-search"><input ref={searchInput} aria-label="查找可用资料" value={search} onChange={event => setSearch(event.target.value)} onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }} placeholder="标题、类别或标签"/>{search && <IconButton label="清空资料搜索" icon={<X size={15}/>} onClick={() => { setSearch(''); searchInput.current?.focus(); }}/>}</span></Field><label className="material-selection-filter"><input type="checkbox" checked={onlySelected} onChange={event => setOnlySelected(event.target.checked)}/>只看已选 <span>{selected.length}</span></label></div>
      <div className="material-selection-count" role="status"><span>已选 {selected.length} 份 · 显示 {matches.length} 份</span>{hiddenSelected > 0 && <TextButton onClick={showAllSelected}>查看未显示的 {hiddenSelected} 份已选资料</TextButton>}</div>
      <div className="material-selection-list">{matches.map(({ id, ref, value, options, title, source }) => <div key={id} className={'material-choice' + (ref ? ' selected' : '')}>
        <div className="material-choice-heading"><label className="material-choice-label"><input type="checkbox" checked={!!ref} disabled={disabled || (!ref && !value)} onChange={event => onChange(event.target.checked && value ? [...selected, { material_id: id, version: value.version }] : selected.filter(item => item.material_id !== id))}/><span><strong>{title}</strong><small>{value ? materialCategoryLabel(value.category) + ' · ' + KIND_LABEL[value.kind] : '所选 v' + ref?.version + ' 的名称与来源尚未读到'}</small>{source && <small className="material-source-summary">{source}</small>}</span></label><Button size="sm" variant="quiet" icon={<Eye size={14}/>} aria-label={'预览' + title + ' v' + (ref?.version ?? value?.version)} disabled={!connected || !(ref || value)} onClick={event => { previewOpener.current = event.currentTarget; setPreview({ material_id: id, version: ref?.version ?? value!.version }); }}>预览</Button></div>
        {ref && <Field label="使用版本" className="material-version-field"><select aria-label={title + '的版本'} value={ref.version} onChange={event => onChange(selected.map(item => item.material_id === id ? { ...item, version: event.target.value } : item))}>
          {!options.some(item => item.version === ref.version) && <option value={ref.version}>v{ref.version} · 当前选择</option>}
          {options.map(item => <option key={item.version} value={item.version}>v{item.version}{item.version === item.latest_version ? ' · 最新' : ''}{item.change_note ? ' · ' + item.change_note : ''}</option>)}
        </select>{loading.includes(id) && <span className="choice-help">正在读取版本…</span>}{history[id]?.error && <ErrorNotice tone="warning" compact summary={`部分版本暂未读到，已选 v${ref.version} 保留。`} detail={history[id].error}><Button size="sm" variant="quiet" disabled={!connected || loading.includes(id) || loadingPage === id} onClick={() => history[id]?.failedPage ? void moreVersions(id) : setRetry(value => value + 1)}>重试读取版本</Button></ErrorNotice>}{history[id]?.after && <Button size="sm" variant="quiet" onClick={() => void moreVersions(id)} disabled={!connected || !!loadingPage || loading.includes(id)} busy={loadingPage === id}>加载更早版本</Button>}</Field>}
      </div>)}</div>
      {!matches.length && <EmptyState compact>{onlySelected && !selected.length ? '尚未选择资料。' : entries.length ? '没有匹配的资料，已有选择保持。' : '项目中还没有可选择的资料。'}{(search || onlySelected) && <Button size="sm" variant="quiet" onClick={() => { setSearch(''); setOnlySelected(false); }}>清除资料筛选</Button>}</EmptyState>}
      {hasMore && onLoadMore && <Button size="sm" className="full-width" onClick={onLoadMore} disabled={!connected || loadingMore} busy={loadingMore}>加载更多资料</Button>}
    </div>
    {preview && <MaterialVersionPreview api={api} projectId={projectId} target={preview} connected={connected} onFailure={onFailure} onBack={() => { returning.current = true; setPreview(null); }}/>}
  </fieldset>;
}
