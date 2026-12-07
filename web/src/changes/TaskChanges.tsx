import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, FileDiff, FileText, MessageSquare, Quote, RefreshCw } from 'lucide-react';
import { ApiError, asApiError, type ApiClient, type ApiError as ApiFailure } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, IconButton, InlineLoading, Notice, StatusChip, errorDetail } from '../ui';
import { useLabActivity } from '../labActivity';
import { useLatest } from '../chat/useCommand';
import type { AgentInstance } from '../chat/types';
import type { ActivityDetail, ActivityDetailText, ActivitySummary } from '../chat/feed/types';
import { TranscriptProvider } from '../chat/transcript/context';
import { activityStatus, changeLabel } from '../chat/transcript/presentation';
import DiffView from '../chat/transcript/activity/DiffView';
import FieldsView from '../chat/transcript/activity/FieldsView';
import FileChangeView from '../chat/transcript/activity/FileChangeView';
import OutputBlock from '../chat/transcript/activity/OutputBlock';
import TechnicalDetails from '../chat/TechnicalDetails';
import type { WorkspaceFileTarget } from '../files/types';
import DiffInlineReview, { type DiffInlineReviewSubmitPayload, type DiffReviewTarget } from './DiffInlineReview';
import type { RegisteredFileChange, RegisteredTaskChanges } from './types';

type SourceSelection = { item: RegisteredFileChange; mode: 'activity' | 'diff' };
type DiffReviewSubmitHandler = (payload: { filePath: string; markdown: string; targetId: string }) => string | void | Promise<string | void>;
type Props = {
  api: ApiClient; projectId: string; taskId: string; runId?: string | null; connected: boolean; visible?: boolean; disabled?: boolean;
  instances?: AgentInstance[]; onFailure: (error: ApiFailure) => void;
  onOpenFile?: (target: WorkspaceFileTarget) => void; onReferenceFile?: (target: WorkspaceFileTarget) => string | void;
  onSubmitDiffReview?: DiffReviewSubmitHandler;
};

function isPromiseLike<T>(value: T | PromiseLike<T>): value is PromiseLike<T> {
  return typeof value === 'object' && value !== null && typeof (value as PromiseLike<T>).then === 'function';
}

function splitChangePath(rawPath: string): { name: string; dir: string } {
  const normalized = rawPath.replace(/\\/g, '/');
  const slash = normalized.lastIndexOf('/');
  if (slash < 0) return { name: normalized, dir: '' };
  return { name: normalized.slice(slash + 1), dir: normalized.slice(0, slash) };
}

