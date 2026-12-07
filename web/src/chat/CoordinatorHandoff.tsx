import { useEffect, useRef, useState, type ReactNode } from 'react';
import { ApiClient, ApiError, asApiError, newId } from '../api';
import { Notice, STATUS, errorDetail } from '../ui';
import { ContextSurface } from '../ui/ContextSurface';
import { instanceName } from './labels';
import CommandAuthentication from './CommandAuthentication';
import CommandNotice from './CommandNotice';
import CoordinatorHandoffReview from './CoordinatorHandoffReview';
import { useLatest, type CommandState } from './useCommand';
import type { AgentInstance, CoordinatorPreview, CoordinatorSelection, CoordinatorWrite, ProjectSnapshot } from './types';

/** Same members regardless of order. */
export function sameMembers(left: readonly string[], right: readonly string[]) {
  return left.length === right.length && left.every(id => right.includes(id));
}
/**
 * Keeping coordinator and mode while changing only the executors is a roster edit: the server allows it unless input
 * the coordinator has not finished with (or a pending handoff) remains (`edit_executors`, `roster_lock_reason`).
 */
export function rosterEdit(project: ProjectSnapshot, selection: CoordinatorSelection) {
  return selection.instance_id === (project.coordinator?.instance_id ?? null) && selection.mode === project.mode
    && !sameMembers(selection.executor_ids, project.executor_ids);
}

/** `readError` holds either this fixed sentence or the raw read failure (`errorDetail`), shown behind 「详情」. */
const SELECTION_STALE = '助手配置或连接已变化，请返回选择页重新核对。';
export function HandoffReadError({ text }: { text: string }) {
  if (!text) return null;
  return <Notice tone="error" role="alert" detail={text}>{text === SELECTION_STALE ? text : '交接预览读取失败，请重试。'}</Notice>;
}

export function useCoordinatorSelection({ api, project, connected, command, onSaved, onFailure, onLeaveForRecovery }: {
  api: ApiClient; project: ProjectSnapshot; connected: boolean; command: CommandState; onSaved: (project: ProjectSnapshot) => void; onFailure: (error: ApiError) => void; onLeaveForRecovery: () => void;
}) {
  const apiRef = useLatest(api); const generation = useRef(0); const [reading, setReading] = useState(false); const [readError, setReadError] = useState('');
  const [preview, setPreview] = useState<CoordinatorPreview | null>(null); const [note, setNote] = useState('');
  const [submitted, setSubmitted] = useState<CoordinatorWrite | null>(null);
  const previewValidity = useRef<(() => boolean) | undefined>(undefined);
  useEffect(() => () => { generation.current++; }, []);
  function commit(selection: CoordinatorSelection, expectedVersion: string, reviewed?: CoordinatorPreview) {
    const body: CoordinatorWrite = { ...selection, command_id: newId('command'), expected_version: expectedVersion, ...(reviewed?.requires_handoff ? { handoff: { expected_preview: reviewed, note: note.trim() } } : {}) };
    if (body.handoff) setSubmitted(body);
    command.execute(() => apiRef.current.selectCoordinator(project.project_id, body), onSaved);
  }
  function valid(validity?: () => boolean) {
    if (!validity || validity()) return true;
    setReadError(SELECTION_STALE); return false;
  }
  async function read(selection: CoordinatorSelection, showReview: boolean, validity?: () => boolean) {
    if (!connected || command.locked || reading) return;
    if (!valid(validity)) return;
    const current = ++generation.current; const client = apiRef.current; setReading(true); setReadError('');
    try {
      const next = await client.previewCoordinator(project.project_id, selection);
      if (current !== generation.current || client !== apiRef.current) return;
      if (!valid(validity)) return;
      if (showReview || next.requires_handoff || next.blockers.length) { previewValidity.current = validity; setPreview(next); command.clear(); }
      else commit(selection, next.version);
    } catch (error) { if (current === generation.current && valid(validity)) { setReadError(errorDetail(error)); onFailure(asApiError(error)); } }
    finally { if (current === generation.current) setReading(false); }
  }
  function prepare(selection: CoordinatorSelection, options?: { refresh?: boolean; isCurrent?: () => boolean }) {
    if (!connected || command.locked || command.conflict || reading) return;
    if (!valid(options?.isCurrent)) return;
    setReadError('');
    if (options?.refresh) {
      const commandId = newId('command');
      let latestVersion: string | null = null;
      command.execute(async () => {
        if (!latestVersion) {
          const fresh = await apiRef.current.project(project.project_id);
          if (!valid(options.isCurrent)) throw new ApiError('selection_stale', '助手配置或连接已变化，请重新选择。', 409);
          latestVersion = fresh.version;
        }
        return apiRef.current.selectCoordinator(project.project_id, {
          ...selection,
          command_id: commandId,
          expected_version: latestVersion,
        });
      }, onSaved);
      return;
    }
    commit(selection, project.version);
  }
  function reread() { if (preview) void read({ instance_id: preview.to?.instance_id ?? null, executor_ids: preview.executor_ids, mode: preview.mode }, true, previewValidity.current); }
  const noteValid = new TextEncoder().encode(note).length <= 16384;
  function confirm() {
    if (!preview || !connected || reading || readError || command.locked || command.conflict || preview.blockers.length || !noteValid) return;
    if (!valid(previewValidity.current)) return;
    commit({ instance_id: preview.to?.instance_id ?? null, executor_ids: preview.executor_ids, mode: preview.mode }, preview.version, preview);
  }
  const canLeaveForRecovery = !command.busy && !!submitted?.handoff && project.handoff_pending === true && project.handoff_recovery?.command_id === submitted.command_id
    && project.recovery_items.some(item => item.role === 'coordinator' && item.instance_id === submitted.handoff?.expected_preview.from?.instance_id);
  return { reading, readError, preview, note, noteValid, setNote, prepare, reread, confirm, canLeaveForRecovery, leaveForRecovery: onLeaveForRecovery, back: () => { if (!command.locked && !reading) { previewValidity.current = undefined; setPreview(null); setReadError(''); command.clear(); } } };
}

