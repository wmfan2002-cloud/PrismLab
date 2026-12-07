import { useEffect, useId, useRef, useState } from 'react';
import { Search, X } from 'lucide-react';
import { ApiClient, asApiError } from '../api';
import { IconButton } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import type { ToolResourceRef } from '../customization/types';
import { libraryResourceMatches, resourceMatches } from './resourceData';
import type { ResourceView } from './types';

type ToolResource = ResourceView & { definition: Exclude<ResourceView['definition'], { kind: 'prompt' }> };
const MAX_SELECTED = 32;

/** Selection is an editable exact-version intent. Only the execution confirmation authorizes loading. */
export default function PinnedResourceSelection({ api, value, onChange, disabled = false }: { api: ApiClient; value: ToolResourceRef[]; onChange: (value: ToolResourceRef[]) => void; disabled?: boolean }) {
  const [loaded, setLoaded] = useState<{ api: ApiClient; items: ToolResource[] } | null>(null);
  const [error, setError] = useState(''); const [loading, setLoading] = useState(true); const [retry, setRetry] = useState(0);
  const [query, setQuery] = useState(''); const [kind, setKind] = useState<'all' | 'mcp' | 'skill'>('all'); const [onlySelected, setOnlySelected] = useState(false);
  const search = useRef<HTMLInputElement>(null); const uid = useId();
  useEffect(() => {
    let active = true; setLoading(true); setError('');
    api.resources().then(result => { if (active) setLoaded({ api, items: result.items.filter((item): item is ToolResource => item.definition.kind !== 'prompt') }); }, error => { if (active) setError(asApiError(error).message); }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [api, retry]);
  const items = loaded?.api === api ? loaded.items : [];
  const ids = [...new Set([...items.map(item => item.resource_id), ...value.map(ref => ref.resource_id)])];
  const entries = ids.map(id => {
    const item = items.find(item => item.resource_id === id); const selected = value.find(ref => ref.resource_id === id);
    return { id, item, selected, kind: selected?.kind ?? item!.definition.kind };
  });
  const visible = entries.filter(entry => (kind === 'all' || entry.kind === kind) && (!onlySelected || entry.selected)
    && (entry.item ? libraryResourceMatches(entry.item, query) : resourceMatches(entry.id, `${entry.kind} v${entry.selected!.version}`, query)));
  const hiddenSelected = entries.filter(entry => entry.selected && !visible.includes(entry)).length;
  function showSelected() { setQuery(''); setKind('all'); setOnlySelected(true); }
  function clearFilters() { setQuery(''); setKind('all'); setOnlySelected(false); search.current?.focus(); }
  function remove(id: string) { onChange(value.filter(ref => ref.resource_id !== id)); }
  return <fieldset className="form-fields pinned-resource-selection" disabled={disabled}>
    <legend>附加资源 · 固定所选版本</legend>
    <p className="choice-help">保留原生资源，附加所选版本。仅支持自动模式下 Codex 的 Lab 私有档案。</p>
    {(entries.length > 0 || query || kind !== 'all' || onlySelected) && <>
      <div className="pinned-resource-tools"><div className="resource-search"><Search size={16} aria-hidden/><input ref={search} aria-label="查找附加资源" placeholder="名称、用途或文件名" value={query} onChange={event => setQuery(event.target.value)} onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}/>{query && <IconButton label="清空资源搜索" icon={<X size={16}/>} onClick={() => { setQuery(''); search.current?.focus(); }}/>}</div>
        <label className="pinned-resource-selected"><input type="checkbox" checked={onlySelected} onChange={event => setOnlySelected(event.target.checked)}/>只看已选 <span>{value.length}</span></label>
      </div>
      <div className="pinned-resource-filter-row"><div className="resource-kind-tabs" role="group" aria-label="筛选附加资源类型">{(['all', 'mcp', 'skill'] as const).map(type => <button type="button" key={type} aria-pressed={kind === type} onClick={() => setKind(type)}>{type === 'all' ? '全部' : type === 'mcp' ? 'MCP' : 'Skills'} <span>{type === 'all' ? entries.length : entries.filter(entry => entry.kind === type).length}</span></button>)}</div><button type="button" className="text-button" disabled={loading} onClick={() => setRetry(value => value + 1)}>刷新资源</button></div>
      <div className="pinned-resource-count" role="status"><span>已选 {value.length} 项 · 显示 {visible.length} 项</span>{hiddenSelected > 0 && <button type="button" className="text-button" onClick={showSelected}>查看未显示的 {hiddenSelected} 项已选资源</button>}</div>
    </>}
    {loading && <p role="status">正在读取私有资源库…</p>}
    {error && <ErrorNotice tone="error" role="alert" summary="资源没有读取，已有选择保留。" detail={error} action={<button type="button" className="text-button" onClick={() => setRetry(value => value + 1)}>重新读取资源</button>}/>}
    {!loading && !error && !entries.length && <p>资源库还没有 MCP 或 Skill。</p>}
    {entries.length > 0 && <div className="pinned-resource-list" role="group" aria-label="附加资源列表">{visible.map(({ id, item, selected, kind: type }, index) => {
      const ref: ToolResourceRef | null = item ? { resource_id: id, version: item.version, kind: item.definition.kind } : null;
      return <div className={`pinned-resource-option${selected ? ' selected' : ''}`} key={id}>
        <label className="profile-check pinned-resource-label"><input type="checkbox" checked={!!selected} disabled={!selected && value.length >= MAX_SELECTED} aria-describedby={selected && item && selected.version !== item.version ? `${uid}-version-${index}` : undefined} onChange={event => event.target.checked && ref ? onChange([...value, ref]) : remove(id)}/><span className="pinned-resource-copy"><span className="pinned-resource-title"><strong>{item?.definition.name ?? id}</strong><span>{type === 'mcp' ? 'MCP' : 'Skill'} · {selected ? '已选 ' : ''}v{selected?.version ?? item!.version}</span></span>{item?.definition.description && <span className="field-hint pinned-resource-description">{item.definition.description}</span>}{!item && <span className="field-hint">保留选择 {id} v{selected!.version}；当前列表未读到。</span>}</span></label>
        {selected && item && selected.version !== item.version && <div id={`${uid}-version-${index}`} className="pinned-resource-version"><span>已选 v{selected.version}，资源库现在是 v{item.version}。</span><button type="button" className="text-button" aria-label={`改选${item.definition.name}当前版本 v${item.version}`} onClick={() => onChange(value.map(old => old.resource_id === id ? ref! : old))}>改选当前版本</button></div>}
        {!item && <button type="button" className="text-button" aria-label={`移除此选择：${id}`} onClick={() => remove(id)}>移除此选择</button>}
      </div>;
    })}</div>}
    {entries.length > 0 && !visible.length && <div className="pinned-resource-empty"><p>{onlySelected && !value.length ? '尚未选择附加资源。' : '没有匹配的资源，已有选择保持。'}</p><button type="button" className="text-button" onClick={clearFilters}>清除资源筛选</button></div>}
    {value.length >= MAX_SELECTED && <p className="choice-help">最多选择 {MAX_SELECTED} 项；移除一项后可继续添加。</p>}
    {!value.length && <p className="choice-help">至少选择一项，或切回沿用原生配置。</p>}
  </fieldset>;
}
