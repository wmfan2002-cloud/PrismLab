import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ArrowLeft } from 'lucide-react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { Button, InlineLoading, Notice, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useLatest } from '../chat/useCommand';
import MaterialPreview from './MaterialPreview';
import { materialCategoryLabel, materialKey, materialSourceSummary } from './presentation';
import type { MaterialRef, MaterialView } from './types';

/** Reads only the explicitly requested version; previewing never changes the selection. */
export default function MaterialVersionPreview({ api, projectId, target, connected, onBack, onFailure, backLabel = '返回资料选择', expectedRun }: {
  api: ApiClient; projectId: string; target: MaterialRef; connected: boolean; onBack: () => void; onFailure: (error: ApiError) => void;
  backLabel?: string; expectedRun?: { taskId: string; runId: string };
}) {
  const key = JSON.stringify([projectId, api.conversationId ?? 'default', materialKey(target), expectedRun?.taskId, expectedRun?.runId]);
  const [loaded, setLoaded] = useState<{ key: string; value: MaterialView } | null>(null); const [error, setError] = useState('');
  const [loading, setLoading] = useState(false); const [retry, setRetry] = useState(0); const failure = useLatest(onFailure); const heading = useRef<HTMLHeadingElement>(null); const section = useRef<HTMLElement>(null);
  const value = loaded?.key === key ? loaded.value : null;
  useEffect(() => { heading.current?.focus(); }, [key]);
  useLayoutEffect(() => { if (value && document.activeElement === heading.current) section.current?.scrollIntoView?.({ block: 'start' }); }, [key, value]);
  useEffect(() => {
    if (!connected) { setLoading(false); return; }
    let active = true; setLoading(true); setError('');
    api.material(projectId, target.material_id, target.version).then(value => {
      if (!active) return;
      if (value.material_id !== target.material_id || value.version !== target.version) throw new ApiError('material_version_mismatch', '返回的资料与所选版本不一致，请重新读取。');
      if (expectedRun && (value.origin?.task_id !== expectedRun.taskId || value.origin?.run_id !== expectedRun.runId)) throw new ApiError('material_run_mismatch', '返回的成果不属于所选运行，请重新读取。');
      setLoaded({ key, value });
    }).catch(error => { if (active) { const next = asApiError(error); setError(next.message); failure.current(next); } }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [api, projectId, target.material_id, target.version, key, connected, retry, failure]);
  return <section ref={section} className="material-selection-preview" aria-label="核对资料版本"><Button size="sm" variant="quiet" icon={<ArrowLeft size={14}/>} onClick={onBack}>{backLabel}</Button>
    <header><h4 ref={heading} tabIndex={-1}>{value?.title ?? (loading ? '读取所选资料' : '所选资料')}</h4><Tag>v{target.version}</Tag></header>
    {value && <p className="choice-help">{materialCategoryLabel(value.category)}{materialSourceSummary(value.shared_source) && ` · ${materialSourceSummary(value.shared_source)}`}{value.version !== value.latest_version && ` · 当前最新 v${value.latest_version}`}</p>}
    {error && <ErrorNotice tone="error" role="alert" summary="这个版本读取失败，请重试。" detail={error}><Button size="sm" disabled={!connected || loading} onClick={() => setRetry(value => value + 1)}>重试读取此版本</Button></ErrorNotice>}
    {!value && loading && <InlineLoading>正在读取 v{target.version}…</InlineLoading>}
    {!connected && <Notice tone="warning" compact>连接中断，已读取的内容保留；恢复后可继续读取。</Notice>}
    {value && <MaterialPreview api={api} projectId={projectId} material={value} connected={connected} onFailure={onFailure} showVersion={false} showEvidence={false}/>}
  </section>;
}
