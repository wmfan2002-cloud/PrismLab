import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowLeft, ArrowUpRight, FolderInput, GitCompareArrows, RefreshCw, Search, Share2 } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, EmptyState, Field, IconButton, InlineLoading, ModalFooter, Notice, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import TechnicalDetails from '../chat/TechnicalDetails';
import { useCommand, useLatest } from '../chat/useCommand';
import { useLabActivity } from '../labActivity';
import MaterialPreview from './MaterialPreview';
import MaterialReader from './MaterialReader';
import { MaterialGlyph } from './MaterialRow';
import SharedMaterialSource from './SharedMaterialSource';
import ProjectConventionControls from './ProjectConventionControls';
import ExperimentComparison from './ExperimentComparison';
import ExperimentLedgerReader from './ExperimentLedgerReader';
import { isManagedExperimentLedger } from './ExperimentLedgerTypes';
import { comparableSnapshot } from './experimentComparisonModel';
import { useProjectConventions } from './useProjectConventions';
import { KIND_LABEL, formatMaterialTime, isProjectConvention, materialAuthor, materialCategoryLabel, materialKey } from './presentation';
import type { MaterialView, PublishedMaterial } from './types';
import { ContextSurface } from '../ui/ContextSurface';

export type SharedMaterialWorkspaceProps = {
  api: ApiClient; projectId: string; conversationName?: string; connected: boolean;
  onClose: () => void; onFailure: (error: ApiError) => void; onImported?: (value: MaterialView) => void;
  embedded?: boolean; visible?: boolean; onPendingChange?: (pending: boolean) => void;
};

/** Project-wide immutable publications; only an explicit import writes to the selected conversation. */
export default function SharedMaterialWorkspace(props: SharedMaterialWorkspaceProps) {
  return <ScopedSharedMaterialWorkspace key={JSON.stringify([props.projectId, props.api.conversationId ?? null])} {...props}/>;
}

