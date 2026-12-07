import { useEffect, useRef, useState } from 'react';
import { ApiClient, newId, type ApiError } from '../api';
import { Modal } from '../ui';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import DefinitionEditor from './DefinitionEditor';
import DefinitionView from './DefinitionView';
import { definitionIssues, newDefinition, normalizeDefinition, type DefinitionIssue } from './definition';
import type { TemplateView } from './types';

export type ConnectionHelpProps = { connected: boolean; authenticationRequired: boolean; onRefresh: () => Promise<void>; onReconnect: (token: string) => void };
export function ConnectionHelp({ connected, authenticationRequired, onRefresh, onReconnect }: ConnectionHelpProps) {
  const [token, setToken] = useState('');
  if (connected) return null;
  return <div className="notice warning"><div><strong>连接中断，填写内容已保留</strong>{authenticationRequired ? <div className="inline-connect"><label className="field">启动密钥<input type="password" autoComplete="off" value={token} onChange={event => setToken(event.target.value)}/></label><button type="button" className="button secondary" disabled={!token.trim()} onClick={() => { onReconnect(token.trim()); setToken(''); }}>重新连接</button></div> : <button type="button" className="text-button" onClick={() => void onRefresh()}>重新检查连接</button>}</div></div>;
}

export default function TemplateEditor({ api, initial, onClose, onSaved, onFailure, ...connection }: ConnectionHelpProps & { api: ApiClient; initial?: TemplateView; onClose: () => void; onSaved: (value: TemplateView) => void; onFailure: (error: ApiError) => void }) {
  const apiRef = useLatest(api); const command = useCommand(onFailure);
  const [base, setBase] = useState(initial); const [value, setValue] = useState(() => initial?.definition ?? newDefinition());
  const [issue, setIssue] = useState<DefinitionIssue | null>(null); const [latest, setLatest] = useState<TemplateView | null>(null);
  const conflictHeading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { if (latest) conflictHeading.current?.focus(); }, [latest]);
  function save() {
    if (!connection.connected || command.locked || command.conflict || base?.builtin) return;
    const invalid = definitionIssues(value)[0] ?? null; setIssue(invalid); if (invalid) return;
    const definition = normalizeDefinition(value);
    if (base) { const body = { command_id: newId('command'), expected_version: base.version, definition }; command.execute(() => apiRef.current.updateTemplate(base.template_id, body), onSaved); }
    else { const body = { command_id: newId('command'), template_id: newId('template'), definition, copied_from: null }; command.execute(() => apiRef.current.createTemplate(body), onSaved); }
  }
  return <Modal title={base ? '编辑可复用模板' : '创建可复用模板'} className="customization-modal" onClose={onClose} closeDisabled={command.locked}><form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}><div className="modal-body"><p className="form-intro">保存逻辑角色、步骤和配置意图。使用时再映射当前项目的实例；保存模板不会生成任务或授权执行。</p>{base && <p className="template-version">基于模板 v{base.version} · 保存后新增版本，已有计划与运行不变</p>}
    <DefinitionEditor api={api} value={value} onChange={next => { setValue(next); setIssue(null); }} issue={issue} disabled={command.locked || !!base?.builtin}/>
    <CommandNotice command={command} connected={connection.connected} onReview={base ? async () => setLatest(await apiRef.current.template(base.template_id)) : undefined}/>
    {latest && <section className="conflict-review panel sunken"><h3 ref={conflictHeading} tabIndex={-1}>最新模板 v{latest.version} · {latest.definition.name}</h3><p>{latest.definition.description}</p><DefinitionView value={latest.definition}/><button type="button" className="button secondary" onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前编辑</button></section>}
    <ConnectionHelp {...connection}/></div><footer className="modal-footer"><button type="button" className="button secondary" onClick={onClose} disabled={command.locked}>返回</button><button className="button primary" disabled={!connection.connected || command.locked || command.conflict || !!latest || !!base?.builtin}>{command.busy ? '正在保存…' : base ? '保存新模板版本' : '创建模板'}</button></footer></form></Modal>;
}

export function CopyTemplateDialog({ api, source, onClose, onSaved, onFailure, ...connection }: ConnectionHelpProps & { api: ApiClient; source: TemplateView; onClose: () => void; onSaved: (value: TemplateView) => void; onFailure: (error: ApiError) => void }) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const [name, setName] = useState(`${source.definition.name} · 副本`); const [base, setBase] = useState(source);
  function copy() { if (!connection.connected || command.locked || command.conflict || !name.trim()) return; const body = { command_id: newId('command'), expected_version: base.version, new_template_id: newId('template'), name: name.trim() }; command.execute(() => apiRef.current.copyTemplate(base.template_id, body), onSaved); }
  return <Modal title="复制模板" onClose={onClose} closeDisabled={command.locked}><form className="editor-form" onSubmit={event => { event.preventDefault(); copy(); }}><div className="modal-body"><p className="form-intro">复制 {base.definition.name} v{base.version}，继续编辑自己的版本。</p><label className="field">新模板名称<input data-autofocus value={name} onChange={event => setName(event.target.value)} disabled={command.locked}/></label><CommandNotice command={command} connected={connection.connected} onReview={async () => setBase(await apiRef.current.template(base.template_id))}/><ConnectionHelp {...connection}/></div><footer className="modal-footer"><button type="button" className="button secondary" disabled={command.locked} onClick={onClose}>返回</button><button className="button primary" disabled={!connection.connected || command.locked || command.conflict || !name.trim()}>复制并编辑</button></footer></form></Modal>;
}
