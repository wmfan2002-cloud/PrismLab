import { useEffect, useId, useRef, useState } from 'react';
import { ChevronDown, RotateCcw, Search, ShieldAlert, Sparkles, X } from 'lucide-react';
import { ApiClient, asApiError } from '../api';
import { IconButton } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import type { DispatchResourceDraft, DispatchResourceMode, DispatchResourceWrite, RunResourceRoutingView } from '../execution/types';
import { resourceMatches } from './resourceData';
import type { OnDemandResource } from './types';

export const AUTOMATIC_RESOURCES: DispatchResourceDraft = { mode: 'automatic', resources: [], reasons: {} };

// Mirrors MAX_DISPATCH_RESOURCE_IDS and MAX_RESOURCE_REASON_BYTES on the backend.
const MAX_MANUAL_RESOURCES_PER_REQUEST = 256;
const MAX_RESOURCE_REASON_BYTES = 2048;

export type DispatchExecutorCapabilities = {
  lab_mcp: boolean;
  lab_skill: boolean;
};

type ExtendedResourceMetadata = NonNullable<OnDemandResource['metadata']> & {
  method_group?: string | null;
  language?: string | null;
  data_flow?: string | null;
  requires?: string | null;
};

type ExtendedPreviousResource = {
  id: string;
  name: string;
  reason: string;
  status: string;
};

function sanitizeReason(raw: string): string {
  const singleLine = raw.replace(/[\u0000-\u001f\u007f]/g, ' ').trim();
  if (!singleLine) return '';
  const encoder = new TextEncoder();
  if (encoder.encode(singleLine).length <= MAX_RESOURCE_REASON_BYTES) return singleLine;
  let end = singleLine.length;
  while (end > 0 && encoder.encode(singleLine.slice(0, end)).length > MAX_RESOURCE_REASON_BYTES) {
    end -= 1;
  }
  return singleLine.slice(0, end).trimEnd();
}

/** Freeze the explicit list before useCommand retains the original request for retry. */
export function dispatchResourceWrite(value: DispatchResourceDraft): DispatchResourceWrite {
  if (value.mode === 'automatic') return {};
  if (value.mode === 'none') return { resource_selection: 'none', resources: [] };
  const resources = [...value.resources];
  const reasons: Record<string, string> = {};
  const draftReasons = value.reasons ?? {};
  for (const id of resources) {
    const raw = draftReasons[id];
    if (typeof raw !== 'string') continue;
    const cleaned = sanitizeReason(raw);
    if (cleaned) reasons[id] = cleaned;
  }
  return Object.keys(reasons).length > 0
    ? { resource_selection: 'manual', resources, resource_reasons: reasons }
    : { resource_selection: 'manual', resources };
}

const MODE_LABELS: Record<DispatchResourceMode, string> = { automatic: '自动选择', manual: '指定资源', none: '本次跳过' };
const sourceLabel = (source: string) => source === 'builtin' ? '内置' : source === 'saved' ? '已保存' : source;

function capabilityNoticeText(capabilities: DispatchExecutorCapabilities | null | undefined): string | null {
  if (!capabilities) return null;
  if (!capabilities.lab_mcp && !capabilities.lab_skill) {
    return '当前执行器无 Lab 工具桥：自动选择将跳过 MCP，手选 MCP 无法派发；延期 Skill 无 lab_skill 按需读取通道（可完整内联的 Skill 正文仍可送达）。';
  }
  if (!capabilities.lab_mcp) {
    return '当前执行器无 Lab MCP 桥：自动选择将跳过 MCP，手选 MCP 无法派发。';
  }
  if (!capabilities.lab_skill) {
    return '当前执行器无 lab_skill 通道：超预算延期的 Skill 无法按需读取。';
  }
  return null;
}

