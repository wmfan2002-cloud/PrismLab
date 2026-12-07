import { useEffect, useState } from 'react';
import { ArrowDownToLine, RefreshCw } from 'lucide-react';
import { Button, IconButton, InlineLoading } from '../ui';
import { asConfigError, type AgentConfigApi } from './api';
import { ErrorNotice } from './ErrorNotice';
import { ConfigPath } from './ConfigPath';
import { PROTOCOL } from './labels';
import type { NativeChannelDraft, NativeChannelDrafts } from './types';

/** Public configuration fields become a channel draft only after the user adopts one; keys remain write-only. */
export default function NativeChannelDraftPicker({ api, sources, initialRuntime, connected, disabled, onAdopt }: {
  api: AgentConfigApi; sources: { runtime: string; name: string }[]; initialRuntime?: string; connected: boolean; disabled: boolean;
  onAdopt: (draft: NativeChannelDraft) => void;
}) {
  const [open, setOpen] = useState(false); const [runtime, setRuntime] = useState(initialRuntime ?? '');
  const [value, setValue] = useState<NativeChannelDrafts | null>(null); const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [revision, setRevision] = useState(0);
  useEffect(() => {
    if (!open || !runtime || !connected) return;
    let current = true; setLoading(true); setError('');
    api.nativeChannelDrafts(runtime).then(result => { if (current) setValue(result); }).catch(failed => { if (current) setError(asConfigError(failed).message); }).finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [api, open, runtime, connected, revision]);
  const result = value?.runtime === runtime ? value : null;
  if (!sources.length) return null;
  return <details className="native-channel-draft-picker" open={open} onToggle={event => setOpen(event.currentTarget.open)}>
    <summary><ArrowDownToLine size={14}/><span>从本机配置创建</span></summary>
    <div className="native-channel-draft-source"><label>配置来源<select className="select" value={runtime} disabled={disabled} onChange={event => setRuntime(event.target.value)}><option value="">选择一个 Agent…</option>{sources.map(source => <option key={source.runtime} value={source.runtime}>{source.name}</option>)}</select></label><IconButton size="sm" label="重新读取" icon={<RefreshCw size={16}/>} disabled={!connected || !runtime || loading || disabled} busy={loading} onClick={() => setRevision(value => value + 1)}/></div>
    {loading && !result && <InlineLoading>正在读取本机配置…</InlineLoading>}
    {error && <ErrorNotice compact tone="warning" summary="无法读取本机配置，请重试。" detail={error}/>}
    {result && <><div className="native-channel-draft-list">{result.drafts.map(draft => <article key={draft.source_id}><div><strong>{draft.name}</strong><small>{PROTOCOL[draft.protocol]} · {draft.models.length} 个模型</small><code>{draft.base_url}</code>{draft.default_model && <small>默认模型 · {draft.default_model}</small>}</div><Button size="sm" disabled={disabled || loading} onClick={() => { onAdopt(draft); setOpen(false); }}>采用</Button></article>)}</div>{!loading && !result.drafts.length && <p className="choice-help">这份配置没有可用的渠道字段。</p>}{result.notices.map((notice, index) => <p key={index} className="choice-help">{notice}</p>)}<details className="native-channel-draft-paths"><summary>配置位置</summary><ConfigPath path={result.target_path}/>{result.additional_paths.map(path => <ConfigPath key={path} path={path}/>)}</details></>}
  </details>;
}
