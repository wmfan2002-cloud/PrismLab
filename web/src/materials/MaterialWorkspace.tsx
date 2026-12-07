import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowUpRight, BookMarked, BookOpen, FilePlus2, FlaskConical, Link, NotebookPen } from 'lucide-react';
import { ApiClient, type ApiError } from '../api';
import { Button, IconButton, Modal, ModalFooter, Notice } from '../ui';
import { useLabActivity } from '../labActivity';
import type { AgentInstance, WorkerCard } from '../chat/types';
import MaterialDetail from './MaterialDetail';
import MaterialEditor, { type EditorState } from './MaterialEditor';
import MaterialLibrary from './MaterialLibrary';
import ProjectConventionShelf from './ProjectConventionShelf';
import ExperimentLedgerShelf from './ExperimentLedgerShelf';
import { useProjectConventions } from './useProjectConventions';
import { EMPTY_MATERIAL_FILTERS, hasMaterialFilters, matchesMaterialFilters } from './materialBrowsing';
import { materialCategoryLabel, materialKey, materialRef } from './presentation';
import { useMaterialCollection } from './useMaterialCollection';
import type { MaterialContent, MaterialOrigin, MaterialRef, MaterialView } from './types';

type Editing = { key: string; kind: MaterialContent['kind']; initial?: MaterialView; origin?: MaterialOrigin; preset?: 'project_convention' };
type WorkspaceProps = {
  api: ApiClient; projectId: string; projectName?: string; conversationName?: string; connected: boolean; onClose: () => void; onFailure: (error: ApiError) => void;
  instances?: AgentInstance[]; workers?: WorkerCard[]; initial?: MaterialRef; initialCreate?: MaterialContent['kind']; defaultOrigin?: MaterialOrigin;
  onOpenRun?: (taskId: string, runId: string) => void; onPin?: (ref: MaterialRef) => void;
};

/** A conversation's private materials, or the legacy project library when no conversation is selected. */
export default function MaterialWorkspace(props: WorkspaceProps) {
  return <ScopedMaterialWorkspace key={JSON.stringify([props.projectId, props.api.conversationId ?? null])} {...props}/>;
}