/** This draft belongs to one dispatch; pinned resources remain in execution settings. */
export default function DispatchResources({
  api,
  value,
  onChange,
  previousRouting = null,
  executorCapabilities = null,
  connected,
  disabled = false,
}: {
  api: ApiClient;
  value: DispatchResourceDraft;
  onChange: (value: DispatchResourceDraft) => void;
  previousRouting?: RunResourceRoutingView | null;
  executorCapabilities?: DispatchExecutorCapabilities | null;
  connected: boolean;
  disabled?: boolean;
}) {
  const uid = useId(); const search = useRef<HTMLInputElement>(null);
  const [expanded, setExpanded] = useState(value.mode !== 'automatic');
  const [loaded, setLoaded] = useState<{ api: ApiClient; items: OnDemandResource[] } | null>(null);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [retry, setRetry] = useState(0);
  const [query, setQuery] = useState(''); const [kind, setKind] = useState<'all' | 'mcp' | 'skill'>('all'); const [onlySelected, setOnlySelected] = useState(false);
  const [reuseNotice, setReuseNotice] = useState('');
  useEffect(() => {
    if (value.mode !== 'manual' || !connected) { setLoading(false); return; }
    let active = true; setLoading(true); setError('');
    api.onDemandResources().then(result => { if (active) setLoaded({ api, items: result.items }); }, reason => { if (active) setError(asApiError(reason).message); }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [api, connected, value.mode, retry]);
  const catalogLoaded = loaded?.api === api;
  const items = catalogLoaded ? loaded.items : [];
  const byId = new Map(items.map(item => [item.id, item])); const selected = new Set(value.resources);
  const entries = [...new Set([...items.map(item => item.id), ...value.resources])].map(id => ({ id, item: byId.get(id), selected: selected.has(id) }));
  const visible = entries.filter(({ id, item, selected }) => {
    const meta = item?.metadata as ExtendedResourceMetadata | undefined;
    return (kind === 'all' || item?.kind === kind) && (!onlySelected || selected)
      && resourceMatches(
        item?.name ?? id,
        [id, item?.description, item?.category, item && sourceLabel(item.source), meta?.data_flow, meta?.requires, meta?.method_group, ...(meta?.task_types ?? []), ...(meta?.triggers ?? []), ...(meta?.deliverables ?? [])].filter(Boolean).join(' '),
        query,
      );
  });
  const hiddenSelected = entries.filter(entry => entry.selected && !visible.includes(entry)).length;
  const missingSelectedCount = catalogLoaded ? value.resources.filter(id => !byId.has(id)).length : 0;
  const selectedMcpCount = catalogLoaded ? value.resources.filter(id => byId.get(id)?.kind === 'mcp').length : 0;
  const mcpBridgeUnavailable = executorCapabilities?.lab_mcp === false;
  const capabilityNotice = capabilityNoticeText(executorCapabilities);
  const requestLimitReached = value.resources.length >= MAX_MANUAL_RESOURCES_PER_REQUEST;
  const canReusePrevious = Boolean(previousRouting && (previousRouting.resources.length > 0 || previousRouting.mode === 'none'));
  function clearFilters() { setQuery(''); setKind('all'); setOnlySelected(false); search.current?.focus(); }
  function showSelected() { setQuery(''); setKind('all'); setOnlySelected(true); }
  function toggle(id: string, checked: boolean) {
    if (checked && (requestLimitReached || selected.has(id))) return;
    const nextReasons = { ...(value.reasons ?? {}) };
    if (!checked) delete nextReasons[id];
    onChange({
      ...value,
      resources: checked ? [...value.resources, id] : value.resources.filter(item => item !== id),
      reasons: nextReasons,
    });
  }
  function updateReason(id: string, text: string) {
    const nextReasons = { ...(value.reasons ?? {}) };
    if (text) nextReasons[id] = text;
    else delete nextReasons[id];
    onChange({ ...value, reasons: nextReasons });
  }
  function reusePrevious() {
    if (!previousRouting || disabled) return;
    setQuery(''); setKind('all'); setOnlySelected(false); setExpanded(true);
    if (previousRouting.mode === 'none' && previousRouting.resources.length === 0) {
      setReuseNotice('已沿用上次设置：本次跳过。');
      onChange({ mode: 'none', resources: [], reasons: {} });
      return;
    }
    const seen = new Set<string>();
    const rawPrevious = previousRouting.resources as readonly ExtendedPreviousResource[];
    const uniquePrevious = rawPrevious.filter(item => {
      if (seen.has(item.id)) return false;
      seen.add(item.id);
      return true;
    });
    const skippedPrevious = uniquePrevious.filter(item => item.status === 'skipped');
    const usablePrevious = uniquePrevious.filter(item => item.status !== 'skipped');
    const available = catalogLoaded ? usablePrevious.filter(item => byId.has(item.id)) : usablePrevious;
    const missing = catalogLoaded ? usablePrevious.filter(item => !byId.has(item.id)) : [];
    const capped = available.slice(0, MAX_MANUAL_RESOURCES_PER_REQUEST);
    const nextReasons: Record<string, string> = {};
    for (const item of capped) {
      const cleaned = sanitizeReason(item.reason);
      if (cleaned) nextReasons[item.id] = cleaned;
    }
    const skippedNote = skippedPrevious.length > 0
      ? `；未沿用上次无桥跳过的 ${skippedPrevious.length} 项（${skippedPrevious.map(item => item.name || item.id).join('、')}）`
      : '';
    if (catalogLoaded && missing.length > 0) {
      setReuseNotice(`已沿用上次仍可用的 ${capped.length} 项资源；另有 ${missing.length} 项（${missing.map(item => item.name || item.id).join('、')}）不在当前目录中${skippedNote}。`);
    } else if (available.length > capped.length) {
      setReuseNotice(`已沿用上次前 ${capped.length} 项资源，已达单次手选上限${skippedNote}。`);
    } else if (capped.length === 0 && skippedPrevious.length > 0) {
      setReuseNotice(`上次运行的 ${skippedPrevious.length} 项资源均因执行器无 Lab 桥被跳过，本次已置为空清单。`);
    } else {
      setReuseNotice(`已沿用上次的 ${capped.length} 项资源${skippedNote}。`);
    }
    onChange({ mode: 'manual', resources: capped.map(item => item.id), reasons: nextReasons });
  }
  const summary = `${MODE_LABELS[value.mode]}${value.mode === 'manual' ? ` · ${value.resources.length} 项` : ''}`;
  return <section className="dispatch-resources" aria-label="本次按需资源">
    <div className="dispatch-resources-header">
      <button type="button" className="dispatch-resources-toggle" aria-expanded={expanded} aria-controls={`${uid}-body`} onClick={() => setExpanded(open => !open)}>
        <Sparkles size={16} aria-hidden/><span>资源：{summary}</span><ChevronDown size={14} aria-hidden/>
      </button>
      {canReusePrevious && <button type="button" className="text-button dispatch-resources-reuse" disabled={disabled} onClick={reusePrevious}><RotateCcw size={12} aria-hidden/>沿用上次</button>}
    </div>
    <div id={`${uid}-body`} hidden={!expanded}>
      <fieldset className="form-fields dispatch-resources-fields" disabled={disabled}>
        <legend className="sr-only">本次资源选择</legend>
        <div className="resource-kind-tabs dispatch-resource-modes" role="group" aria-label="本次资源选择方式">{(['automatic', 'manual', 'none'] as const).map(mode => <button type="button" key={mode} aria-pressed={value.mode === mode} onClick={() => { setReuseNotice(''); onChange({ ...value, mode, reasons: value.reasons ?? {} }); }}>{MODE_LABELS[mode]}</button>)}</div>
        {capabilityNotice && <div className="dispatch-resource-capability-note" role="status"><ShieldAlert size={13} aria-hidden/><span>{capabilityNotice}</span></div>}
        {reuseNotice && <p className="choice-help dispatch-resource-reuse-note" role="status">{reuseNotice}</p>}
        {value.mode === 'none' && <p className="choice-help">本次跳过，固定附加资源照常使用。</p>}
        {value.mode === 'manual' && <>
          <p className="choice-help">固定附加资源仍由执行设置管理；MCP 仅对具备 Lab 工具桥的执行器提供入口，调用时才连接。</p>
          {mcpBridgeUnavailable && selectedMcpCount > 0 && <p className="notice warning" role="alert">当前执行器无 Lab MCP 桥，已选的 {selectedMcpCount} 项 MCP 将无法派发；请更换具备 Lab 工具桥的执行器或取消勾选 MCP。</p>}
          <div className="pinned-resource-tools"><div className="resource-search"><Search size={16} aria-hidden/><input ref={search} aria-label="查找本次按需资源" placeholder="名称、用途或资源 ID" value={query} onChange={event => setQuery(event.target.value)} onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}/>{query && <IconButton size="sm" label="清空资源搜索" icon={<X size={16}/>} onClick={() => { setQuery(''); search.current?.focus(); }}/>}</div>
            <label className="pinned-resource-selected"><input type="checkbox" checked={onlySelected} onChange={event => setOnlySelected(event.target.checked)}/>只看已选 <span>{value.resources.length}</span></label>
          </div>
          <div className="pinned-resource-filter-row"><div className="resource-kind-tabs" role="group" aria-label="筛选本次资源类型">{(['all', 'skill', 'mcp'] as const).map(type => <button type="button" key={type} aria-pressed={kind === type} onClick={() => setKind(type)}>{type === 'all' ? '全部' : type === 'skill' ? 'Skills' : 'MCP'} <span>{type === 'all' ? entries.length : entries.filter(entry => entry.item?.kind === type).length}</span></button>)}</div><button type="button" className="text-button" disabled={!connected || loading} onClick={() => setRetry(value => value + 1)}>刷新资源</button></div>
          <div className="pinned-resource-count" role="status"><span>已选 {value.resources.length} 项 · 显示 {visible.length} 项</span>{hiddenSelected > 0 && <button type="button" className="text-button" onClick={showSelected}>查看未显示的 {hiddenSelected} 项已选资源</button>}</div>
          {missingSelectedCount > 0 && <p className="notice warning" role="status">当前有 {missingSelectedCount} 项已选资源不在可用目录中，选择仍保留。</p>}
          {requestLimitReached && <p id={`${uid}-request-limit`} className="choice-help" role="status">手选清单已达单次请求的 {MAX_MANUAL_RESOURCES_PER_REQUEST} 项上限。</p>}
          {loading && <p role="status" className="choice-help">正在读取可用资源…</p>}
          {!connected && <p className="notice warning">连接恢复后可刷新可用资源，当前选择已保留。</p>}
          {error && <ErrorNotice tone="error" role="alert" summary="资源没有读取，当前选择保留。" detail={error}/>}
          {entries.length > 0 && <div className="pinned-resource-list dispatch-resource-list" role="group" aria-label="本次按需资源列表">{visible.map(({ id, item, selected }, index) => {
            const meta = item?.metadata as ExtendedResourceMetadata | undefined;
            const unavailableMcp = mcpBridgeUnavailable && item?.kind === 'mcp';
            return <div key={id} className={`pinned-resource-option${selected ? ' selected' : ''}`} data-bridge-unavailable={unavailableMcp ? 'true' : undefined}>
              <label className="profile-check pinned-resource-label"><input type="checkbox" checked={selected} disabled={!selected && requestLimitReached} aria-describedby={`${uid}-resource-${index}${!selected && requestLimitReached ? ` ${uid}-request-limit` : ''}`} onChange={event => toggle(id, event.target.checked)}/><span className="pinned-resource-copy"><span className="pinned-resource-title"><strong>{item?.name ?? id}</strong>{item && <span>{item.kind === 'mcp' ? 'MCP' : 'Skill'} · {sourceLabel(item.source)}{item.version ? ` · v${item.version}` : ''}</span>}{unavailableMcp && <span className="dispatch-resource-bridge-badge">无 Lab 桥</span>}</span><span id={`${uid}-resource-${index}`} className="dispatch-resource-id">{id}</span>{item?.description && <span className="field-hint pinned-resource-description">{item.description}</span>}{(meta?.requires || meta?.data_flow) && <span className="dispatch-resource-hints">{meta.requires && <span>前提：{meta.requires}</span>}{meta.data_flow && <span>数据流向：{meta.data_flow}</span>}</span>}{!item && <span className="field-hint">当前目录未找到此资源，选择仍保留。</span>}</span></label>
              {selected && <div className="dispatch-resource-reason"><input type="text" aria-label={`${item?.name ?? id} 的本次使用原因`} placeholder="本次为何使用（可留空）" value={value.reasons?.[id] ?? ''} maxLength={680} disabled={disabled} onChange={event => updateReason(id, event.target.value)} onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}/></div>}
            </div>;
          })}</div>}
          {!loading && !error && connected && !entries.length && <p className="choice-help">暂无可用资源。</p>}
          {entries.length > 0 && !visible.length && <div className="pinned-resource-empty"><p>{onlySelected && !value.resources.length ? '尚未选择资源。' : '没有匹配的资源。'}</p><button type="button" className="text-button" onClick={clearFilters}>清除资源筛选</button></div>}
          {!value.resources.length && <p className="choice-help">本次将按空清单派发。</p>}
        </>}
      </fieldset>
    </div>
  </section>;
}
