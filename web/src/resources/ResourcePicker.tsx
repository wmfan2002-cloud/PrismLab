import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { Search, X } from 'lucide-react';
import { ApiClient } from '../api';
import { Button, IconButton, Modal, ModalFooter, Notice } from '../ui';
import { visibleControl } from '../ui/Modal';
import { composingKey, navigateChoices } from '../chat/ComposerSelectors';
import { librarySummary, observationLabel, RESOURCE_LABELS, ResourceIcon } from './ResourceRows';
import { libraryResourceMatches, resourceMatches, selectLibraryResource, selectObservedResource } from './resourceData';
import { useResourceCatalog } from './useResourceCatalog';
import LocalResourceImportDialog from './LocalResourceImportDialog';
import { localResourceNote } from './localResourceInfo';
import type { LocalResource, ResourceKind, ResourceSelection, ResourceSelectionResult } from './types';

export type ResourcePickerProps = { api: ApiClient; projectId: string; connected: boolean; open: boolean; onClose: () => void; onSelectResource: (selection: ResourceSelection) => ResourceSelectionResult; initialQuery?: string; anchor?: HTMLElement | null };
export default function ResourcePicker(props: ResourcePickerProps) { return props.open ? <OpenResourcePicker key={props.projectId + '/' + (props.api.conversationId ?? '')} {...props}/> : null; }

const SOURCES = { library: '已保存', local: '本机已有', observed: '运行记录' } as const;
type Source = keyof typeof SOURCES;
type Choice = { id: string; kind: ResourceKind; name: string; description: string; source: Source; detail: string; selection?: ResourceSelection; local?: LocalResource; held?: boolean };

