import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { ArrowUp, ArrowUpRight, BookOpen, PanelRightClose, PinOff, RefreshCw, X } from 'lucide-react';
import { ApiClient, ApiError, asApiError, newId } from '../api';
import { Button, IconButton, InlineLoading, Notice, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import TaskIdentity from '../chat/TaskIdentity';
import { useLatest } from '../chat/useCommand';
import type { AgentInstance, WorkerCard } from '../chat/types';
import MaterialPreview from './MaterialPreview';
import MaterialCommentsPanel, { type MaterialCommentRequest } from './MaterialCommentsPanel';
import type { MaterialCommentExcerpt } from '../evidence/MaterialExcerpt';
import MaterialReferences from './MaterialReferences';
import SharedMaterialSource from './SharedMaterialSource';
import { KIND_LABEL, formatMaterialTime, materialAuthor, materialCategoryLabel } from './presentation';
import type { MaterialRef, MaterialView } from './types';
import { materialReadingKey, useReadingScroll, type MaterialReadingState } from './reading';

type ReadState = { key: string; loading: boolean; error: string };

/** 阅读准确保存版，在所属对话里评论；聊天保留侧栏与导航所有权。 */
export default function MaterialDock({ api, projectId, target, tabs, readings, onSelect, onCloseTab, instances = [], workers = [], connected, onFailure, onOpenDetails, onOpenRun, onUnpin, reading, visible = true, focusThreadId, focusThreadRequest, onLockedChange }: {
  api: ApiClient; projectId: string; target: MaterialRef; instances?: AgentInstance[]; workers?: WorkerCard[]; connected: boolean;
  onFailure: (error: ApiError) => void; onOpenDetails: (ref: MaterialRef) => void; onOpenRun?: (taskId: string, runId: string) => void; onUnpin: () => void;
  reading?: MaterialReadingState; visible?: boolean;
  tabs?: MaterialRef[]; readings?: Record<string, MaterialReadingState>; onSelect?: (ref: MaterialRef) => void; onCloseTab?: (ref: MaterialRef) => void;
  focusThreadId?: string | null; focusThreadRequest?: number; onLockedChange?: (locked: boolean) => void;
}) {
  const key = materialReadingKey(projectId, api.conversationId, target); const memory = readings?.[key]?.key === key ? readings[key] : reading?.key === key ? reading : undefined;
  const panelId = useId(); const tabList = useRef<HTMLDivElement>(null);
  const [loaded, setLoaded] = useState<{ key: string; value: MaterialView } | null>(() => memory?.material ? { key, value: memory.material } : null);
  const [read, setRead] = useState<ReadState | null>(null); const [refresh, setRefresh] = useState(0); const failure = useLatest(onFailure);
  const [inputsOpen, setInputsOpen] = useState<string | null>(null);
  const [commentRequest, setCommentRequest] = useState<{ key: string; value: MaterialCommentRequest } | null>(null); const [commentLocked, setCommentLocked] = useState(false);
  useEffect(() => { onLockedChange?.(commentLocked); return () => onLockedChange?.(false); }, [commentLocked, onLockedChange]);
  const value = loaded?.key === key ? loaded.value : memory?.material ?? null;
  const viewport = useRef<HTMLDivElement>(null); const content = useRef<HTMLDivElement>(null);
  const scroll = useReadingScroll({ viewport, content, state: memory, scope: `${key}:body`, ready: !!value, visible, anchors: '.material-markdown .assistant-text > :not(.message-footer)' });
  const error = read?.key === key ? read.error : '';
  const loading = connected && (read?.key !== key || read.loading);
  useEffect(() => {
    if (!connected) return;
    let active = true; setRead({ key, loading: true, error: '' });
    api.material(projectId, target.material_id, target.version).then(next => {
      if (!active) return;
      if (next.material_id !== target.material_id || next.version !== target.version) throw new ApiError('material_version_mismatch', '返回的资料与固定版本不一致，请重新读取。');
      if (memory) memory.material = next;
      setLoaded({ key, value: next }); setRead({ key, loading: false, error: '' });
    }).catch(failed => {
      if (!active) return;
      const next = asApiError(failed); setRead({ key, loading: false, error: next.message }); failure.current(next);
    });
    return () => { active = false; };
  }, [api, projectId, target.material_id, target.version, key, connected, refresh, failure, memory]);

  const tabbed = !!tabs?.length && !!onSelect;
  useLayoutEffect(() => {
    if (!visible || !tabbed) return;
    const list = tabList.current; const selected = list?.querySelector<HTMLElement>('.material-dock-tab.selected');
    if (!list || !selected) return;
    // Reveal the complete tab, including its close action, after its title loads or the reading pane resizes.
    const reveal = () => selected.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
    reveal();
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(reveal);
    observer?.observe(list); observer?.observe(selected);
    return () => observer?.disconnect();
  }, [key, value?.title, tabbed, tabs?.length, visible]);
  function selectTab(index: number) {
    const item = tabs?.[index]; if (commentLocked || !item || !onSelect) return;
    onSelect(item); tabList.current?.querySelectorAll<HTMLButtonElement>('[role="tab"]').item(index)?.focus();
  }
  function closeTab(index: number) {
    if (commentLocked || !tabs || !onCloseTab) return;
    const item = tabs[index]; if (!item) return;
    const selected = tabs.findIndex(ref => materialReadingKey(projectId, api.conversationId, ref) === key);
    const next = selected === index ? index > 0 ? index - 1 : 1 : selected;
    tabList.current?.querySelectorAll<HTMLButtonElement>('[role="tab"]').item(next)?.focus();
    onCloseTab(item);
    if (tabs.length === 1) onUnpin();
  }
  function comment(excerpt: MaterialCommentExcerpt | null) { if (!commentLocked) setCommentRequest({ key, value: { id: newId('comment-edit'), excerpt } }); }
  return <section className="material-dock" aria-label="固定资料版本">
    {tabbed && <div className="material-dock-tabs" role="tablist" aria-label="已打开的资料版本" ref={tabList}>{tabs.map((ref, index) => {
      const tabKey = materialReadingKey(projectId, api.conversationId, ref); const selected = tabKey === key;
      const title = selected && value ? value.title : readings?.[tabKey]?.material?.title ?? '资料标题未载入';
      return <div key={tabKey} className={`material-dock-tab${selected ? ' selected' : ''}`} role="presentation">
        <button type="button" role="tab" aria-selected={selected} aria-controls={selected ? panelId : undefined} tabIndex={selected ? 0 : -1} disabled={commentLocked} title={`${title} · v${ref.version}`} onClick={() => onSelect(ref)} onKeyDown={event => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') { event.preventDefault(); selectTab((index + (event.key === 'ArrowRight' ? 1 : tabs.length - 1)) % tabs.length); }
          else if (event.key === 'Home' || event.key === 'End') { event.preventDefault(); selectTab(event.key === 'Home' ? 0 : tabs.length - 1); }
        }}><BookOpen size={14}/><span>{title}</span><small>· <span>v{ref.version}</span></small></button>
        {onCloseTab && <IconButton label={`关闭${title} v${ref.version}`} icon={<X size={13}/>} disabled={commentLocked} onClick={() => closeTab(index)}/>}
      </div>;
    })}</div>}
    <div id={panelId} className="material-dock-page" role={tabbed ? 'tabpanel' : undefined} aria-label={tabbed ? `${value?.title ?? '资料标题未载入'} · v${target.version}` : undefined}>
    {!tabbed && <div className="material-dock-heading"><h3>{value?.title ?? '资料标题未载入'}</h3><Tag>v{target.version}</Tag></div>}
    <div className="material-dock-toolbar"><Button size="sm" variant="quiet" icon={<ArrowUpRight size={14}/>} disabled={commentLocked} onClick={() => onOpenDetails({ material_id: target.material_id, version: target.version })}>查看完整资料</Button><div>{scroll.away && <IconButton label="回到开头" icon={<ArrowUp size={16}/>} onClick={scroll.start}/>}<IconButton label={tabbed ? '收起阅读区' : '取消固定'} icon={tabbed ? <PanelRightClose size={16}/> : <PinOff size={16}/>} disabled={commentLocked} onClick={onUnpin}/></div></div>
    <div className="material-dock-reading" ref={viewport} role="region" aria-label="固定资料阅读区" tabIndex={0} {...scroll.events}><div className="material-dock-content" ref={content}>
      {!connected && <Notice tone="warning" role="status" compact>{value ? `连接中断，已读取的 v${target.version} 内容保留。` : `连接恢复后才能读取固定的 v${target.version}。`}</Notice>}
      {error && <ErrorNotice tone="error" role="alert" summary="固定版本读取失败，请重试。" detail={error}><Button size="sm" icon={<RefreshCw size={14}/>} disabled={!connected || loading} onClick={() => setRefresh(count => count + 1)}>重新读取</Button></ErrorNotice>}
      {!value && loading && <InlineLoading>正在读取固定版本…</InlineLoading>}
      {value && <><MaterialPreview key={key} api={api} projectId={projectId} material={value} instances={instances} connected={connected} onFailure={onFailure} reading={memory} visible={visible} onComment={comment} commentDisabled={commentLocked}/>
        <MaterialCommentsPanel key={`${key}:comments`} api={api} projectId={projectId} material={value} instances={instances} workers={workers} connected={connected} visible={visible} request={commentRequest?.key === key ? commentRequest.value : null} showVersionAction={false} focusThreadId={focusThreadId} focusThreadRequest={focusThreadRequest} onOpenRun={onOpenRun} onFailure={onFailure} onLockedChange={setCommentLocked}/>
        <details className="material-dock-info"><summary>资料信息</summary><div className="material-metadata"><span>{materialCategoryLabel(value.category)} · {KIND_LABEL[value.kind]}</span><span>{materialAuthor(value, instances)}</span><time>{formatMaterialTime(value.created_at_ms)}</time></div></details>
        {value.version !== value.latest_version && <div className="material-dock-version-note"><span>正在阅读 v{value.version}，当前已有 v{value.latest_version}。</span><Button size="sm" variant="quiet" disabled={commentLocked} onClick={() => (onSelect ?? onOpenDetails)({ material_id: value.material_id, version: value.latest_version })}>查看当前 v{value.latest_version}</Button></div>}
        {!!value.inputs.length && <details key={`${key}:inputs`} className="material-dock-inputs" onToggle={event => setInputsOpen(event.currentTarget.open ? key : null)}><summary>使用的资料 · {value.inputs.length} 份</summary>{inputsOpen === key && <MaterialReferences api={api} projectId={projectId} values={value.inputs} materials={[]} connected={connected} disabled={commentLocked} onOpen={onSelect ?? onOpenDetails} onFailure={onFailure}/>}</details>}
        {value.change_note && <details key={`${key}:note`} className="material-change-note"><summary>版本说明</summary><p>{value.change_note}</p></details>}
        {(value.shared_source || value.origin) && <section className="material-provenance" aria-label="固定资料来源"><h4>来源</h4>{value.shared_source && <SharedMaterialSource source={value.shared_source}/>} {value.origin && <div className="material-origin"><TaskIdentity api={api} projectId={projectId} taskId={value.origin.task_id} runId={value.origin.run_id} revision={value.origin.revision} instances={instances} worker={workers.find(worker => worker.task_id === value.origin!.task_id)} connected={connected}/>{value.origin.run_id && onOpenRun && <Button size="sm" variant="quiet" icon={<ArrowUpRight size={14}/>} disabled={commentLocked} onClick={() => onOpenRun(value.origin!.task_id, value.origin!.run_id!)}>查看来源运行</Button>}</div>}</section>}
      </>}
    </div></div></div>
  </section>;
}
