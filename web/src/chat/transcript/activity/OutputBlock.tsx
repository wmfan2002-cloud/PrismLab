import { Fragment, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ArrowDown } from 'lucide-react';
import { ApiError } from '../../../api';
import { ErrorDetail } from '../../../ui';
import type { ActivityDetail, ActivityOutput, ActivitySummary } from '../../feed/types';
import MessageActions from '../../MessageActions';
import { useLazy, useTranscript } from '../context';
import { formatBytes } from '../presentation';
import { parseAnsiSpans, stripAnsi } from './ansiSpans';

type OutputView = { output: ActivityOutput | null | undefined; text: string | undefined; partial: boolean; note: string | undefined };

function AnsiText({ text }: { text: string }) {
  const spans = useMemo(() => parseAnsiSpans(text), [text]);
  return <>{spans.map((span, index) => (
    span.className
      ? <span key={index} className={span.className}>{span.text}</span>
      : <Fragment key={index}>{span.text}</Fragment>
  ))}</>;
}

/**
 * Tool output: the summary carries only the last ≤8KB; the stored head/tail (with the omitted byte count) is
 * fetched on request. Follow live output only while the reader remains at its end; scrolling up pauses following.
 */
export default function OutputBlock({ activity, follow = false, emptyLabel, initialDetail }: { activity: ActivitySummary; follow?: boolean; emptyLabel?: string; initialDetail?: ActivityDetail }) {
  const { loaders } = useTranscript(); const load = loaders.activity;
  const full = useLazy(load ? async () => {
    const value = await load(activity.id);
    if (value.id !== activity.id || value.turn_id !== activity.turn_id || value.task_id !== activity.task_id || value.run_id !== activity.run_id) throw new ApiError('activity_scope_mismatch', '返回的输出不属于当前活动，请重新读取。', 409);
    if (BigInt(value.rev) < BigInt(activity.rev)) throw new ApiError('activity_revision_stale', '返回的输出早于当前记录，请重新读取。', 409);
    return value;
  } : undefined, `${activity.id}:${activity.rev}`);
  // useLazy preserves the previous result during a refresh. It must not mask a newer feed preview or its error.
  const current = full.value?.id === activity.id && BigInt(full.value.rev) >= BigInt(activity.rev);
  const seed = initialDetail?.id === activity.id && initialDetail.turn_id === activity.turn_id && initialDetail.task_id === activity.task_id && initialDetail.run_id === activity.run_id && BigInt(initialDetail.rev) >= BigInt(activity.rev) ? initialDetail : undefined;
  const latestOutput = current ? full.value!.output : seed?.output; const preview = activity.output_preview;
  const block = useRef<HTMLPreElement>(null); const container = useRef<HTMLDivElement>(null);
  const [held, setHeld] = useState<OutputView | null>(null); const stick = useRef(true); const jump = useRef(false);
  const requestTrigger = useRef<HTMLElement | null>(null);
  const marker = (value: ActivityOutput) => value.omitted_bytes > 0 ? `\n… 已省略 ${formatBytes(value.omitted_bytes)} …\n` : '';
  const latest: OutputView = {
    output: latestOutput,
    text: latestOutput ? `${latestOutput.head}${marker(latestOutput)}${latestOutput.tail}` : latestOutput === null ? undefined : preview?.text,
    partial: latestOutput ? latestOutput.truncated || latestOutput.omitted_bytes > 0 : !!preview?.truncated,
    note: latestOutput ? `共 ${formatBytes(latestOutput.total_bytes)}${latestOutput.omitted_bytes > 0 ? ' · 显示开头与结尾' : ''}${latestOutput.truncated ? ' · 已按保存上限截断' : ''}`
      : preview?.truncated && latestOutput !== null ? `仅显示末尾部分 · 共 ${formatBytes(preview.total_bytes)}` : undefined,
  };
  // A tail-only preview is a moving window: retaining scrollTop alone would still replace the lines being read.
  const { output, text, partial, note } = held ?? latest;
  const omitted = output ? marker(output) : '';
  const copyText = useMemo(() => (text !== undefined ? stripAnsi(text) : undefined), [text]);
  useLayoutEffect(() => { if (block.current && (jump.current || follow && stick.current)) block.current.scrollTop = block.current.scrollHeight; jump.current = false; }, [follow, text, held]);
  useLayoutEffect(() => {
    const trigger = requestTrigger.current;
    if (!trigger || full.status === 'loading') return;
    if (full.status === 'done' && (document.activeElement === trigger || (!trigger.isConnected && document.activeElement === document.body))) (block.current ?? container.current)?.focus({ preventScroll: true });
    requestTrigger.current = null;
  }, [full.status]);
  function jumpToEnd() { stick.current = true; jump.current = true; setHeld(null); if (block.current) { block.current.scrollTop = block.current.scrollHeight; block.current.focus({ preventScroll: true }); } }
  if (text === undefined && !emptyLabel && output !== null && full.status === 'idle') return null;
  return <div ref={container} className="output-block" tabIndex={-1}>
    {note && <p className="output-note">{note}</p>}
    {text !== undefined ? <pre ref={block} className="activity-output" tabIndex={0} aria-label="工具输出" onScroll={event => { const target = event.currentTarget; stick.current = target.scrollHeight - target.scrollTop - target.clientHeight <= 24; if (stick.current) setHeld(null); else if (follow) setHeld(previous => previous ?? latest); }}>{output ? <><AnsiText text={output.head}/>{omitted && <span className="output-omitted">{omitted}</span>}<AnsiText text={output.tail}/></> : <AnsiText text={text}/>}</pre> : <p className="activity-note">{output === null ? '无输出' : emptyLabel}</p>}
    {(copyText || (full.available && (!current && !seed && preview?.truncated || full.status === 'error'))) && <div className="output-actions">
      {copyText && <MessageActions text={copyText} label={partial ? output ? '复制已保存片段' : '复制末尾片段' : '复制输出'}/>}
      {held && text && <><span className="output-note">{held.text !== latest.text ? '有新输出' : '已暂停跟随'}</span><button type="button" className="text-button" onClick={jumpToEnd}><ArrowDown size={14} aria-hidden/>{follow ? '跟随最新输出' : '查看最新输出'}</button></>}
      {full.available && (!current && !seed && preview?.truncated || full.status === 'error') && <button type="button" className="text-button output-more" onClick={event => { setHeld(null); requestTrigger.current = document.activeElement === event.currentTarget ? event.currentTarget : null; full.start(); }} disabled={full.status === 'loading'}>{full.status === 'loading' ? '正在读取输出…' : full.status === 'error' ? '重试读取输出' : '显示更多输出'}</button>}
    </div>}
    {full.status === 'error' && <div className="activity-error" role="alert"><span>更多输出没有载入，请重试。</span><ErrorDetail text={full.error}/></div>}
    {full.status === 'loading' && !preview?.truncated && <p className="activity-note" role="status">正在更新已保存的输出…</p>}
  </div>;
}