function ScopedSharedMaterialWorkspace({ api, projectId, conversationName, connected: serviceConnected, onClose, onFailure, onImported, embedded = false, visible = true, onPendingChange }: SharedMaterialWorkspaceProps) {
  const active = useLabActivity(); const connected = serviceConnected && active; const failure = useLatest(onFailure); const apiRef = useLatest(api);
  const [items, setItems] = useState<PublishedMaterial[]>([]); const [loaded, setLoaded] = useState(false); const [loading, setLoading] = useState(false); const [error, setError] = useState('');
  const [search, setSearch] = useState(''); const [source, setSource] = useState(''); const [selectedId, setSelectedId] = useState<string | null>(null);
  const [importing, setImporting] = useState<PublishedMaterial | null>(null); const [imports, setImports] = useState<Record<string, MaterialView>>({});
  const [compareSelecting, setCompareSelecting] = useState(false); const [compareIds, setCompareIds] = useState<string[]>([]); const [comparing, setComparing] = useState<PublishedMaterial[] | null>(null);
  const conventions = useProjectConventions(api, projectId, connected && visible, onFailure); const [conventionLocked, setConventionLocked] = useState(false);
  const command = useCommand(onFailure); const generation = useRef(0); const inFlight = useRef(false); const heading = useRef<HTMLHeadingElement>(null);
  const locked = command.locked || conventionLocked;
  useEffect(() => { onPendingChange?.(locked); return () => onPendingChange?.(false); }, [locked, onPendingChange]);
  const selected = items.find(item => item.publication_id === selectedId); const imported = selected && imports[selected.publication_id];
  const targetName = conversationName ?? '当前对话';
  const read = useCallback(async () => {
    if (!connected || !visible || inFlight.current) return;
    const expected = generation.current; inFlight.current = true; setLoading(true);
    try {
      const page = await api.publishedMaterials(projectId);
      if (generation.current === expected) { setItems(page.items); setLoaded(true); setError(''); }
    } catch (failed) { if (generation.current === expected) { const next = asApiError(failed); setError(next.message); failure.current(next); } }
    finally { if (generation.current === expected) { inFlight.current = false; setLoading(false); } }
  }, [api, projectId, connected, visible, failure]);
  useEffect(() => {
    generation.current++; inFlight.current = false;
    if (!connected || !visible) { setLoading(false); }
    return () => { generation.current++; inFlight.current = false; };
  }, [read, connected, visible]);
  usePushDrivenRefresh({
    enabled: connected && visible,
    scopeKey: read,
    onRefresh: read,
    topics: ['projects', 'conversation'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 800,
    liveFallbackMs: 45_000,
    fallbackMs: 10_000,
  });
  useEffect(() => { if (selectedId) heading.current?.focus(); }, [selectedId]);
  function close() { if (!locked) onClose(); }
  function cancelImport() { if (!locked) { setImporting(null); command.clear(); } }
  function importVersion() {
    if (!importing || !api.conversationId || !connected || locked) return;
    const publication = importing; const conversationId = api.conversationId;
    const body = { command_id: newId('material-import'), publication_id: publication.publication_id, material_id: newId('material') };
    command.execute(() => apiRef.current.forConversation(projectId, conversationId).importMaterial(projectId, body), value => { setImports(current => ({ ...current, [publication.publication_id]: value })); setImporting(null); void conventions.refresh().catch(() => {}); });
  }
  function openImported() { if (imported && onImported && !locked) { onClose(); onImported(imported); } }
  function selectComparison(id: string, checked: boolean) { if (!locked) setCompareIds(current => checked ? current.includes(id) || current.length >= 4 ? current : [...current, id] : current.filter(value => value !== id)); }
  function startComparison() {
    if (!connected || locked) return;
    const selectedVersions = compareIds.map(id => items.find(item => item.publication_id === id)).filter((item): item is PublishedMaterial => !!item);
    if (selectedVersions.length >= 2) setComparing(selectedVersions);
  }
  function openVersion(item: PublishedMaterial) { if (!locked) { setSelectedId(item.publication_id); setComparing(null); } }
  function toggleComparison() { if (!locked) { if (!compareSelecting) setSelectedId(null); setCompareSelecting(!compareSelecting); setComparing(null); } }
  const query = search.trim().toLowerCase();
  const filtered = items.filter(item => (!source || item.source_conversation_id === source) && (!query || `${item.material.title} ${item.material.category} ${materialCategoryLabel(item.material.category)} ${item.material.tags.join(' ')} ${item.source_conversation_name}`.toLowerCase().includes(query)));
  const sources = [...new Map(items.map(item => [item.source_conversation_id, item.source_conversation_name])).entries()];

  return <><ContextSurface embedded={embedded} active={visible && (!embedded || !importing)} title="项目共享成果" subtitle={api.conversationId ? `导入到「${targetName}」` : '各对话发布的资料版本'} actions={<Button size="sm" variant="quiet" icon={<GitCompareArrows size={14}/>} aria-pressed={compareSelecting} disabled={locked || !items.some(item => comparableSnapshot(item.material))} onClick={toggleComparison}>实验比较</Button>} className={`materials-modal materials-workspace shared-materials-modal ${selected || comparing ? 'materials-pane-open' : ''}`} wide onClose={close} closeDisabled={locked}>
    {!connected && <Notice tone="warning" compact role="status">连接中断，已载入的共享资料仍可查看；恢复连接后可继续导入。</Notice>}
    <div className="materials-layout">
      <aside className="materials-library" aria-label="已发布资料列表">
        <div className="materials-filters"><Field label={<><Search size={14}/>搜索共享资料</>}><input value={search} onChange={event => setSearch(event.target.value)} disabled={locked} placeholder="标题、标签或来源对话"/></Field><Field label="来源对话"><select value={source} onChange={event => setSource(event.target.value)} disabled={locked}><option value="">所有对话</option>{sources.map(([id, name]) => <option key={id} value={id}>{name}</option>)}</select></Field></div>
        {compareSelecting && <div className="experiment-comparison-selection"><p>选择 2–4 份保存的实验记录或数据表，也可选择同一资料的不同版本。</p><div><span role="status">已选 {compareIds.length} 份</span><Button size="sm" variant="primary" disabled={!connected || locked || compareIds.length < 2} onClick={startComparison}>比较所选版本</Button></div>{compareIds.length > 0 && <Button size="sm" variant="quiet" disabled={locked} onClick={() => { setCompareIds([]); setComparing(null); }}>清空选择</Button>}</div>}
        {error && <ErrorNotice tone="error" role="alert" summary="共享资料读取失败，请重试。" detail={error}><IconButton size="sm" label="重新读取共享资料" icon={<RefreshCw size={16}/>} busy={loading} onClick={() => void read()} disabled={!connected || loading}/></ErrorNotice>}
        <div className="materials-list-region">{!loaded && loading ? <InlineLoading>正在读取已发布版本…</InlineLoading> : !items.length ? loaded && !error && <EmptyState compact icon={<Share2 size={28}/>} title="还没有已发布的资料">在本对话资料中打开一个保存版本，再选择“发布此版本”。</EmptyState> : !filtered.length ? <EmptyState compact title="没有匹配的共享资料" action={<Button size="sm" disabled={locked} onClick={() => { setSearch(''); setSource(''); }}>清除筛选</Button>}>试试其他关键词或来源对话。</EmptyState> : <ul className="materials-list">{filtered.map(item => <li key={item.publication_id} className={compareSelecting ? 'shared-material-compare-choice' : undefined}>{compareSelecting && comparableSnapshot(item.material) && <label className="shared-material-compare-checkbox"><input type="checkbox" aria-label={`选择「${item.material.title}」v${item.material.version} 参与比较`} checked={compareIds.includes(item.publication_id)} disabled={locked || !compareIds.includes(item.publication_id) && compareIds.length >= 4} onChange={event => selectComparison(item.publication_id, event.target.checked)}/></label>}<button type="button" className={`material-row ${selectedId === item.publication_id && !comparing ? 'selected' : ''}`} aria-current={selectedId === item.publication_id && !comparing ? 'true' : undefined} disabled={locked} onClick={() => openVersion(item)}><span className="material-row-icon"><MaterialGlyph value={item.material}/></span><span className="material-row-copy"><strong>{item.material.title}</strong><span>{materialCategoryLabel(item.material.category)} · v{item.material.version} · {KIND_LABEL[item.material.kind]}</span><small>来自「{item.source_conversation_name}」</small><small>{formatMaterialTime(item.published_at_ms)} 发布</small></span></button></li>)}</ul>}</div>
        <footer className="materials-library-footer"><span>{loaded ? `${filtered.length} 个版本` : '共享目录'}</span><IconButton size="sm" label="刷新共享资料" icon={<RefreshCw size={16}/>} disabled={!connected || loading || locked} busy={loading} onClick={() => void read()}/></footer>
      </aside>
      <div className="materials-pane">{comparing ? <ExperimentComparison key={JSON.stringify(comparing.map(item => item.publication_id))} api={api} projectId={projectId} items={comparing} connected={connected && visible} disabled={locked} embedded={embedded} visible={visible} onBack={() => setComparing(null)} onOpen={openVersion} onFailure={onFailure}/> : selected ? <section className="material-detail">
        <MaterialReader key={selected.publication_id} contextLabel="发布来源" toolbar={<header className="material-pane-header"><IconButton label="返回共享列表" icon={<ArrowLeft size={16}/>} disabled={locked} onClick={() => setSelectedId(null)}/>{api.conversationId && <div className="material-detail-actions"><Button size="sm" variant="primary" icon={<FolderInput size={14}/>} disabled={!connected || locked || !!imported} onClick={() => { command.clear(); setImporting(selected); }}>{imported ? '此版本已导入' : '导入到本对话'}</Button></div>}</header>} context={<>
          {selected.material.change_note && <details key={`${selected.publication_id}:note`} className="material-change-note"><summary>版本说明</summary><p>{selected.material.change_note}</p></details>}
          <section className="material-provenance"><h4>发布来源</h4><SharedMaterialSource source={{ publication_id: selected.publication_id, project_id: selected.project_id, conversation_id: selected.source_conversation_id, conversation_name: selected.source_conversation_name, material_id: selected.material.material_id, version: selected.material.version, origin: selected.material.origin }}/>
            {selected.material.content.source_path && <p className="material-source-path">登记来源：<code>{selected.material.content.source_path}</code></p>}
            {selected.material.shared_source && <><h5>此前的资料交接</h5><SharedMaterialSource source={selected.material.shared_source}/></>}
            {selected.material.inputs.length > 0 && <details className="shared-material-inputs"><summary>源版本声明使用的资料 · {selected.material.inputs.length} 份</summary><ul>{selected.material.inputs.map(ref => <li key={materialKey(ref)}><span>源资料 v{ref.version}</span><TechnicalDetails values={{ '来源资料 ID': ref.material_id, '来源资料版本': ref.version }}/></li>)}</ul></details>}
          </section>
          {api.conversationId && <div className="material-import-destination"><FolderInput size={18}/><div><strong>导入到「{targetName}」</strong><p>{isProjectConvention(selected.material.category) ? '保存为本对话约定提案，核对后再采用确切版本。' : '保存为本对话的独立资料，再按需要选择为任务输入。'}</p></div></div>}
        </>}>
          <div className="material-title"><span className="material-title-icon"><MaterialGlyph value={selected.material} size={24}/></span><div><span className="material-kind-label">{materialCategoryLabel(selected.material.category)} · {KIND_LABEL[selected.material.kind]}</span><h3 ref={heading} tabIndex={-1}>{selected.material.title}</h3></div></div>
          <div className="material-metadata"><Tag>已发布 v{selected.material.version}</Tag><span>来自「{selected.source_conversation_name}」</span><span>{materialAuthor(selected.material)}</span><time>{formatMaterialTime(selected.published_at_ms)} 发布</time></div>
          {!!selected.material.tags.length && <div className="material-tags">{selected.material.tags.map(tag => <Tag key={tag}>{tag}</Tag>)}</div>}
          {imported && <div className="shared-material-imported" role="status"><p>已导入到「{targetName}」· 本对话 v{imported.version}</p>{onImported && <Button size="sm" icon={<ArrowUpRight size={14}/>} onClick={openImported} disabled={locked}>查看本对话资料</Button>}</div>}
          {imported && <ProjectConventionControls key={materialKey(imported)} api={api} projectId={projectId} material={imported} conventions={conventions} connected={connected && visible} disabled={command.locked || !!importing} onFailure={onFailure} onLockedChange={setConventionLocked}/>}
          {isManagedExperimentLedger(selected.material) ? <><ExperimentLedgerReader material={selected.material} projectId={projectId} conversationId={api.conversationId}/><p className="choice-help">这是准确发布版本。导入本对话后，可在本地台账继续提出追加／更正提案；源历史保持。</p><details className="experiment-ledger-raw"><summary>查看保存正文与下载版本</summary><MaterialPreview key={selected.publication_id} api={api} projectId={projectId} material={selected.material} publicationId={selected.publication_id} connected={connected} onFailure={onFailure} showVersion={false}/></details></> : <MaterialPreview key={selected.publication_id} api={api} projectId={projectId} material={selected.material} publicationId={selected.publication_id} connected={connected} onFailure={onFailure} showVersion={false}/>}
        </MaterialReader>
      </section> : <EmptyState icon={<Share2 size={36}/>} title="把确定的版本交给下一组">{api.conversationId ? '选择已发布资料，核对内容和来源后导入本对话；源对话后续修改不会替换这个版本。' : '选择一个已发布版本，查看保存的内容与来源。进入对话后可导入给该团队使用。'}</EmptyState>}</div>
    </div>
  </ContextSurface>{importing && <ContextSurface embedded={embedded} active={visible} title={`导入 v${importing.material.version} 到本对话？`} className="material-share-modal" onClose={cancelImport} closeDisabled={locked}>
    <div className="modal-body material-share-confirmation"><h3>{importing.material.title}</h3><p>将「{importing.source_conversation_name}」发布的 <strong>v{importing.material.version}</strong> 保存到「{targetName}」，作为独立资料 v1。</p><p>{isProjectConvention(importing.material.category) ? '导入后在本对话核对并采用这个约定版本，供后续获准输入沿用。' : '导入后由你选择用于哪个任务，不会自动修改任务输入或启动工作。'}</p><CommandNotice command={command} connected={connected}/></div>
    <ModalFooter><Button onClick={cancelImport} disabled={locked}>暂不导入</Button><Button variant="primary" busy={command.busy} disabled={!connected || locked} onClick={importVersion}>确认导入 v{importing.material.version}</Button></ModalFooter>
  </ContextSurface>}</>;
}
