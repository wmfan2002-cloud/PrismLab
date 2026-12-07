import { useEffect, useState } from 'react';
import { Button, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import ResourceCard from './ResourceCard';
import ResourceDetails from './ResourceDetails';
import ResourceGrid from './ResourceGrid';
import { localResourceNote } from './localResourceInfo';
import { resourceMatches } from './resourceData';
import type { LocalResource, LocalResourceInventory } from './types';

export { localResourceNote } from './localResourceInfo';

export default function LocalResources({ kind, query, browsing, inventory, loading, error, connected, onReload, onImport }: {
  kind: 'mcp' | 'skill'; query: string; inventory: LocalResourceInventory | null; loading: boolean; error?: string;
  browsing?: { source: string; onSourceChange: (source: string) => void; scopeKey: string; offset: number; onOffsetChange: (offset: number) => void };
  connected: boolean; onReload: () => void; onImport: (resource: LocalResource) => void;
}) {
  const [ownSource, setOwnSource] = useState('');
  const source = browsing?.source ?? ownSource; const onSourceChange = browsing?.onSourceChange ?? setOwnSource;
  const scopeKey = browsing?.scopeKey ?? JSON.stringify([kind, query, source]);
  const [ownPosition, setOwnPosition] = useState({ scope: scopeKey, offset: 0 });
  const offset = browsing?.offset ?? (ownPosition.scope === scopeKey ? ownPosition.offset : 0);
  const onOffsetChange = browsing?.onOffsetChange ?? ((value: number) => setOwnPosition({ scope: scopeKey, offset: value }));
  useEffect(() => { if (!browsing && ownPosition.scope !== scopeKey) setOwnPosition({ scope: scopeKey, offset: 0 }); }, [browsing, ownPosition.scope, scopeKey]);
  const [detail, setDetail] = useState<LocalResource | null>(null); const [locations, setLocations] = useState(false);
  const all = (inventory?.items ?? []).filter(item => item.kind === kind);
  const sources = [...new Map(all.flatMap(item => item.sources).map(source => [source.agent_id, source.label])).entries()];
  const sourceKnown = sources.some(([id]) => id === source);
  const items = all.filter(item => (!source || item.sources.some(origin => origin.agent_id === source)) && resourceMatches(item.name, `${item.description} ${item.sources.map(origin => `${origin.label} ${origin.path}`).join(' ')}`, query));
  const notices = inventory?.notices ?? [];
  const ready = !!inventory && !loading && !error && !notices.length && connected;
  useEffect(() => { if (ready && source && !sourceKnown) onSourceChange(''); }, [ready, source, sourceKnown, onSourceChange]);
  function importResource(resource: LocalResource) { setDetail(null); onImport(resource); }
  return <section className="resource-pane resource-local" aria-label="本机已有资源">
    <div className="resource-pane-tools"><label className="resource-source-filter"><span>来源</span><select aria-label="筛选本机资源来源" value={source} onChange={event => onSourceChange(event.target.value)}><option value="">全部来源</option>{source && !sourceKnown && <option value={source}>上次选择的来源</option>}{sources.map(([id, label]) => <option key={id} value={id}>{label}</option>)}</select></label>{inventory && <Button size="sm" variant="quiet" onClick={() => setLocations(true)}>{notices.length ? `${notices.length} 个来源需检查` : '查看检查位置'}</Button>}</div>
    {error && <ErrorNotice tone="warning" compact summary="本机资源没有载入，请重试。" detail={error} action={<Button size="sm" onClick={onReload} disabled={!connected || loading}>重新读取</Button>}/>}
    <ResourceGrid items={items} getId={resource => resource.local_id} scopeKey={scopeKey} offset={offset} onOffsetChange={onOffsetChange} ready={ready} label="本机资源" empty={<div className="resource-empty"><h3>{loading ? '正在读取本机资源…' : error || !connected ? '本机资源尚未读全' : query.trim() || source ? '没有匹配的本机资源' : kind === 'mcp' ? '尚未发现 MCP' : '尚未发现 Skills'}</h3></div>} renderItem={resource => <ResourceCard kind={kind} name={resource.name} description={resource.description || (kind === 'mcp' ? resource.transport === 'http' ? 'HTTP MCP 服务' : resource.transport === 'stdio' ? '本地 MCP 服务' : 'Agent 原生 MCP 配置' : '本机技能目录')} source={[...new Set(resource.sources.map(source => source.label))].join(' · ')} state={resource.state === 'disabled' ? '原配置已停用' : resource.importable ? kind === 'mcp' ? '已配置' : '可导入' : '原生资源'} onOpen={() => setDetail(resource)} action={resource.importable ? <Button size="sm" onClick={() => importResource(resource)} disabled={!connected}>导入</Button> : undefined}/>}/>
    {detail && <ResourceDetails detail={{ source: 'local', resource: detail }} connected={connected} canUse={false} onClose={() => setDetail(null)} onImport={importResource} onUse={() => {}} onEdit={() => {}} onDelete={() => {}}/>}
    {locations && inventory && <Modal title="本机资源来源" onClose={() => setLocations(false)} wide className="resource-info-dialog"><div className="modal-body resource-info-body">{notices.map((notice, index) => <Notice key={index} tone="warning" compact><strong>{notice.source}</strong>：{localResourceNote(notice.code)}</Notice>)}<dl className="resource-info-sources">{inventory.checked_sources.map((source, index) => <div key={index}><dt>{source.label}</dt><dd>{source.path}</dd></div>)}</dl></div><ModalFooter><Button onClick={() => setLocations(false)}>关闭</Button><Button onClick={() => { setLocations(false); onReload(); }} disabled={!connected || loading}>重新读取</Button></ModalFooter></Modal>}
  </section>;
}
