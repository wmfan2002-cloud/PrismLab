import { useEffect, useId, useRef, useState } from 'react';
import { FolderOpen, RefreshCw, RotateCcw } from 'lucide-react';
import { ApiError, asApiError, newId, type ApiClient, type ApiError as ApiFailure } from '../api';
import { Button, IconButton, InlineLoading, Modal, Notice, StatusChip } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useLabActivity, useLabWork } from '../labActivity';
import { ConfigPath } from '../settings/ConfigPath';
import { useDirectoryPicker } from '../chat/useDirectoryPicker';
import { useCommand, useLatest } from '../chat/useCommand';
import CommandAuthentication from '../chat/CommandAuthentication';
import CommandNotice from '../chat/CommandNotice';
import { relocationPending, type ProjectRelocationPreview, type ProjectRelocationState, type ProjectRelocationView, type ProjectRelocationWrite } from './types';

const LABEL: Record<ProjectRelocationView['status'], string> = {
  prepared: '目录登记尚待完成', rolling_back: '目录登记回退中', completed: '目录已重新定位', rolled_back: '已回退目录登记',
};
const settled = (view: ProjectRelocationView) => !relocationPending(view);
const PATH_INVALID = '请输入项目现在所在的有效目录路径。';

/** Preview and receipt remain attached to one Project and its original relocation command. */
export default function ProjectRelocation({ api, project, initialState, connected, onClose, onUpdated, onOpen, onFailure }: {
  api: ApiClient; project: { project_id: string; name: string; workspace: string }; initialState: ProjectRelocationState; connected: boolean;
  onClose: () => void; onUpdated: (view: ProjectRelocationView) => void; onOpen: () => void; onFailure: (error: ApiFailure) => void;
}) {
  const active = useLabActivity(); const apiRef = useLatest(api); const failure = useLatest(onFailure); const updated = useLatest(onUpdated);
  const command = useCommand(onFailure); const commandRef = useLatest(command);
  const [state, setState] = useState(initialState); const stateRef = useLatest(state);
  const [directory, setDirectory] = useState(initialState.pending?.preview.new_workspace ?? '');
  const [preview, setPreview] = useState<ProjectRelocationPreview | null>(null);
  const [reading, setReading] = useState(false); const [previewing, setPreviewing] = useState(false); const [readError, setReadError] = useState(''); const [previewError, setPreviewError] = useState('');
  const [undoConfirmation, setUndoConfirmation] = useState(false);
  const submitted = useRef<ProjectRelocationWrite | null>(initialState.pending ? { command_id: initialState.pending.command_id, token: initialState.pending.preview.token } : null);
  const readGeneration = useRef(0); const pathId = useId(); const previewHeading = useRef<HTMLHeadingElement>(null);
  const picker = useDirectoryPicker(api, active && connected && !command.locked && !reading && !previewing, path => changeDirectory(path), onFailure);
  const view = state.pending; const pending = relocationPending(view); const frozen = !!view || !!submitted.current;
  const locked = command.locked || reading || previewing || picker.pending;
  const shownPreview = view?.preview ?? preview;
  useLabWork('尚未确认的项目目录预览', 'draft', !!preview || !!directory.trim() && !view);
  useEffect(() => {
    if (!active || !connected) { setReading(false); return; }
    const controller = new AbortController(); void readState(controller.signal).catch(() => undefined);
    return () => { readGeneration.current += 1; controller.abort(); };
  }, [api, project.project_id, active, connected]);

  function verifyView(next: ProjectRelocationView, expectedCommand?: string | null, expectedToken?: string | null) {
    if (next.project.project_id !== project.project_id || next.preview.project_id !== project.project_id || expectedCommand && next.command_id !== expectedCommand || expectedToken && next.preview.token !== expectedToken) throw new ApiError('relocation_scope_mismatch', '返回的目录记录与本次项目或原命令不一致，请重新读取。', 409);
  }
  function adopt(next: ProjectRelocationView) {
    submitted.current = { command_id: next.command_id, token: next.preview.token }; setDirectory(next.preview.new_workspace); setPreview(null); setUndoConfirmation(false);
    setState(current => ({ ...current, pending: next, ...(settled(next) ? {} : { available: false, blocker: null }) }));
    if (settled(next)) updated.current(next);
  }
  async function readState(signal?: AbortSignal) {
    if (!active || !connected || commandRef.current.busy || previewing || picker.pending) return;
    const generation = ++readGeneration.current; const expected = submitted.current; const expectedCommand = expected?.command_id ?? stateRef.current.pending?.command_id;
    setReading(true); setReadError('');
    try {
      let next: ProjectRelocationState;
      try { next = await apiRef.current.projectRelocation(project.project_id, expectedCommand, signal); }
      catch (failed) {
        if (!expectedCommand || asApiError(failed).status !== 404 || commandRef.current.uncertain) throw failed;
        // A definitively rejected command with no registry operation has no binding changes to recover.
        submitted.current = null; setPreview(null); commandRef.current.clear();
        next = await apiRef.current.projectRelocation(project.project_id, undefined, signal);
      }
      if (next.pending) verifyView(next.pending, submitted.current ? expectedCommand : undefined, submitted.current ? expected?.token : undefined);
      else if (submitted.current) throw new ApiError('relocation_receipt_missing', '没有读取到原目录命令的结果。已保留原请求，请重试或重新核对。', 409);
      if (generation !== readGeneration.current) return;
      if (next.pending) {
        if (!commandRef.current.confirmResult(next.pending)) { adopt(next.pending); commandRef.current.clear(); }
      } else if (!commandRef.current.uncertain) commandRef.current.clear();
      setState(next);
    } catch (failed) { if (generation === readGeneration.current) { const next = asApiError(failed); setReadError(next.message); failure.current(next); } throw failed; }
    finally { if (generation === readGeneration.current) setReading(false); }
  }
  function changeDirectory(value: string) { if (frozen || command.locked || previewing) return; setDirectory(value); setPreview(null); setPreviewError(''); }
  async function previewDirectory() {
    if (!active || !connected || locked || frozen || !state.available) return;
    const path = directory.trim(); if (!path || /[\u0000-\u001f\u007f]/.test(path)) { setPreviewError(PATH_INVALID); return; }
    setPreviewing(true); setPreviewError(''); setPreview(null);
    try {
      const next = await apiRef.current.previewProjectRelocation(project.project_id, { new_workspace: path });
      if (next.project_id !== project.project_id) throw new ApiError('relocation_scope_mismatch', '目录预览不属于当前项目，请重新读取。', 409);
      setPreview(next); window.requestAnimationFrame(() => previewHeading.current?.focus({ preventScroll: true }));
    } catch (failed) { const next = asApiError(failed); setPreviewError(next.message); onFailure(next); }
    finally { setPreviewing(false); }
  }
  function apply() {
    if (!active || !connected || locked || view?.status === 'rolling_back' || view && settled(view)) return;
    const original = submitted.current;
    if (!original && (!preview || !state.available)) return;
    const body = original ?? { command_id: newId('command'), token: preview!.token }; submitted.current = body;
    command.execute(async () => { const next = await apiRef.current.relocateProject(project.project_id, body); verifyView(next, body.command_id, body.token); return next; }, adopt);
  }
  function undo() {
    if (!active || !connected || locked || !view || !pending || view.status === 'prepared' && !undoConfirmation) return;
    const body = { command_id: view.command_id }; const token = view.preview.token;
    command.execute(async () => { const next = await apiRef.current.undoProjectRelocation(project.project_id, body); verifyView(next, body.command_id, token); return next; }, adopt);
  }

  return <Modal title={view ? LABEL[view.status] : '重新定位项目目录'} subtitle={project.name} onClose={onClose} closeDisabled={locked} className="project-relocation-modal">
    <div className="modal-body project-relocation-body">
      <header><p>{view ? '继续原目录操作，或核对已保存的结果。' : '选择项目现在所在的目录，接回原项目和登记对话。'}</p><IconButton size="sm" label="读取目录操作状态" icon={<RefreshCw size={16}/>} busy={reading} disabled={!active || !connected || command.busy || previewing || picker.pending} onClick={() => void readState().catch(() => undefined)}/></header>
      {!connected && <Notice compact tone="warning">连接恢复后可继续原目录操作，当前路径与请求保留。</Notice>}
      {reading && <InlineLoading>正在读取项目目录状态…</InlineLoading>}{readError && <ErrorNotice compact tone="error" role="alert" summary="目录状态读取失败，请重试。" detail={readError}/>}
      {view && <StatusChip tone={view.status === 'completed' ? 'green' : view.status === 'rolled_back' ? 'neutral' : 'amber'}>{LABEL[view.status]}</StatusChip>}
      {!frozen && <><div className="field"><label htmlFor={pathId}>项目当前目录</label><div className="project-relocation-path"><input id={pathId} value={directory} autoComplete="off" spellCheck={false} disabled={locked || !state.available} onChange={event => changeDirectory(event.target.value)} placeholder="选择已移动项目所在的目录" onKeyDown={event => { if (!event.nativeEvent.isComposing && event.key === 'Enter') { event.preventDefault(); void previewDirectory(); } }}/>{picker.supported === true && <IconButton label="选择项目当前目录" icon={<FolderOpen size={16}/>} disabled={locked || !state.available} onClick={() => picker.choose('open')}/>}</div></div><Button size="sm" variant="secondary" disabled={!active || !connected || locked || !directory.trim() || !state.available} busy={previewing} onClick={() => void previewDirectory()}>预览目录更改</Button></>}
      {!view && state.blocker && <ErrorNotice compact tone="warning" summary="这个项目现在不能重新定位目录。" detail={state.blocker}/>}
      {picker.pending && (picker.error ? <ErrorNotice compact tone="info" summary="目录选择没有完成，请重试。" detail={picker.error}><Button size="sm" variant="quiet" disabled={picker.checking} onClick={picker.retry}>重试选择</Button></ErrorNotice> : <Notice compact tone="info">请在系统窗口中选择项目目录。</Notice>)}
      {!picker.pending && picker.error && <ErrorNotice compact tone="warning" summary="目录选择器没有打开，请重试或输入路径。" detail={picker.error}><Button size="sm" variant="quiet" disabled={locked || !connected} onClick={picker.retry}>重新检查</Button></ErrorNotice>}
      {previewError && <ErrorNotice compact tone="error" role="alert" summary={previewError === PATH_INVALID ? PATH_INVALID : '目录预览失败，请检查路径后重试。'} detail={previewError}/>}
      {shownPreview && <section className="project-relocation-preview" aria-label="目录登记预览"><h3 ref={previewHeading} tabIndex={-1}>目录与备份</h3><dl>
        <div><dt>原工作区</dt><dd><ConfigPath path={shownPreview.old_workspace}/></dd></div>
        <div><dt>当前工作区</dt><dd><ConfigPath path={shownPreview.new_workspace}/></dd></div>
        <div><dt>私有状态位置</dt><dd><ConfigPath path={shownPreview.private_state}/></dd></div>
        <div><dt>绑定备份位置</dt><dd><ConfigPath path={shownPreview.backup_directory}/></dd></div>
      </dl><p>{shownPreview.conversation_count} 个登记对话的 Lab 工作区绑定一起更新。项目文件沿用所选目录，原生会话保留原位置。</p>
      </section>}
      {view?.status === 'prepared' && <Notice compact tone="warning">原确认已保存，目录登记尚未全部完成。重试继续同一命令；回退恢复本次已备份的 Lab 绑定。</Notice>}
      {view?.status === 'rolling_back' && <Notice compact tone="warning">原操作已转为回退，请继续原回退直到登记和绑定恢复。</Notice>}
      {undoConfirmation && view?.status === 'prepared' && <Notice compact tone="warning"><p>回退这次尚未完成的目录登记，恢复原 Lab 绑定。</p><div className="button-row"><Button size="sm" variant="danger-quiet" disabled={!active || !connected || locked} onClick={undo}>确认回退</Button><Button size="sm" variant="quiet" disabled={locked} onClick={() => setUndoConfirmation(false)}>保留操作</Button></div></Notice>}
      <CommandNotice command={command} connected={active && connected} onReview={readState}/><CommandAuthentication error={command.error}/>
    </div>
    <footer className="modal-footer"><Button variant="secondary" onClick={onClose} disabled={locked}>{pending ? '稍后处理' : '关闭'}</Button>
      {view?.status === 'prepared' && !undoConfirmation && <Button variant="danger-quiet" icon={<RotateCcw size={14}/>} disabled={!active || !connected || locked} onClick={() => setUndoConfirmation(true)}>回退原目录登记</Button>}
      {view?.status === 'rolling_back' ? <Button disabled={!active || !connected || locked} busy={command.busy} onClick={undo}>继续原回退</Button>
        : view?.status === 'completed' ? <Button disabled={!active || !connected || locked} onClick={onOpen}>进入项目</Button>
        : view?.status !== 'rolled_back' && <Button disabled={!active || !connected || locked || !submitted.current && (!preview || !state.available)} busy={command.busy} onClick={apply}>{submitted.current ? '重试原重定位' : '确认重新定位'}</Button>}
    </footer>
  </Modal>;
}
