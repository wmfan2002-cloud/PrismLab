import { AlertTriangle, ArrowUpRight, Check, ChevronDown, Files } from 'lucide-react';
import type { ReactNode } from 'react';
import { formatWorkerResourceSummary } from '../execution/RunResourceLifecycle';
import { StatusChip, TextButton, type ChipTone } from '../ui';
import AgentAvatar from './AgentAvatar';
import type { WorkerResourceSummary } from './types';

/**
 * Sidebar card for one task: its goal, then who holds it and the authoritative worker state (`stateLabel`); the optional `activity` line is only the
 * latest observed tool trace of the card's Run (feed `runs`), with `activityLive` while that Run's turn is running.
 */
export default function CollaborationCard({ title, instanceLabel, runtime, runtimeLabel, stateLabel, tone = 'neutral', summary, activity, activityLive = false, activityNotice, resourceRouting, open, onOpen, artifacts, materials, children, compact = false, disabled = false, revision, onOpenOutputs, sourceLabel, onSource, peekExpanded = false, onTogglePeek, peekSummary, peekActivity, peekOutput, peekFiles }: {
  title: string; instanceLabel: string; runtime?: string; runtimeLabel?: string; stateLabel: string; tone?: Exclude<ChipTone, 'blue'>;
  summary?: string; activity?: string; activityLive?: boolean; activityNotice?: ReactNode; resourceRouting?: WorkerResourceSummary | null; open: boolean; onOpen: () => void; artifacts?: number; materials?: number; children?: ReactNode;
  compact?: boolean; disabled?: boolean; revision?: number; onOpenOutputs?: () => void;
  sourceLabel?: string; onSource?: () => void;
  peekExpanded?: boolean; onTogglePeek?: () => void; peekSummary?: string; peekActivity?: string; peekOutput?: string; peekFiles?: string[];
}) {
  const resourceSummary = formatWorkerResourceSummary(resourceRouting);
  const hasOutputs = ((materials ?? 0) > 0 || (artifacts ?? 0) > 0) && !!onOpenOutputs;
  const effectivePeekActivity = peekActivity ?? activity;
  const effectivePeekSummary = peekSummary ?? summary;
  const hasPeekContent = !!(effectivePeekSummary || effectivePeekActivity || peekOutput || (peekFiles && peekFiles.length > 0) || hasOutputs || activityNotice);
  const showPeekControl = !!onTogglePeek && hasPeekContent;
  return <article className={`collaboration-card tone-${tone}${open ? ' open' : ''}${compact ? ' compact' : ''}${showPeekControl ? ' has-peek' : ''}`} data-peek-expanded={peekExpanded ? 'true' : undefined}>
    {sourceLabel && (onSource ? <TextButton className="collaboration-card-source" disabled={disabled} onClick={onSource} aria-label={`查看所属计划：${sourceLabel}`}>{sourceLabel}</TextButton> : <span className="collaboration-card-source">{sourceLabel}</span>)}
    <div className="collaboration-card-main">
      <button type="button" className="collaboration-card-trigger" aria-expanded={children ? open : undefined} aria-haspopup={!children ? 'dialog' : undefined} disabled={disabled} onClick={onOpen}>
        <h3 title={title}>{title}</h3>
        <div className="collaboration-card-top">
          <span className="collaboration-avatar-wrap" data-tone={tone} data-live={activityLive || undefined}>
            <AgentAvatar runtime={runtime} className="collaboration-avatar"/>
            <span className="collaboration-avatar-status" aria-hidden="true">{tone === 'green' && !activityLive ? <Check size={8} strokeWidth={3}/> : null}</span>
          </span>
          <span className="collaboration-actor"><strong title={[instanceLabel, runtimeLabel].filter(Boolean).join(' · ')}>{instanceLabel}</strong>{runtimeLabel && !compact && <small>{runtimeLabel}</small>}</span>
          {(revision ?? 0) > 1 && <small className="collaboration-card-revision" title={`当前要求 r${revision}`}>r{revision}</small>}
          <StatusChip tone={tone}>{stateLabel}</StatusChip>
        </div>
        {resourceSummary && <span className={`collaboration-resources${resourceSummary.warning ? ' has-warning' : ''}`} title={resourceSummary.title}>{resourceSummary.warning && <AlertTriangle size={11} aria-hidden/>}<span className="collaboration-resources-text">{resourceSummary.text}</span></span>}
        {!compact && !peekExpanded && <>{summary && <p>{summary}</p>}
          {activity && <span className={`collaboration-activity${activityLive ? ' live' : ''} tone-${tone}`}><span className="activity-dot" aria-hidden="true">{tone === 'green' && !activityLive ? <Check size={9} strokeWidth={2.5}/> : null}</span><span className="collaboration-activity-text" title={activity}>{activity}</span></span>}
          {activityNotice}</>}
      </button>
      {showPeekControl && <button type="button" className="collaboration-peek-toggle" aria-expanded={peekExpanded} aria-label={peekExpanded ? `收起 ${title} 的动态预览` : `展开 ${title} 的动态预览`} title={peekExpanded ? '收起预览' : '展开预览'} disabled={disabled} onClick={onTogglePeek}><ChevronDown size={14} aria-hidden="true"/></button>}
    </div>
    {showPeekControl && <div className="collaboration-card-peek" data-expanded={peekExpanded ? 'true' : 'false'} aria-hidden={!peekExpanded || undefined}>
      <div className="collaboration-card-peek-inner">
        <div className="collaboration-card-peek-body">
          {effectivePeekActivity && <div className={`collaboration-peek-trace${activityLive ? ' live' : ''} tone-${tone}`}><span className="activity-dot" aria-hidden="true">{tone === 'green' && !activityLive ? <Check size={9} strokeWidth={2.5}/> : null}</span><span title={effectivePeekActivity}>{effectivePeekActivity}</span></div>}
          {peekOutput && <pre className="collaboration-peek-output">{peekOutput}</pre>}
          {effectivePeekSummary && <p className="collaboration-peek-summary">{effectivePeekSummary}</p>}
          {peekFiles && peekFiles.length > 0 && <ul className="collaboration-peek-files" aria-label="涉及文件">{peekFiles.slice(0, 4).map(file => <li key={file} title={file}>{file}</li>)}{peekFiles.length > 4 && <li className="more">+{peekFiles.length - 4} 个文件</li>}</ul>}
          {activityNotice}
          <div className="collaboration-peek-actions">
            <TextButton disabled={disabled} onClick={onOpen}><ArrowUpRight size={13}/>打开详情</TextButton>
            {hasOutputs && <TextButton disabled={disabled} aria-label={`查看运行成果：${title}`} onClick={onOpenOutputs}><Files size={13}/>查看成果</TextButton>}
          </div>
        </div>
      </div>
    </div>}
    {!peekExpanded && hasOutputs && <div className="collaboration-card-foot"><TextButton disabled={disabled} aria-label={`查看运行成果：${title}`} onClick={onOpenOutputs}><Files size={13}/>查看成果</TextButton></div>}
    {open && children && <div className="collaboration-card-detail">{children}</div>}
  </article>;
}
