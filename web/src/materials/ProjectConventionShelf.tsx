import { BookMarked, FilePlus2, RefreshCw } from 'lucide-react';
import { Button, EmptyState, IconButton, InlineLoading, StatusChip, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { formatBytes, formatMaterialTime, materialAuthorLabel } from './presentation';
import type { MaterialRef } from './types';
import type { ProjectConventionState } from './useProjectConventions';

export default function ProjectConventionShelf({ conventions, connected, locked, onBack, onOpen, onCreate }: {
  conventions: ProjectConventionState; connected: boolean; locked: boolean; onBack: () => void;
  onOpen: (reference: MaterialRef) => void; onCreate: () => void;
}) {
  const adopted = conventions.data?.items.filter(item => !!item.adoption) ?? [];
  const proposals = conventions.data?.items.filter(item => item.latest_is_convention && item.latest_version !== item.adoption?.material.version) ?? [];
  return <section className="project-convention-shelf">
    <header className="material-pane-header"><Button size="sm" variant="quiet" onClick={onBack} disabled={locked}>全部资料</Button><h3><BookMarked size={20}/>项目约定</h3><IconButton label="刷新项目约定" icon={<RefreshCw size={16}/>} busy={conventions.loading} disabled={!connected || locked || conventions.loading} onClick={() => void conventions.refresh().catch(() => {})}/></header>
    <div className="project-convention-shelf-body"><div className="project-convention-introduction"><div><h3>留下这个项目以后要沿用的做法。</h3><p>写成保存版本，由你或主控明确采用。跨对话使用时，先发布，再由目标对话导入并采用。</p></div><Button size="sm" variant="primary" icon={<FilePlus2 size={14}/>} disabled={!connected || locked} onClick={onCreate}>新建约定</Button></div>
      {conventions.error && <ErrorNotice tone="error" role="alert" summary="项目约定读取失败，请重试。" detail={conventions.error}><Button size="sm" disabled={!connected || conventions.loading} onClick={() => void conventions.refresh().catch(() => {})}>重新读取</Button></ErrorNotice>}
      {!conventions.data && conventions.loading && <InlineLoading>正在读取本对话项目约定…</InlineLoading>}
      {conventions.data && <><section className="project-convention-group"><header><h4>已采用 · {adopted.length}</h4><span>{formatBytes(String(conventions.data.adopted_utf8_bytes))} / {formatBytes(String(conventions.data.max_adopted_utf8_bytes))} · 最多 {conventions.data.max_conventions} 份</span></header>{adopted.length ? <ul>{adopted.map(item => <li key={item.material_id}><button type="button" disabled={locked} onClick={() => onOpen(item.adoption!.material)}><span><strong>{item.adoption!.title}</strong><small>{materialAuthorLabel(item.adoption!.adopted_by)} · {formatMaterialTime(item.adoption!.adopted_at_ms)} 采用</small></span><StatusChip tone="green">沿用 v{item.adoption!.material.version}</StatusChip></button>{item.latest_is_convention && item.latest_version !== item.adoption!.material.version && <Button size="sm" variant="quiet" disabled={locked} onClick={() => onOpen({ material_id: item.material_id, version: item.latest_version })}>查看新提案 v{item.latest_version}</Button>}</li>)}</ul> : <p className="choice-help">还没有采用约定。打开一份提案，核对正文后采用准确版本。</p>}</section>
        <section className="project-convention-group"><header><h4>待采用提案 · {proposals.length}</h4></header>{proposals.length ? <ul>{proposals.map(item => <li key={item.material_id}><button type="button" disabled={locked} onClick={() => onOpen({ material_id: item.material_id, version: item.latest_version })}><span><strong>{item.title}</strong><small>{materialAuthorLabel(item.latest_author)} 保存{item.adoption && ` · 仍沿用 v${item.adoption.material.version}`}</small></span><Tag>提案 v{item.latest_version}</Tag></button></li>)}</ul> : <p className="choice-help">目前没有待采用的新版本。</p>}</section></>}
      {conventions.data && !conventions.data.items.length && <EmptyState compact icon={<BookMarked size={30}/>}>从命名、数据口径、引用方式或常用工作约定开始。</EmptyState>}
    </div>
  </section>;
}
