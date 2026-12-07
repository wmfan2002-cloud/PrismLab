import { useState } from 'react';
import { ApiClient, newId, type ApiError, type CommandResponse, type TaskDetail } from '../api';
import { Modal } from '../ui';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import { useCommand, useLatest } from '../chat/useCommand';
import TechnicalDetails from '../chat/TechnicalDetails';
import { SelectionFacts } from './ExecutionFacts';

export default function AuthorizationRevokeDialog({ api, task, connected, onClose, onSaved, onFailure }: {
  api: ApiClient; task: TaskDetail; connected: boolean;
  onClose: () => void; onSaved: (response: CommandResponse) => void; onFailure: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const [base, setBase] = useState(task); const [latest, setLatest] = useState<TaskDetail | null>(null);
  const [authorizationId, setAuthorizationId] = useState(task.governed_authorizations?.find(item => !item.consumed_by && !item.revoked)?.authorization_id ?? '');
  const [reason, setReason] = useState(''); const pending = base.governed_authorizations?.filter(item => !item.consumed_by && !item.revoked) ?? [];
  const selected = pending.find(item => item.authorization_id === authorizationId);
  function save() {
    if (!connected || command.locked || command.conflict || latest || !selected || !reason.trim()) return;
    const body = { command_id: newId('command'), expected_version: base.version, reason: reason.trim() };
    command.execute(() => apiRef.current.revokeGovernedAuthorization(base.id, selected.authorization_id, body), onSaved);
  }
  return <Modal title="撤回未派发授权" className="execution-dialog" onClose={onClose} closeDisabled={command.locked} wide><form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}><div className="modal-body">
    <p className="form-intro">撤回后需重新预览并批准，任务要求、既有运行与产物保留。</p>
    <fieldset className="form-fields" disabled={command.locked}><label className="field">待撤回授权<select value={selected ? authorizationId : ''} onChange={event => setAuthorizationId(event.target.value)}><option value="">请选择授权</option>{pending.map(item => <option key={item.authorization_id} value={item.authorization_id}>要求 r{item.revision} · {item.selection.instance.label} · 实例 v{item.selection.instance.version}</option>)}</select></label>
      {selected && <><SelectionFacts value={selected.selection}/><TechnicalDetails values={{ '授权 ID': selected.authorization_id }}/></>}
      <label className="field">撤回原因<textarea required rows={3} value={reason} onChange={event => setReason(event.target.value)}/></label>
    </fieldset>
    {!selected && <p className="notice warning">没有可撤回的未派发授权；已派发的授权不在此入口撤回。</p>}
    <CommandNotice command={command} connected={connected || command.uncertain} onReview={async () => setLatest(await apiRef.current.task(base.id))}/><CommandAuthentication error={command.error}/>
    {latest && <section className="conflict-review panel sunken"><h3>当前授权状态 · 任务版本 {latest.version}</h3>{latest.governed_authorizations?.filter(item => item.authorization_id === authorizationId).map(item => <p key={item.authorization_id}>{item.selection.instance.label} · {item.revoked ? '已撤回' : item.consumed_by ? '已派发，不可撤回' : '未派发'}</p>)}<button type="button" className="button secondary" onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前编辑</button></section>}
    </div><footer className="modal-footer"><button type="button" className="button secondary" disabled={command.locked} onClick={onClose}>返回</button><button className="button primary" disabled={!connected || command.locked || command.conflict || !!latest || !selected || !reason.trim()}>{command.busy ? '正在撤回…' : '确认撤回'}</button></footer></form></Modal>;
}