export function HandoffPreviewContent({ preview, instances, note, onNoteChange, disabled }: { preview: CoordinatorPreview; instances: AgentInstance[]; note: string; onNoteChange: (value: string) => void; disabled: boolean }) {
  const effects = { revoke_authorization: '撤回尚未使用的授权，后续执行需重新授权', withdraw_dispatch: '撤回尚未开工的派发，保留原运行记录' };
  const unchanged = preview.tasks.filter(task => !task.transfer);
  const executorLabels = preview.executor_ids.map(id => instanceName(instances, id));
  return <><CoordinatorHandoffReview previousCoordinator={preview.from?.label ?? '不设主控 · 用户直接操作'} nextCoordinator={preview.to?.label ?? '不设主控 · 用户直接操作'}
      selectionSummary={`控制模式：${preview.mode === 'fine' ? '精细模式' : '自动模式'} · 执行者：${executorLabels.join('、') || '未选择'}`}
      tasks={preview.tasks.filter(task => task.transfer).map(task => ({ id: task.task_id, title: task.title, revision: task.revision, statusLabel: STATUS[task.status].label, effects: [...new Set(task.actions.flatMap(action => action.kind === 'rebind' ? [] : [effects[action.kind]]))] }))}
      blockers={preview.blockers.map(item => ({ message: item.detail, detail: item.task_id ? preview.tasks.find(task => task.task_id === item.task_id)?.title || '关联任务名称未记录' : undefined, identifiers: { '任务 ID': item.task_id, '运行 ID': item.run_id } }))}
      summary={preview.summary} note={note} onNoteChange={onNoteChange} disabled={disabled}/>
    {unchanged.length > 0 && <details className="handoff-preserved"><summary>另有 {unchanged.length} 项任务保留原归属</summary><ul>{unchanged.map(task => <li key={task.task_id}>{task.title} · r{task.revision} · {STATUS[task.status].label}</li>)}</ul></details>}
  </>;
}
export default function CoordinatorHandoff({ selection, instances, command, connected, setupProgress, embedded = false }: { selection: ReturnType<typeof useCoordinatorSelection>; instances: AgentInstance[]; command: CommandState; connected: boolean; setupProgress?: ReactNode; embedded?: boolean }) {
  const preview = selection.preview!;
  const previewStart = useRef<HTMLDivElement>(null);
  useEffect(() => { previewStart.current?.focus(); }, [preview]);
  return <ContextSurface embedded={embedded} title={preview.requires_handoff ? '确认主控交接' : '核对主控选择'} subtitle={setupProgress} onClose={selection.canLeaveForRecovery ? selection.leaveForRecovery : selection.back} closeDisabled={(command.locked && !selection.canLeaveForRecovery) || selection.reading} wide><div className="modal-body">
    <div ref={previewStart} tabIndex={-1}><HandoffPreviewContent preview={preview} instances={instances} note={selection.note} onNoteChange={selection.setNote} disabled={command.locked || selection.reading}/></div>
    {!selection.noteValid && <p className="notice error" role="alert">交接补充过长（最多 16 KiB），请缩短后重试。</p>}
    <HandoffReadError text={selection.readError}/>
    <CommandNotice command={command} connected={connected || command.uncertain}/><CommandAuthentication error={command.error}/>
    {selection.canLeaveForRecovery && <div className="notice warning"><div><p>原交接请求已保存。请先核对原主控的原生会话，再从“主控交接待恢复”继续。</p><button className="button secondary" onClick={selection.leaveForRecovery}>核对原生会话</button></div></div>}
    {(preview.blockers.length > 0 || command.conflict || selection.readError) && <button className="button secondary" disabled={!connected || command.locked || selection.reading} onClick={selection.reread}>{selection.reading ? '正在读取…' : '重新预览'}</button>}
    </div><footer className="modal-footer"><button className="button secondary" disabled={command.locked || selection.reading} onClick={selection.back}>返回选择</button><button className="button primary" disabled={!connected || command.locked || command.conflict || selection.reading || !!selection.readError || !!preview.blockers.length || !selection.noteValid} onClick={selection.confirm}>{command.busy ? '正在保存…' : preview.requires_handoff ? '确认更换主控' : '保存协作选择'}</button></footer></ContextSurface>;
}
