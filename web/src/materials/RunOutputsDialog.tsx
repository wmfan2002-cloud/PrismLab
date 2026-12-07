import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ArrowLeft, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError } from '../api';
import { Button, EmptyState, IconButton, InlineLoading, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { ContextSurface } from '../ui/ContextSurface';
import { useLatest } from '../chat/useCommand';
import { useLabActivity } from '../labActivity';
import MaterialRow from './MaterialRow';
import MaterialVersionPreview from './MaterialVersionPreview';
import { materialKey, materialRef } from './presentation';
import type { MaterialIndex, MaterialRef } from './types';

export type RunOutputsTarget = { taskId: string; runId: string; label?: string };
type Props = {
  api: ApiClient; projectId: string; target: RunOutputsTarget; connected: boolean;
  onClose: () => void; onFailure: (error: ApiError) => void; returnLabel?: string;
  embedded?: boolean; visible?: boolean; onPendingChange?: (pending: boolean) => void;
};
type Page = { items: MaterialIndex[]; total: number; after: string | null };

/** The relation endpoint, never submission prose, determines which exact versions belong to a Run. */
export default function RunOutputsDialog(props: Props) {
  return <Outputs key={JSON.stringify([props.projectId, props.api.conversationId ?? 'default', props.target.taskId, props.target.runId])} {...props}/>;
}
function Outputs({ api, projectId, target, connected: serviceConnected, onClose, onFailure, returnLabel, embedded = false, visible = true, onPendingChange }: Props) {
  const active = useLabActivity(); const connected = serviceConnected && active;
  const [page, setPage] = useState<Page | null>(null); const current = useLatest(page);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [failedMore, setFailedMore] = useState(false);
  const generation = useRef(0); const flight = useRef(false); const failure = useLatest(onFailure);
  const previousSource = useRef({ api, connected }); const revalidate = useRef(false);
  const [preview, setPreview] = useState<MaterialRef | null>(null); const opener = useRef<HTMLElement | null>(null);
  const viewport = useRef<HTMLDivElement>(null); const scroll = useRef(0); const returning = useRef(false);
  const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(false); }, [pendingChange]);
  const read = useCallback(async (more = false) => {
    if (!connected || !visible || flight.current || more && !current.current?.after) return;
    const request = generation.current; flight.current = true; setLoading(true);
    try {
      const next = await api.runMaterials(projectId, target.taskId, target.runId, { input_limit: 1, outputs_limit: 30, ...(more ? { outputs_after: current.current!.after! } : {}) });
      if (request !== generation.current) return;
      if (next.task_id !== target.taskId || next.run_id !== target.runId) throw new ApiError('material_run_mismatch', '返回的成果列表不属于所选运行，请重新读取。');
      setPage(previous => {
        const values = more && previous ? [...previous.items, ...next.outputs] : next.outputs;
        return { items: [...new Map(values.map(value => [materialKey(value), value])).values()], total: next.outputs_total, after: next.outputs_next_after };
      }); setError(''); setFailedMore(false);
    } catch (error) { if (request === generation.current) { const next = asApiError(error); setError(next.message); setFailedMore(more); failure.current(next); } }
    finally { if (request === generation.current) { flight.current = false; setLoading(false); } }
  }, [api, projectId, target.taskId, target.runId, connected, visible, current, failure]);
  useEffect(() => {
    generation.current++; flight.current = false; setLoading(false);
    if (previousSource.current.api !== api || previousSource.current.connected !== connected) revalidate.current = true;
    previousSource.current = { api, connected };
    // Returning from another inspector keeps all loaded pages; an explicit refresh or new connection re-reads.
    if (visible && (!current.current || revalidate.current)) { revalidate.current = false; void read(); }
    return () => { generation.current++; flight.current = false; };
  }, [read, api, connected, visible, current]);
  useLayoutEffect(() => {
    if (visible && !preview && returning.current) { returning.current = false; if (viewport.current) viewport.current.scrollTop = scroll.current; if (opener.current?.isConnected) opener.current.focus({ preventScroll: true }); }
  }, [preview, visible]);
  const back = returnLabel ?? (embedded ? '返回' : '返回对话');
  return <ContextSurface embedded={embedded} active={visible} title="本次运行成果" subtitle={target.label} wide className="run-outputs-modal" onClose={onClose} actions={embedded ? <Button size="sm" variant="quiet" icon={<ArrowLeft size={14}/>} onClick={onClose}>{back}</Button> : undefined}>
    <div className="modal-body run-outputs-body" ref={viewport}>
      <div hidden={!!preview} inert={!!preview}>
        <div className="run-outputs-toolbar"><span>{page ? `已载入 ${page.items.length} / ${page.total} 个成果版本` : '已登记的成果版本'}</span><IconButton size="sm" label="刷新成果" icon={<RefreshCw size={16}/>} disabled={!connected || loading} busy={loading} onClick={() => void read()}/></div>
        {!connected && <Notice tone="warning" compact>连接中断，恢复后可继续读取成果。</Notice>}
        {error && <ErrorNotice tone="error" role="alert" summary="成果读取失败，请重试。" detail={error}><IconButton size="sm" label="重试读取成果" icon={<RefreshCw size={16}/>} busy={loading} disabled={!connected || loading} onClick={() => void read(failedMore)}/></ErrorNotice>}
        {!page && loading && <InlineLoading>正在读取本次运行的成果…</InlineLoading>}
        {page?.items.length === 0 && <EmptyState compact>这次运行还没有登记成果版本。提交中的文件说明可在原消息或任务详情中查看。</EmptyState>}
        {!!page?.items.length && <ul className="run-outputs-list">{page.items.map(value => <li key={materialKey(value)}><MaterialRow value={value} onClick={() => { opener.current = document.activeElement as HTMLElement; scroll.current = viewport.current?.scrollTop ?? 0; setPreview(materialRef(value)); }}/></li>)}</ul>}
        {page?.after && <Button className="full-width" size="sm" disabled={!connected || loading} onClick={() => void read(true)}>加载更多成果</Button>}
      </div>
      {preview && <MaterialVersionPreview api={api} projectId={projectId} target={preview} expectedRun={target} connected={connected && visible} onFailure={onFailure} backLabel="返回成果列表" onBack={() => { returning.current = true; setPreview(null); }}/>}
    </div>{!embedded && <ModalFooter><Button onClick={onClose}>{back}</Button></ModalFooter>}
  </ContextSurface>;
}
