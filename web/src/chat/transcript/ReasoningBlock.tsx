import { useId, useMemo } from 'react';
import { Brain, ChevronRight } from 'lucide-react';
import type { ActivitySummary, TurnState } from '../feed/types';
import RichMarkdown from '../RichMarkdown';
import { ErrorDetail } from '../../ui';
import { useDisclosure, useLazy, useNow, useTranscript } from './context';
import { activityDuration, formatDuration } from './presentation';

function latestReasoningPreview(text: string): string {
  if (!text) return '';
  const lines = text.split(/\r?\n/);
  for (let i = lines.length - 1; i >= 0; i--) {
    const cleaned = lines[i]
      .trim()
      .replace(/^(?:(?:#{1,6}|[-*+>]+|\d+\.)\s+)+/, '')
      .replace(/^\*{1,2}([^*]+)\*{1,2}$/, '$1')
      .replace(/^`([^`]+)`$/, '$1')
      .trim();
    if (cleaned) return cleaned;
  }
  return '';
}

/** Collapsed-by-default native reasoning with live latest-line preview; expands only when the user opens it. */
export default function ReasoningBlock({ activity, turnState }: { activity: ActivitySummary; turnState: TurnState | null }) {
  // Reasoning has no tool outcome, so only "思考中" is ever stated, and only while the owning turn still runs.
  const thinking = activity.status === 'started' && turnState === 'running';
  const [open, toggle] = useDisclosure(activity.id, false);
  const panel = useId();
  const { loaders } = useTranscript(); const loadActivity = loaders.activity; const loadDetail = loaders.detail;
  const full = useLazy(loadActivity && loadDetail ? async () => {
    const detail = await loadActivity(activity.id); const reference = detail.details.find(item => item.kind === 'reasoning');
    return reference ? loadDetail(activity.id, reference.id) : null;
  } : undefined, `${activity.id}:${activity.rev}`);
  const preview = activity.output_preview;
  const saved = full.isCurrent ? full.value : undefined;
  const text = saved?.text ?? preview?.text ?? '';
  const latestLine = useMemo(() => latestReasoningPreview(text), [text]);
  const now = useNow(thinking);
  const liveElapsed = thinking && activity.started_at_ms !== null ? formatDuration(Math.max(0, now - activity.started_at_ms)) : null;
  const settledDuration = !thinking ? activityDuration(activity) : null;
  const headingLabel = thinking
    ? (liveElapsed ? `思考中 ${liveElapsed}` : '思考中')
    : (settledDuration ? `已思考 ${settledDuration.text}` : '已思考');

  return <div className={`reasoning-block${thinking ? ' tone-running' : ''}`} data-open={open ? 'true' : undefined} data-transcript-anchor={`activity:${activity.id}`}>
    <button type="button" className="activity-trigger reasoning-summary" aria-expanded={open} aria-controls={open ? panel : undefined} onClick={toggle}>
      <Brain className="activity-icon" size={14} aria-hidden/>
      <span className="activity-verb reasoning-label">{headingLabel}</span>
      {!open && latestLine && <span className={`reasoning-preview${thinking ? ' is-streaming' : ''}`} title={latestLine}>{latestLine}</span>}
      <ChevronRight className="activity-chevron" size={14} aria-hidden/>
    </button>
    <div className="transcript-accordion" data-open={open ? 'true' : 'false'}>
      <div className="transcript-accordion-inner">
        {open && <div className="reasoning-text" id={panel}>
          {text ? <div className="reasoning-markdown message-content"><RichMarkdown text={text}/></div> : <p className="activity-note">{thinking ? '思考中…' : '没有可显示的思考内容'}</p>}
          {saved?.truncated && <p className="activity-note">内容过长，已省略中间部分</p>}
          {full.available && (preview?.truncated && saved === undefined || full.status === 'error') && <button type="button" className="text-button" onClick={full.start} disabled={full.status === 'loading'}>{full.status === 'loading' ? '正在读取…' : full.status === 'error' ? '重试读取内容' : '显示已保存的内容'}</button>}
          {saved === null && <p className="activity-note">未保存完整内容</p>}
          {full.status === 'error' && <div className="activity-error" role="alert"><span>完整内容没有载入，请重试。</span><ErrorDetail text={full.error}/></div>}
        </div>}
      </div>
    </div>
  </div>;
}
