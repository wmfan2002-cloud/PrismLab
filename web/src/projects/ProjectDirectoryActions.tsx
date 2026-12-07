import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { FolderSymlink, MoreHorizontal, RefreshCw } from 'lucide-react';
import { ApiError, asApiError, type ApiClient, type ApiError as ApiFailure } from '../api';
import { Button, IconButton, InlineLoading } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useLabActivity } from '../labActivity';
import { useLatest } from '../chat/useCommand';
import { relocationPending, type ProjectRelocationState } from './types';

/** A closed project's directory actions are read only when its compact menu is opened. */
export default function ProjectDirectoryActions({ api, projectId, projectName, connected, disabled, onRelocate, onFailure }: {
  api: ApiClient; projectId: string; projectName: string; connected: boolean; disabled: boolean;
  onRelocate: (state: ProjectRelocationState) => void; onFailure?: (error: ApiFailure) => void;
}) {
  const active = useLabActivity(); const failure = useLatest(onFailure); const id = useId();
  const [open, setOpen] = useState(false); const [state, setState] = useState<ProjectRelocationState | null>(null);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [request, setRequest] = useState(0);
  const [above, setAbove] = useState(false);
  const root = useRef<HTMLDivElement>(null); const trigger = useRef<HTMLButtonElement>(null); const panel = useRef<HTMLDivElement>(null);
  useEffect(() => { if (disabled) setOpen(false); }, [disabled]);
  useEffect(() => {
    if (!open || !active || !connected) { setLoading(false); return; }
    let current = true; const controller = new AbortController(); setLoading(true); setState(null); setError('');
    api.projectRelocation(projectId, undefined, controller.signal).then(next => {
      if (next.pending && (next.pending.project.project_id !== projectId || next.pending.preview.project_id !== projectId)) throw new ApiError('relocation_scope_mismatch', '目录记录不属于所选项目，请重新读取。', 409);
      if (current) setState(next);
    }).catch(failed => { if (current) { const next = asApiError(failed); setError(next.message); failure.current?.(next); } }).finally(() => { if (current) setLoading(false); });
    return () => { current = false; controller.abort(); };
  }, [api, projectId, open, active, connected, request, failure]);
  useEffect(() => {
    if (!open) return;
    panel.current?.focus({ preventScroll: true });
    const outside = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
    document.addEventListener('pointerdown', outside); return () => document.removeEventListener('pointerdown', outside);
  }, [open]);
  useLayoutEffect(() => {
    if (!open) return;
    function position() { if (trigger.current && panel.current) setAbove(trigger.current.getBoundingClientRect().bottom + panel.current.offsetHeight + 6 > window.innerHeight - 12); }
    position(); window.addEventListener('resize', position); window.addEventListener('scroll', position, true);
    return () => { window.removeEventListener('resize', position); window.removeEventListener('scroll', position, true); };
  }, [open, state, loading, error]);
  function hide() { setOpen(false); trigger.current?.focus({ preventScroll: true }); }
  function choose() { if (!state || !active || !connected || disabled || loading) return; hide(); onRelocate(state); }
  const label = relocationPending(state?.pending) ? '继续目录重定位' : state?.pending ? '查看重定位记录' : '重新定位目录';
  return <div ref={root} className="project-directory-actions" onKeyDown={event => {
    if (open && !event.nativeEvent.isComposing && event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); hide(); }
  }} onBlur={event => { if (open && event.relatedTarget && !root.current?.contains(event.relatedTarget as Node)) setOpen(false); }}>
    <IconButton ref={trigger} size="sm" label={`${projectName} 的目录操作`} icon={<MoreHorizontal size={16}/>} aria-expanded={open} aria-controls={open ? id : undefined} disabled={!active || !connected || disabled} onClick={() => open ? hide() : setOpen(true)}/>
    {open && <div ref={panel} id={id} className={`project-directory-menu${above ? ' above' : ''}`} role="group" aria-label={`${projectName} 的目录操作`} tabIndex={-1}>
      <header><strong>目录操作</strong><IconButton size="sm" label="重新核对目录状态" icon={<RefreshCw size={16}/>} disabled={!active || !connected || loading} busy={loading} onClick={() => setRequest(value => value + 1)}/></header>
      {loading && <InlineLoading>正在核对项目目录…</InlineLoading>}
      {error && <ErrorNotice compact tone="error" role="alert" summary="目录状态读取失败，请重试。" detail={error}/>}
      {state && (state.pending || state.available) && <Button size="sm" variant="quiet" icon={<FolderSymlink size={14}/>} disabled={!active || !connected || disabled} onClick={choose}>{label}</Button>}
      {state?.blocker && !state.pending && <ErrorNotice compact tone="warning" summary="这个项目现在不能重新定位目录。" detail={state.blocker}/>}
    </div>}
  </div>;
}
