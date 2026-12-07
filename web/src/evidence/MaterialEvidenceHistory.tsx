import { useEffect, useRef, useState } from 'react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { Button, InlineLoading, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useEvidenceContext } from './context';
import { evidenceLocationLabel, type PreparedEvidence } from './types';

/** Prepared server facts are distinct from a delivered message or an adopted task input. */
export default function MaterialEvidenceHistory({ api, projectId, materialId, version, connected }: {
  api: ApiClient; projectId: string; materialId: string; version: string; connected: boolean;
}) {
  const context = useEvidenceContext(); const scope = JSON.stringify([projectId, api.conversationId, materialId, version]);
  const [open, setOpen] = useState(false); const [items, setItems] = useState<PreparedEvidence[]>([]);
  const [next, setNext] = useState<string | null>(null); const [loaded, setLoaded] = useState(false);
  const [pending, setPending] = useState(false); const [error, setError] = useState('');
  const generation = useRef(0); const abort = useRef<AbortController | null>(null);
  useEffect(() => { generation.current++; abort.current?.abort(); setItems([]); setNext(null); setOpen(false); setLoaded(false); setPending(false); setError(''); return () => { generation.current++; abort.current?.abort(); }; }, [scope]);
  async function read(after?: string | null) {
    if (!connected || pending) return;
    abort.current?.abort(); const controller = new AbortController(); abort.current = controller; const current = ++generation.current;
    setPending(true); setError('');
    try {
      const page = await api.materialEvidenceHistory(projectId, materialId, version, after, controller.signal);
      if (generation.current !== current) return;
      const conversation = context?.owner.conversation_id ?? api.conversationId;
      if (page.items.some(item => item.owner.project_id !== projectId || (conversation && item.owner.conversation_id !== conversation) || item.reference.owner.project_id !== item.owner.project_id || item.reference.owner.conversation_id !== item.owner.conversation_id || item.reference.material.material_id !== materialId || item.reference.material.version !== version)) throw new ApiError('evidence_scope_mismatch', '返回记录不属于当前资料版本，请重新读取。', 409);
      setItems(previous => after ? [...previous, ...page.items.filter(item => !previous.some(saved => saved.evidence_id === item.evidence_id))] : page.items); setNext(page.next_after); setLoaded(true);
    } catch (failed) { if (generation.current === current) setError(asApiError(failed).message); }
    finally { if (generation.current === current) setPending(false); }
  }
  return <section className="material-evidence-history" aria-label="Agent 取证记录">
    <Button size="sm" variant="quiet" aria-expanded={open} onClick={() => { if (open) { generation.current++; abort.current?.abort(); setPending(false); setOpen(false); } else { setOpen(true); if (!loaded) void read(); } }}>Agent 取证记录{loaded && items.length > 0 ? ` · ${items.length}${next ? '+' : ''}` : ''}</Button>
    {open && <div className="evidence-history-body">
      <p className="choice-help">这里记录服务已准备的原文片段；是否送达 Agent 尚未确认。</p>
      {(loaded || !pending) && <Button size="sm" variant="quiet" disabled={!connected || pending} onClick={() => void read()}>刷新记录</Button>}
      {error && <ErrorNotice compact tone="error" role="alert" summary="取证记录读取失败，请重试。" detail={error}><Button size="sm" disabled={!connected || pending} onClick={() => void read(items.length ? next : undefined)}>重试读取</Button></ErrorNotice>}
      {!connected && <Notice compact tone="warning">连接恢复后可继续读取记录。</Notice>}
      {pending && <InlineLoading>正在读取取证记录…</InlineLoading>}
      {loaded && !items.length && <p className="choice-help">这个版本还没有 Agent 取证记录。</p>}
      {items.length > 0 && <ul className="evidence-history-list">{items.map(item => <li key={item.evidence_id}><div><span>已准备 · 传输未知</span><Button size="sm" variant="quiet" disabled={!context} onClick={() => context?.open(item.reference)}>{evidenceLocationLabel(item.reference)}</Button></div><small>{item.instance_id}{item.task_id ? ` · 任务 ${item.task_id}` : ' · 主对话'}{item.run_id ? ` · 运行 ${item.run_id}` : ''}</small></li>)}</ul>}
      {next && <Button size="sm" disabled={!connected || pending} onClick={() => void read(next)}>继续读取记录</Button>}
    </div>}
  </section>;
}