function ScopedMaterialWorkspace({ api, projectId, projectName, conversationName, connected: serviceConnected, onClose, onFailure, instances = [], workers = [], initial, initialCreate, defaultOrigin, onOpenRun, onPin }: WorkspaceProps) {
  const active = useLabActivity(); const connected = serviceConnected && active;
  const [filters, setFilters] = useState(EMPTY_MATERIAL_FILTERS);
  const { page, loaded, loading, loadingMore, error, refresh, loadMore, retry, acceptSaved } = useMaterialCollection({ api, projectId, connected, searching: hasMaterialFilters(filters), onFailure });
  const [selected, setSelected] = useState<MaterialRef | null>(initial ?? null);
  const [showIndex, setShowIndex] = useState(false);
  const [showConventions, setShowConventions] = useState(false);
  const [showLedgers, setShowLedgers] = useState(false);
  const conventions = useProjectConventions(api, projectId, connected, onFailure);
  const editSequence = useRef(0);
  const [editing, setEditing] = useState<Editing | null>(() => initialCreate ? { key: 'initial', kind: initialCreate, origin: defaultOrigin } : null);
  const [editor, setEditor] = useState<EditorState>({ dirty: false, locked: false }); const editorChanged = useCallback((next: EditorState) => setEditor(next), []);
  const [detailLocked, setDetailLocked] = useState(false); const locked = editor.locked || detailLocked; const conversationScoped = !!api.conversationId;
  const [pending, setPending] = useState<(() => void) | null>(null); const [savedValue, setSavedValue] = useState<MaterialView | null>(null);
  const library = useRef<HTMLElement>(null); const returnTo = useRef<string | null>(null);
  const pane = useRef<HTMLDivElement>(null); const focusPane = useRef(false);

  function navigate(action: () => void) {
    if (locked) return;
    if (editor.dirty) setPending(() => action); else action();
  }
  function open(ref: MaterialRef) { navigate(() => { focusPane.current = true; setShowIndex(false); setShowConventions(false); setShowLedgers(false); setEditing(null); setEditor({ dirty: false, locked: false }); setSelected(ref); }); }
  function create(type: MaterialContent['kind'], preset?: 'project_convention') { navigate(() => { setSavedValue(null); setShowIndex(false); setShowConventions(false); setShowLedgers(false); setEditor({ dirty: false, locked: false }); setEditing({ key: `new-${++editSequence.current}`, kind: type, origin: defaultOrigin, preset }); }); }
  function leaveEditor() { navigate(() => { if (editing?.preset === 'project_convention') setShowConventions(true); setEditing(null); setEditor({ dirty: false, locked: false }); }); }
  function saved(value: MaterialView) {
    acceptSaved(value);
    setSelected(materialRef(value)); setShowIndex(false); setShowLedgers(false); setEditing(null); setEditor({ dirty: false, locked: false }); setSavedValue(value);
    void conventions.refresh().catch(() => {});
  }
  const hiddenSaved = savedValue && !matchesMaterialFilters(page.items.find(item => item.material_id === savedValue.material_id) ?? savedValue, filters);
  const paneVisible = (!!selected || !!editing || showConventions || showLedgers) && !showIndex;
  useEffect(() => {
    if (paneVisible && focusPane.current) {
      pane.current?.querySelector<HTMLElement>('.material-pane-header button')?.focus(); focusPane.current = false; return;
    }
    if (paneVisible || !returnTo.current) return;
    const row = [...(library.current?.querySelectorAll<HTMLButtonElement>('[data-material-id]') ?? [])].find(item => item.dataset.materialId === returnTo.current);
    (row ?? library.current?.querySelector<HTMLInputElement>('input'))?.focus(); returnTo.current = null;
  }, [paneVisible, selected, filters]);
  return <><Modal title={conversationScoped ? '本对话资料' : '资料与成果'} subtitle={conversationName ?? projectName ?? '当前项目'} actions={<div className="materials-create-actions">{conversationScoped && <><IconButton label="项目约定" icon={<BookMarked size={16}/>} aria-pressed={showConventions} disabled={locked} onClick={() => navigate(() => { setEditing(null); setEditor({ dirty: false, locked: false }); setSelected(null); setShowIndex(false); setShowLedgers(false); setShowConventions(true); })}/><IconButton label="实验台账" icon={<FlaskConical size={16}/>} aria-pressed={showLedgers} disabled={locked} onClick={() => navigate(() => { setEditing(null); setEditor({ dirty: false, locked: false }); setSelected(null); setShowIndex(false); setShowConventions(false); setShowLedgers(true); })}/></>}<Button size="sm" variant="primary" icon={<NotebookPen size={14}/>} disabled={!connected || locked} onClick={() => create('markdown')}>新建记录</Button><IconButton label="登记文件" icon={<FilePlus2 size={16}/>} disabled={!connected || locked} onClick={() => create('workspace_file')}/><IconButton label="添加链接" icon={<Link size={16}/>} disabled={!connected || locked} onClick={() => create('external_link')}/></div>} className={`materials-modal materials-workspace ${paneVisible ? 'materials-pane-open' : ''}`} wide onClose={() => navigate(onClose)} closeDisabled={locked}>
    {savedValue && <div className="materials-saved material-saved-feedback" role="status"><span>“{savedValue.title}” v{savedValue.version} 已保存{hiddenSaved && '，被当前筛选隐藏'}</span>{hiddenSaved && <Button size="sm" variant="quiet" disabled={locked} onClick={() => navigate(() => { setFilters(EMPTY_MATERIAL_FILTERS); returnTo.current = savedValue.material_id; setShowIndex(true); })}>在列表中显示</Button>}</div>}
    {!connected && <Notice tone="warning" role="status" compact>连接中断，已载入内容和编辑仍保留。</Notice>}
    <div className="materials-layout">
      <MaterialLibrary page={page} loaded={loaded} loading={loading} loadingMore={loadingMore} error={error} connected={connected} locked={locked} conversationScoped={conversationScoped} selected={editing ? null : selected} libraryRef={library} onOpen={open} onCreate={create} onRefresh={refresh} onLoadMore={loadMore} onRetry={retry} browsing={{ filters, onChange: setFilters }}/>
      <div ref={pane} className="materials-pane">{editing ? <MaterialEditor key={editing.key} api={api} projectId={projectId} kind={editing.kind} initial={editing.initial} defaultOrigin={editing.origin} preset={editing.preset} materials={page.items} workers={workers} instances={instances} connected={connected} onClose={leaveEditor} onSaved={saved} onFailure={onFailure} onStateChange={editorChanged} hasMore={!!page.next_after} loadingMore={loading || loadingMore} onLoadMore={loadMore}/>
        : showLedgers ? <ExperimentLedgerShelf api={api} projectId={projectId} connected={connected} onBack={() => navigate(() => { setShowLedgers(false); setEditor({ dirty: false, locked: false }); })} onOpen={open} onSaved={saved} onFailure={onFailure} onStateChange={editorChanged}/>
        : showConventions ? <ProjectConventionShelf conventions={conventions} connected={connected} locked={locked} onBack={() => setShowConventions(false)} onOpen={open} onCreate={() => create('markdown', 'project_convention')}/>
        : selected ? <MaterialDetail key={materialKey(selected)} api={api} projectId={projectId} target={selected} materials={page.items} instances={instances} workers={workers} conventions={conventions} connected={connected} onBack={() => navigate(() => { returnTo.current = selected.material_id; setSelected(null); })} onEdit={value => navigate(() => { setShowIndex(false); setEditing({ key: materialKey(value), kind: value.kind, initial: value }); })} onOpenMaterial={open} onLedgerSaved={saved} hasMore={!!page.next_after} loadingMore={loading || loadingMore} onLoadMore={loadMore} onOpenRun={onOpenRun ? (taskId, runId) => navigate(() => { onClose(); onOpenRun(taskId, runId); }) : undefined} onPin={onPin ? ref => navigate(() => onPin(ref)) : undefined} onFailure={onFailure} onLockedChange={setDetailLocked}/>
          : <div className="material-library-welcome"><BookOpen size={36}/><span className="eyebrow">{conversationScoped ? '本对话的研究资料' : '项目资料库'}</span><h3>从已有成果继续。</h3><p>选一份资料，阅读正文、版本与来源。</p>{page.items[0] && <button type="button" aria-label="打开最近更新的资料" className="material-resume-reading" disabled={locked} onClick={() => open(materialRef(page.items[0]))}><span><small>最近更新</small><strong>{page.items[0].title}</strong><span>v{page.items[0].version} · {materialCategoryLabel(page.items[0].category)}</span></span><ArrowUpRight size={20}/></button>}</div>}
      </div>
    </div>
  </Modal>{pending && <Modal title="放弃未保存的编辑？" onClose={() => setPending(null)}><div className="modal-body"><p>这次编辑还没有保存。离开后将丢弃当前填写内容。</p></div><ModalFooter><Button onClick={() => setPending(null)}>继续编辑</Button><Button variant="danger" onClick={() => { const action = pending; setPending(null); setEditor({ dirty: false, locked: false }); action(); }}>放弃编辑</Button></ModalFooter></Modal>}</>;
}
