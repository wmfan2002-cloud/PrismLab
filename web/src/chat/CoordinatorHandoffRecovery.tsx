import { useState } from 'react';
import { ApiClient, type ApiError } from '../api';
import { Modal } from '../ui';
import { HandoffPreviewContent } from './CoordinatorHandoff';
import CommandAuthentication from './CommandAuthentication';
import CommandNotice from './CommandNotice';
import { useCommand, useLatest } from './useCommand';
import type { AgentInstance, ProjectSnapshot } from './types';

export default function CoordinatorHandoffRecovery({ api, project, instances, connected, onClose, onSaved, onFailure }: {
  api: ApiClient; project: ProjectSnapshot; instances: AgentInstance[]; connected: boolean; onClose: () => void; onSaved: (project: ProjectSnapshot) => void; onFailure: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const [original] = useState(project.handoff_recovery);
  const sameRequest = project.handoff_pending && original?.command_id === project.handoff_recovery?.command_id;
  const canCheckSession = !command.busy && sameRequest && project.recovery_items.some(item => item.role === 'coordinator' && item.instance_id === original?.handoff?.expected_preview.from?.instance_id);
  function retry() {
    if (!connected || command.locked || !sameRequest || !original?.handoff) return;
    command.execute(() => apiRef.current.selectCoordinator(project.project_id, original), onSaved);
  }
  return <Modal title="恢复主控交接" onClose={onClose} closeDisabled={command.locked && !canCheckSession} wide><div className="modal-body">
    <p className="notice warning">原交接尚未完成，新派发已暂停。重试只继续原请求，不调用模型。</p>
    {original?.handoff && <HandoffPreviewContent preview={original.handoff.expected_preview} instances={instances} note={original.handoff.note} onNoteChange={() => undefined} disabled/>}
    {!!project.recovery_items.length && <p className="choice-help">若原主控进程仍待核对，请先在右栏核对，确认结束后再重试原交接。</p>}
    {!sameRequest && <p className="notice warning">此请求已不再等待恢复，请关闭后查看主控状态。</p>}
    <CommandNotice command={command} connected={connected || command.uncertain}/><CommandAuthentication error={command.error}/>
    {canCheckSession && <button className="button secondary" onClick={onClose}>核对原生会话</button>}
    </div><footer className="modal-footer"><button className="button secondary" onClick={onClose} disabled={command.locked && !canCheckSession}>返回</button><button className="button primary" onClick={retry} disabled={!connected || command.locked || !sameRequest || !original?.handoff}>{command.busy ? '正在恢复…' : '重试原交接'}</button></footer></Modal>;
}