/** File totals come from registered tool operations; the source remains the exact historical activity. */
export default function TaskChanges({ api, projectId, taskId, runId = null, connected, visible = true, disabled = false, instances = [], onFailure, onOpenFile, onReferenceFile, onSubmitDiffReview }: Props) {
  const active = useLabActivity(); const failure = useLatest(onFailure);
  const key = JSON.stringify([projectId, api.conversationId ?? 'default', taskId, runId]);
  const [loaded, setLoaded] = useState<{ key: string; value: RegisteredTaskChanges } | null>(null);
  const [loading, setLoading] = useState(false); const [error, setError] = useState<{ summary: string; detail: string } | null>(null); const [request, setRequest] = useState(0);
  const [selection, setSelection] = useState<SourceSelection | null>(null); const [feedback, setFeedback] = useState<{ error: boolean; text: string } | null>(null);
  const section = useRef<HTMLElement>(null); const opener = useRef<HTMLElement | null>(null); const listScroll = useRef(0); const returning = useRef(false);
  const clearError = () => setError(null);
  useEffect(() => { setSelection(null); setFeedback(null); setError(null); }, [key]);
  const changesGeneration = useRef(0);
  const changesFlight = useRef(false);
  const changesAbort = useRef<AbortController | null>(null);
  const readChanges = useCallback(async () => {
    if (!active || !visible || !connected || changesFlight.current || document.visibilityState === 'hidden') return;
    const expected = changesGeneration.current;
    const controller = changesAbort.current;
    if (!controller || controller.signal.aborted) return;
    changesFlight.current = true; setLoading(true);
    try {
      const value = await api.taskChanges(projectId, taskId, runId, controller.signal);
      if (value.task_id !== taskId || value.run_id !== runId) throw new ApiError('changes_scope_mismatch', '改动记录不属于所选任务或运行，请重新读取。', 409);
      if (expected === changesGeneration.current) { setLoaded({ key, value }); setError(null); }
    } catch (failed) {
      if (expected === changesGeneration.current) {
        const next = asApiError(failed);
        setError({ summary: '改动记录没有载入，请重试。', detail: errorDetail(failed) });
        failure.current(next);
      }
    } finally {
      changesFlight.current = false;
      if (expected === changesGeneration.current) setLoading(false);
    }
  }, [api, projectId, taskId, runId, key, connected, active, visible, request, failure]);
  useEffect(() => {
    changesGeneration.current += 1;
    changesFlight.current = false;
    changesAbort.current?.abort();
    if (!active || !visible || !connected) {
      changesAbort.current = null;
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    changesAbort.current = controller;
    return () => {
      changesGeneration.current += 1;
      changesFlight.current = false;
      controller.abort();
      if (changesAbort.current === controller) changesAbort.current = null;
    };
  }, [readChanges, active, visible, connected]);
  usePushDrivenRefresh({
    enabled: active && visible && connected,
    scopeKey: readChanges,
    onRefresh: readChanges,
    topics: ['conversation'],
    match: (topic, payload) => topic === 'resync' || (topic === 'conversation' && (payload as { project_id: string }).project_id === projectId),
    debounceMs: 600,
    liveFallbackMs: 45_000,
    fallbackMs: 8_000,
    refreshOnFocus: false,
  });
  const value = loaded?.key === key ? loaded.value : null;
  const source = selection && (value?.items.find(item => item.path === selection.item.path && item.latest_activity_id === selection.item.latest_activity_id) ?? selection.item);
  useLayoutEffect(() => {
    if (!visible || !section.current) return;
    const viewport = section.current.closest<HTMLElement>('[role="tabpanel"]');
    if (selection) { if (viewport) viewport.scrollTop = 0; section.current.querySelector<HTMLElement>('[data-change-source-heading]')?.focus({ preventScroll: true }); }
    else if (returning.current) { returning.current = false; if (viewport) viewport.scrollTop = listScroll.current; if (opener.current?.isConnected) opener.current.focus({ preventScroll: true }); }
  }, [selection, visible]);
  function openSource(item: RegisteredFileChange, mode: SourceSelection['mode']) { listScroll.current = section.current?.closest<HTMLElement>('[role="tabpanel"]')?.scrollTop ?? 0; opener.current = document.activeElement as HTMLElement | null; setSelection({ item, mode }); }
  function reference(item: RegisteredFileChange) {
    if (!onReferenceFile || disabled) return;
    const result = onReferenceFile({ path: item.path }); setFeedback({ error: !!result, text: result || '文件已加入对话引用' });
  }
  return <section ref={section} className="task-changes" aria-label={runId ? '此运行的文件改动' : '任务各运行的文件改动'}>
    <header><div><h3>{runId ? '此运行的改动' : '任务改动'}</h3>{value && value.items.length > 0 && <span>{value.items.length} 个文件 · 检索 {value.examined_operations} 条工具记录</span>}</div><IconButton size="xs" label="刷新登记改动" icon={<RefreshCw size={14}/>} busy={loading} disabled={!active || !connected || loading} onClick={() => setRequest(count => count + 1)}/></header>
    {value && value.items.length > 0 && <p className="task-changes-basis">行数按已完成工具报告累计，重复修改会重复计入。</p>}
    {!connected && <Notice compact tone="warning">连接恢复后可刷新改动，已读取的记录保留。</Notice>}
    {error && <Notice compact tone="error" role="alert" detail={error.detail}>{error.summary}{value && ' 上次记录已保留。'}</Notice>}
    {!value && loading && <InlineLoading>正在汇总登记改动…</InlineLoading>}
    {value?.truncated && <Notice compact tone="warning">改动超出读取上限，清单不完整。{!runId && '可选一个运行单独查看。'}</Notice>}
    {!!value?.withheld_change_records && <p className="task-changes-basis">另有 {value.withheld_change_records} 条改动记录未列出。</p>}
    {feedback && <p className={`task-change-feedback${feedback.error ? ' error' : ''}`} role={feedback.error ? 'alert' : 'status'}>{feedback.text}</p>}
    {value && !value.items.length && (value.truncated || value.withheld_change_records
      ? <p className="task-changes-empty">当前没有可显示的文件改动。</p>
      : <p className="task-changes-empty"><strong>尚无已登记的文件改动</strong><span>执行者改动文件后会按文件列在这里；命令行写入的改动不登记。</span></p>)}
    {value && <ul className="task-changes-list" hidden={!!selection}>{value.items.map(item => {
      const { name, dir } = splitChangePath(item.path);
      return <li key={item.path}>
        <div className="task-change-heading">
          {onOpenFile ? (
            <button type="button" className="task-change-path" title={item.path} disabled={disabled} onClick={() => onOpenFile({ path: item.path })}>
              <FileText size={16}/>
              <span className="task-change-file-label">
                <strong className="task-change-name">{name}</strong>
                {dir && <span className="task-change-dir">{dir}</span>}
              </span>
            </button>
          ) : (
            <span className="task-change-path" title={item.path}>
              <FileText size={16}/>
              <span className="task-change-file-label">
                <strong className="task-change-name">{name}</strong>
                {dir && <span className="task-change-dir">{dir}</span>}
              </span>
            </span>
          )}
          <span className="task-change-lines" title="已完成工具报告的累计行数">
            {item.additions === null && item.deletions === null
              ? '行数未报告'
              : <><span className="diff-stat-add">+{item.additions ?? '?'}</span><span className="diff-stat-del">−{item.deletions ?? '?'}</span></>}
          </span>
        </div>
        <div className="task-change-meta"><span>{item.changes.map(changeLabel).join(' / ')}</span>{item.completed_operations > 0 && <span>{item.completed_operations} 次完成报告</span>}{item.unconfirmed_operations > 0 && <span className="task-change-unconfirmed">{item.unconfirmed_operations} 次待核对</span>}</div>
        <div className="task-change-actions"><Button size="sm" variant="quiet" disabled={!active || !connected} onClick={() => openSource(item, 'activity')}>原工具记录</Button>{item.latest_detail_id && <Button size="sm" variant="quiet" icon={<FileDiff size={14}/>} disabled={!active || !connected} onClick={() => openSource(item, 'diff')}>最近登记差异</Button>}{onReferenceFile && <IconButton size="xs" label={`引用文件 ${item.path}`} icon={<Quote size={14}/>} disabled={disabled} onClick={() => reference(item)}/>}</div>
      </li>;
    })}</ul>}
    {selection && source && <ChangeSource key={source.latest_activity_id} api={api} projectId={projectId} taskId={taskId} item={source} mode={selection.mode} visible={visible && active} connected={connected} disabled={disabled} request={request} instances={instances} onFailure={onFailure} onReferenceFile={onReferenceFile} onSubmitDiffReview={onSubmitDiffReview} onBack={() => { returning.current = true; setSelection(null); }}/>}
  </section>;
}

function ChangeSource({ api, projectId, taskId, item, mode, visible, connected, disabled = false, request, instances, onFailure, onReferenceFile, onSubmitDiffReview, onBack }: {
  api: ApiClient; projectId: string; taskId: string; item: RegisteredFileChange; mode: SourceSelection['mode']; visible: boolean; connected: boolean; disabled?: boolean; request: number; instances: AgentInstance[]; onFailure: (error: ApiFailure) => void;
  onReferenceFile?: (target: WorkspaceFileTarget) => string | void;
  onSubmitDiffReview?: DiffReviewSubmitHandler;
  onBack: () => void;
}) {
  const key = JSON.stringify([taskId, item.latest_activity_id, item.latest_run_id, item.latest_turn_id, item.completed_operations, item.unconfirmed_operations]);
  const [record, setRecord] = useState<{ key: string; value: ActivityDetail } | null>(null); const [diff, setDiff] = useState<ActivityDetailText | null>(null);
  const [loading, setLoading] = useState(false); const [diffLoading, setDiffLoading] = useState(false); const [error, setError] = useState<{ summary: string; detail: string } | null>(null); const [diffError, setDiffError] = useState<{ summary: string; detail: string } | null>(null);
  const [inlineReviewMode, setInlineReviewMode] = useState(false);
  const [reviewFeedback, setReviewFeedback] = useState<{ error: boolean; text: string } | null>(null);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);
  const failure = useLatest(onFailure); const value = record?.key === key ? record.value : null;
  useEffect(() => { setInlineReviewMode(false); setReviewFeedback(null); }, [key, mode]);
  useEffect(() => {
    if (!visible || !connected) { setLoading(false); return; }
    let current = true; setLoading(true); setError(null);
    api.activity(projectId, item.latest_activity_id).then(next => {
      if (next.id !== item.latest_activity_id || next.task_id !== taskId || next.run_id !== item.latest_run_id || next.turn_id !== item.latest_turn_id) throw new ApiError('change_activity_mismatch', '返回的工具记录不属于这项改动，请重新读取。', 409);
      if (current) setRecord({ key, value: next });
    }).catch(failed => { if (current) { const next = asApiError(failed); setError({ summary: '原工具记录没有载入，请重试。', detail: errorDetail(failed) }); failure.current(next); } }).finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [api, projectId, taskId, item.latest_activity_id, item.latest_run_id, item.latest_turn_id, key, visible, connected, request, failure]);
  useEffect(() => {
    if (mode !== 'diff' || !value || !visible || !connected) { setDiffLoading(false); return; }
    let current = true; setDiff(null); setDiffError(null); setDiffLoading(false);
    if (!item.latest_detail_id || !value.files.some(file => !file.hidden && file.path === item.path && file.detail_id === item.latest_detail_id)) { setDiffError({ summary: '此工具记录没有该文件的差异。', detail: '' }); return; }
    setDiffLoading(true);
    api.activityDetail(projectId, item.latest_activity_id, item.latest_detail_id).then(next => {
      if (next.id !== item.latest_detail_id || next.kind !== 'diff' || next.file_path !== item.path) throw new ApiError('change_detail_mismatch', '返回的差异不属于这项文件改动，请重新读取。', 409);
      if (current) setDiff(next);
    }).catch(failed => { if (current) { const next = asApiError(failed); setDiffError({ summary: '文件差异没有载入，请重试。', detail: errorDetail(failed) }); failure.current(next); } }).finally(() => { if (current) setDiffLoading(false); });
    return () => { current = false; };
  }, [api, projectId, taskId, item.latest_activity_id, item.latest_detail_id, item.path, value, mode, visible, connected, request, failure]);
  const loaders = useMemo(() => ({ activity: (id: string) => value?.id === id ? Promise.resolve(value) : api.activity(projectId, id), detail: (id: string, detailId: string) => api.activityDetail(projectId, id, detailId) }), [api, projectId, value]);
  const reviewTargets = useMemo<DiffReviewTarget[]>(() => {
    const targets: DiffReviewTarget[] = [{ id: 'coordinator', label: '发送给主控' }];
    if (value?.instance_id && value.role !== 'coordinator') {
      const inst = instances.find(entry => entry.instance_id === value.instance_id);
      targets.push({ id: value.instance_id, label: `发送给执行者 · ${inst?.label ?? value.instance_id}` });
    }
    return targets;
  }, [value?.instance_id, value?.role, instances]);

  function handleSubmitReview({ markdown, drafts, targetId }: DiffInlineReviewSubmitPayload): string | void | Promise<string | void> {
    if (onSubmitDiffReview) {
      const applyOutcome = (result: string | void): string | void => {
        const errorText = typeof result === 'string' && result.trim().length > 0 ? result.trim() : '';
        if (errorText) {
          if (mountedRef.current) setReviewFeedback(null);
          return errorText;
        }
        if (mountedRef.current) {
          setReviewFeedback({
            error: false,
            text: `已发送 ${item.path} 的 ${drafts.length} 条行内评审意见`,
          });
        }
        return undefined;
      };
      // A thrown failure goes back to DiffInlineReview, which shows a fixed sentence and keeps the raw text behind 「详情」.
      const applyFailure = (failed: unknown): never => {
        if (mountedRef.current) setReviewFeedback(null);
        throw failed;
      };

      let raw: string | void | Promise<string | void>;
      try {
        raw = onSubmitDiffReview({ filePath: item.path, markdown, targetId });
      } catch (failed) {
        return applyFailure(failed);
      }
      if (!isPromiseLike(raw)) {
        return applyOutcome(raw);
      }
      return raw.then(applyOutcome, applyFailure);
    }

    return (async () => {
      const targetLabel = reviewTargets.find(target => target.id === targetId)?.label ?? targetId;
      let copied = false;
      try {
        if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(markdown);
          copied = true;
        }
      } catch {
        copied = false;
      }
      if (!mountedRef.current) return undefined;
      if (copied) {
        setReviewFeedback({
          error: false,
          text: `已生成并复制 ${item.path} 的 ${drafts.length} 条行内评审（${targetLabel}）`,
        });
        return undefined;
      }
      if (onReferenceFile) {
        const refResult = onReferenceFile({ path: item.path });
        if (typeof refResult === 'string' && refResult.trim().length > 0) {
          setReviewFeedback(null);
          return refResult.trim();
        }
        setReviewFeedback({
          error: false,
          text: `已准备 ${item.path} 的 ${drafts.length} 条行内评审并加入对话引用（${targetLabel}）`,
        });
        return undefined;
      }
      setReviewFeedback({
        error: false,
        text: `已整理 ${item.path} 的 ${drafts.length} 条行内评审摘要（${targetLabel}）`,
      });
      return undefined;
    })();
  }

  const summary: ActivitySummary | null = value ? { ...value, output_preview: null } : null;
  return <section className="task-change-source" aria-label="改动的原始工具记录">
    <header>
      <h4 data-change-source-heading tabIndex={-1}>{mode === 'diff' ? '所选登记差异' : '原工具记录'}</h4>
      <div className="task-change-actions">
        {mode === 'diff' && diff?.text && (
          <Button
            size="sm"
            variant={inlineReviewMode ? 'secondary' : 'quiet'}
            icon={inlineReviewMode ? <FileDiff size={14}/> : <MessageSquare size={14}/>}
            aria-pressed={inlineReviewMode}
            disabled={disabled}
            onClick={() => {
              setReviewFeedback(null);
              setInlineReviewMode(current => !current);
            }}
          >
            {inlineReviewMode ? '返回纯差异' : '行内评审'}
          </Button>
        )}
        <IconButton size="xs" label="返回改动清单" icon={<ArrowLeft size={14}/>} onClick={onBack}/>
      </div>
    </header>
    <code className="task-change-source-path">{item.path}</code>
    {reviewFeedback && (
      <p className={`task-change-feedback${reviewFeedback.error ? ' error' : ''}`} role={reviewFeedback.error ? 'alert' : 'status'}>
        {reviewFeedback.text}
      </p>
    )}
    {loading && !value && <InlineLoading>正在读取原工具记录…</InlineLoading>}{error && <Notice compact tone="error" role="alert" detail={error.detail}>{error.summary}</Notice>}
    {value && summary && <TranscriptProvider instances={instances} loaders={loaders}><p className="task-change-record-state"><strong>{value.tool_name}</strong><StatusChip tone={value.status === 'completed' ? 'green' : value.status === 'failed' || value.status === 'unresolved' ? 'amber' : 'neutral'}>{activityStatus(value, null).label}</StatusChip></p>
      {mode === 'diff' ? (
        <>
          {diffLoading && <InlineLoading>正在读取该活动的文件差异…</InlineLoading>}
          {diffError && <Notice compact tone="warning" detail={diffError.detail}>{diffError.summary}</Notice>}
          {diff && (inlineReviewMode && diff.text ? (
            <DiffInlineReview
              filePath={item.path}
              diffText={diff.text}
              targets={reviewTargets}
              disabled={disabled}
              clearOnSubmit
              onSubmitReview={handleSubmitReview}
            />
          ) : (
            <DiffView text={diff.text} truncated={diff.truncated} label={item.path}/>
          ))}
        </>
      ) : <><FieldsView fields={value.input} flags={value.flags}/>{value.files.length > 0 && <FileChangeView activity={summary}/>}<OutputBlock activity={summary} initialDetail={value} emptyLabel="未提供工具输出"/></>}
      <TechnicalDetails label="原记录标识" values={{ '活动 ID': value.id, '运行 ID': value.run_id, '轮次 ID': value.turn_id, '差异 ID': mode === 'diff' ? item.latest_detail_id : null }}/>
    </TranscriptProvider>}
  </section>;
}
