import { useEffect, useState } from 'react';
import { ArrowLeft, FlaskConical, RefreshCw } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError } from '../api';
import { Button, Field, IconButton, InlineLoading, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import type { EditorState } from './MaterialEditor';
import type { ExperimentLedgerList } from './ExperimentLedgerTypes';
import { formatMaterialTime, materialRef } from './presentation';
import type { MaterialRef, MaterialView } from './types';

export default function ExperimentLedgerShelf({ api, projectId, connected, onBack, onOpen, onSaved, onFailure, onStateChange }: {
  api: ApiClient; projectId: string; connected: boolean; onBack: () => void; onOpen: (reference: MaterialRef) => void;
  onSaved: (material: MaterialView) => void; onFailure: (error: ApiError) => void; onStateChange: (value: EditorState) => void;
}) {
  const [data, setData] = useState<ExperimentLedgerList | null>(null); const [error, setError] = useState(''); const [loading, setLoading] = useState(false); const [retry, setRetry] = useState(0);
  const [creating, setCreating] = useState(false); const [title, setTitle] = useState(''); const [issue, setIssue] = useState('');
  const command = useCommand(onFailure); const apiRef = useLatest(api); const failure = useLatest(onFailure);
  useEffect(() => { onStateChange({ dirty: creating && !!title, locked: command.locked }); return () => onStateChange({ dirty: false, locked: false }); }, [creating, title, command.locked, onStateChange]);
  useEffect(() => {
    if (!connected) return;
    let active = true; setLoading(true); setError('');
    api.experimentLedger(projectId).list().then(value => { if (active) setData(value); }).catch(failed => { if (active) { const next = asApiError(failed); setError(next.message); failure.current(next); } }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [api, projectId, connected, retry, failure]);
  function create() {
    if (!connected || command.locked) return;
    if (!title.trim() || Array.from(title).length > 200 || new TextEncoder().encode(title).length > 800) { setIssue('请填写最多200个字符的台账标题。'); return; }
    const body = { command_id: newId('ledger-create'), material_id: newId('material'), title };
    const client = apiRef.current.experimentLedger(projectId);
    command.execute(() => client.create(body), value => { setCreating(false); setTitle(''); onSaved(value); });
  }
  return <section className="experiment-ledger-shelf"><header className="material-pane-header"><IconButton label="返回资料列表" icon={<ArrowLeft size={16}/>} disabled={command.locked} onClick={onBack}/><h3>实验台账</h3><Button size="sm" variant="primary" disabled={!connected || command.locked} onClick={() => setCreating(true)}>新建台账</Button></header><div className="experiment-ledger-shelf-body"><p className="choice-help">执行者提出结果，项目助手或用户采纳后生成新版本。</p>
    {loading && !data && <InlineLoading>正在读取实验台账…</InlineLoading>}
    {error && <ErrorNotice compact tone="error" role="alert" summary="实验台账读取失败，请重试。" detail={error}><Button size="sm" disabled={!connected || loading || command.locked} icon={<RefreshCw size={14}/>} onClick={() => setRetry(value => value + 1)}>重新读取</Button></ErrorNotice>}
    {creating && <form className="experiment-ledger-form" noValidate onSubmit={event => { event.preventDefault(); create(); }}><h4>新建空台账</h4><Field label="台账标题"><input data-autofocus value={title} disabled={command.locked} onChange={event => { setTitle(event.target.value); setIssue(''); }} placeholder="例如：检索方法对照"/></Field>{issue && <Notice compact tone="error" role="alert">{issue}</Notice>}<CommandNotice command={command} connected={connected}/><div className="experiment-ledger-actions"><Button size="sm" disabled={command.locked} onClick={() => { setCreating(false); setTitle(''); command.clear(); }}>取消创建</Button><Button size="sm" type="submit" variant="primary" busy={command.busy} disabled={!connected || command.locked}>确认创建台账</Button></div></form>}
    {data && !data.items.length && !creating && <p className="experiment-ledger-empty">还没有实验台账。</p>}
    <ul>{data?.items.map(material => <li key={material.material_id}><button type="button" disabled={command.locked || creating} onClick={() => onOpen(materialRef(material))}><FlaskConical size={18}/><span><strong>{material.title}</strong><small>保存 v{material.version} · {formatMaterialTime(material.created_at_ms)}</small></span></button></li>)}</ul>
    {!!data?.pending.length && <section><h4>待完成的保存回执</h4>{data.pending.map(pending => <Notice key={pending.command_id} compact tone="warning">{pending.title} · {pending.action === 'create' ? '创建' : '采纳'}尚未完成。<Button size="sm" disabled={!connected || command.locked || creating} onClick={() => { const client = apiRef.current.experimentLedger(projectId); command.execute(() => client.resume(pending.command_id), onSaved); }}>继续原保存</Button></Notice>)}<CommandNotice command={command} connected={connected}/></section>}
  </div></section>;
}