function OpenResourcePicker({ api, projectId, connected, onClose, onSelectResource, initialQuery = '', anchor }: ResourcePickerProps) {
  const [query, setQuery] = useState(initialQuery); const [kind, setKind] = useState<ResourceKind | 'all'>('all');
  const [source, setSource] = useState<Source | 'all'>('all'); const [activeId, setActiveId] = useState<string | null>(null);
  const [inspecting, setInspecting] = useState<LocalResource | null>(null); const [selectionError, setSelectionError] = useState(''); const [returnFocus, setReturnFocus] = useState<string | null>(null);
  const promptOnly = kind === 'prompt';
  const showLibrary = promptOnly || source === 'all' || source === 'library';
  const showLocal = kind !== 'prompt' && (source === 'all' || source === 'local');
  const showObserved = kind !== 'prompt' && (source === 'all' || source === 'observed');
  const uid = useId(); const catalog = useResourceCatalog(api, projectId, connected, showObserved, showLocal);
  const search = useRef<HTMLInputElement>(null); const results = useRef<HTMLDivElement>(null); const composing = useRef(false);
  const choices = useMemo<Choice[]>(() => [
    ...(showLibrary ? catalog.items ?? [] : []).filter(resource => libraryResourceMatches(resource, query)).map(resource => ({ id: 'library/' + resource.resource_id, kind: resource.definition.kind, name: resource.definition.name, description: librarySummary(resource), source: 'library' as const, detail: 'v' + resource.version + ' · ' + RESOURCE_LABELS[resource.definition.kind] + (resource.skill_import?.held ? ' · 待核对启用' : ''), selection: selectLibraryResource(resource), held: resource.skill_import?.held })),
    ...(showLocal ? catalog.local?.items ?? [] : []).filter(resource => resourceMatches(resource.name, resource.description + ' ' + resource.sources.map(origin => origin.label + ' ' + origin.path).join(' '), query)).map(resource => ({ id: 'local/' + resource.local_id, kind: resource.kind, name: resource.name, description: resource.description || (resource.kind === 'mcp' ? '本机 Agent 的 MCP 配置' : '本机技能目录'), source: 'local' as const, detail: [...new Set(resource.sources.map(origin => origin.label))].join(' · ') + ' · ' + (resource.importable ? '导入后使用' : '查看原生来源'), local: resource })),
    ...(showObserved ? catalog.native?.items ?? [] : []).filter(resource => resourceMatches(resource.name, resource.description + ' ' + resource.runtime + ' ' + resource.taskTitle, query)).map(resource => ({ id: 'observed/' + resource.id, kind: resource.kind, name: resource.name, description: resource.runtime + ' · ' + resource.taskTitle, source: 'observed' as const, detail: '历史记录 · ' + observationLabel(resource), selection: selectObservedResource(resource, projectId, api.conversationId) })),
  ].filter(item => kind === 'all' || item.kind === kind), [catalog.items, catalog.local, catalog.native, showLibrary, showLocal, showObserved, kind, query, projectId, api.conversationId]);
  const groups = (Object.keys(SOURCES) as Source[]).map(value => ({ source: value, items: choices.map((choice, index) => ({ choice, index })).filter(item => item.choice.source === value) })).filter(group => group.items.length);
  const messages = [
    ...(!connected ? ['本地服务未连接，已读取内容保留。'] : []),
    ...(showLibrary && catalog.error ? ['资源库未能刷新：' + catalog.error.message] : []),
    ...(showObserved && catalog.nativeError ? ['运行记录未能读取：' + catalog.nativeError.message] : []),
    ...(showLocal && catalog.localError ? ['本机资源未能读取：' + catalog.localError.message] : []),
    ...(showLocal ? (catalog.local?.notices ?? []).map(notice => notice.source + '：' + localResourceNote(notice.code)) : []),
    ...(showObserved ? catalog.native?.notices ?? [] : []),
  ];
  const incomplete = messages.length > 0;
  const loading = showLibrary && catalog.loading || showObserved && catalog.nativeLoading || showLocal && catalog.localLoading;
  const selected = Math.max(0, choices.findIndex(choice => choice.id === activeId));
  const filtered = !!query.trim() || !promptOnly && (kind !== 'all' || source !== 'all');
  const canReturn = !!returnFocus && choices.some(choice => choice.id === returnFocus);
  useEffect(() => {
    if (!inspecting) results.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [activeId, choices, inspecting]);

  function resetHighlight() { setActiveId(null); setReturnFocus(null); setSelectionError(''); }
  function clearSearch() { setQuery(''); resetHighlight(); search.current?.focus(); }
  function clearFilters() { setQuery(''); setKind('all'); setSource('all'); resetHighlight(); search.current?.focus(); }
  function useSelection(selection: ResourceSelection) {
    const result = onSelectResource(selection);
    if (result?.error) { if (!inspecting) setSelectionError(result.error); return result; }
    onClose();
  }
  function choose(index: number) {
    const choice = choices[index]; if (!choice) return;
    composing.current = false; setSelectionError('');
    if (choice.held) { setSelectionError('新导入技能待核对启用，请在资源库核对。'); return; }
    if (choice.local) { setReturnFocus(choice.id); setActiveId(choice.id); setInspecting(choice.local); }
    else if (choice.selection) useSelection(choice.selection);
  }
  function returnToSearch() {
    composing.current = false;
    if (canReturn) setActiveId(returnFocus); else setReturnFocus(null);
    setInspecting(null); setSelectionError('');
  }
  function captureTab(event: KeyboardEvent<HTMLDivElement>) {
    if (inspecting || composingKey(event, composing.current) || event.key !== 'Tab') return;
    const dialog = results.current?.closest('[role="dialog"]');
    if (!dialog?.contains(event.target as Node)) return;
    const controls = [...dialog.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled), summary')].filter(control => control.tabIndex >= 0 && visibleControl(control));
    if (!controls.length) return;
    const index = controls.indexOf(document.activeElement as HTMLElement);
    const next = event.shiftKey ? index <= 0 ? controls.length - 1 : index - 1 : (index + 1) % controls.length;
    event.preventDefault(); event.stopPropagation(); controls[next]?.focus();
  }
  return <div onKeyDownCapture={captureTab}><Modal title="选择资源" onClose={onClose} active={!inspecting} className="resource-picker" anchor={anchor} anchorMinHeight={520}>
    <div className="resource-picker-tools">
      <div className="resource-search"><Search size={16} aria-hidden/><input ref={search} data-autofocus={!canReturn || undefined} role="combobox" aria-label="搜索可用资源" aria-autocomplete="list" aria-expanded="true" aria-controls={uid + '-list'} aria-activedescendant={choices.length ? uid + '-' + selected : undefined} value={query} placeholder="搜索提示词、MCP 或 Skill" onChange={event => { setQuery(event.target.value); resetHighlight(); }} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={event => {
        if (composingKey(event, composing.current)) return;
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); event.stopPropagation(); const next = choices[Math.max(0, Math.min(choices.length - 1, selected + (event.key === 'ArrowDown' ? 1 : -1)))]; setActiveId(next?.id ?? null); }
        else if (event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); choose(selected); }
      }}/>{query && <IconButton label="清空资源搜索" size="sm" icon={<X size={16}/>} onClick={clearSearch}/>}</div>
      <nav className="resource-kind-tabs" aria-label="筛选资源类型">{(['all', 'prompt', 'mcp', 'skill'] as const).map(value => <button type="button" key={value} aria-pressed={kind === value} onClick={() => { setKind(value); resetHighlight(); }}>{value === 'all' ? '全部' : RESOURCE_LABELS[value]}</button>)}</nav>
      <div className="resource-picker-scope">{!promptOnly && <label><span className="sr-only">筛选资源来源</span><select value={source} onChange={event => { setSource(event.target.value as Source | 'all'); resetHighlight(); }}><option value="all">全部来源</option>{(Object.keys(SOURCES) as Source[]).map(value => <option key={value} value={value}>{SOURCES[value]}</option>)}</select></label>}<span role="status">{incomplete ? '已读取 ' : ''}{choices.length} 项{loading ? ' · 读取中' : ''}</span></div>
    </div>
    {selectionError && <div className="resource-picker-notice"><Notice tone="error" compact role="alert">{selectionError}</Notice></div>}
    {incomplete && <div className="resource-picker-notice"><Notice tone="warning" compact role="status"><div className="resource-picker-read-status"><span>{!connected ? '本地服务未连接，已读取内容保留。' : '部分来源尚未完整读取。'}</span><Button size="sm" variant="quiet" disabled={!connected || loading} onClick={catalog.reload}>重新读取</Button></div>{messages.length > 1 || connected ? <details className="resource-picker-diagnostics"><summary>查看原因 · {messages.length} 项</summary>{messages.map((message, index) => <p key={index}>{message}</p>)}</details> : null}</Notice></div>}
    <div ref={results} className="resource-picker-results" role="listbox" id={uid + '-list'} aria-label="资源搜索结果" aria-busy={loading || undefined} onKeyDown={event => { if (!composingKey(event, composing.current)) navigateChoices(event, search.current); }}>
      {groups.map(group => <div key={group.source} role="group" aria-labelledby={uid + '-' + group.source}><h3 className="resource-picker-group-heading" id={uid + '-' + group.source}>{SOURCES[group.source]}<span>{group.items.length}</span></h3>{group.items.map(({ choice, index }) => <button type="button" role="option" tabIndex={-1} aria-selected={selected === index} data-autofocus={choice.id === returnFocus || undefined} id={uid + '-' + index} key={choice.id} className="resource-picker-option" onFocus={() => setActiveId(choice.id)} onMouseMove={() => { if (!results.current?.contains(document.activeElement)) setActiveId(choice.id); }} onClick={() => choose(index)}><span className="resource-row-icon"><ResourceIcon kind={choice.kind}/></span><span className="resource-picker-copy"><strong>{choice.name}</strong><span className="resource-picker-description">{choice.description}</span><span className="resource-row-meta">{choice.detail}</span></span></button>)}</div>)}
      {!choices.length && <div className="resource-empty"><h3>{loading ? '正在读取资源…' : incomplete ? filtered ? '已读取内容中没有匹配项' : '资源尚未完整读取' : filtered ? '没有匹配的资源' : promptOnly ? '还没有保存的提示词' : '还没有可选择的资源'}</h3>{filtered && <Button size="sm" variant="quiet" onClick={promptOnly ? clearSearch : clearFilters}>{promptOnly ? '清空搜索' : '清空筛选'}</Button>}</div>}
    </div>
    <footer className="resource-picker-footer"><span>↑ ↓ 选择 · Enter 添加 · Esc 关闭</span>{kind !== 'prompt' && <span>MCP / Skill 作为使用提议随消息发送。</span>}</footer>
  </Modal>{inspecting && (inspecting.importable ? <LocalResourceImportDialog api={api} projectId={projectId} resource={inspecting} connected={connected} onClose={returnToSearch} onSaved={catalog.acceptReceipt} onUse={useSelection}/> : <Modal title={'「' + inspecting.name + '」的原生来源'} onClose={returnToSearch} className="resource-editor"><div className="modal-body resource-editor-body"><p>{localResourceNote(inspecting.import_note)}</p><dl className="resource-local-sources">{inspecting.sources.map(origin => <div key={origin.agent_id + '/' + origin.path}><dt>{origin.label}</dt><dd>{origin.path}</dd></div>)}</dl></div><ModalFooter><Button onClick={returnToSearch}>返回搜索</Button></ModalFooter></Modal>)}</div>;
}
