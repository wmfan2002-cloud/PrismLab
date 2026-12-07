import { Fragment, memo, useId, type ReactNode } from 'react';
import { ChevronRight } from 'lucide-react';
import type { ActivitySummary, TurnState } from '../feed/types';
import ApprovalBadge from './ApprovalBadge';
import { useDisclosure, useTranscript } from './context';
import { activityDuration, activityIcon, activityStatus, activityStatusHelp, activityTitle, diffStat, diffStatText, kindOf, type Label } from './presentation';
import { stripAnsi } from './activity/ansiSpans';
import CommandView from './activity/CommandView';
import FieldsView from './activity/FieldsView';
import FileChangeView from './activity/FileChangeView';
import LabToolView from './activity/LabToolView';
import OutputBlock from './activity/OutputBlock';
import PlanView from './activity/PlanView';

export function rowMeta(activity: ActivitySummary) {
  const stat = diffStat(activity); const duration = activityDuration(activity);
  return [activity.exit_code !== null && activity.exit_code !== 0 && kindOf(activity) === 'command' ? `退出码 ${activity.exit_code}` : null, stat ? diffStatText(stat) : null, duration?.text ?? null].filter(Boolean).join(' · ');
}

function firstErrorLine(activity: ActivitySummary, limit = 140): string | null {
  const raw = activity.output_preview?.text;
  if (!raw) return null;
  const line = stripAnsi(raw).split(/\r?\n/).map(part => part.trim()).find(Boolean);
  if (!line) return null;
  const chars = [...line];
  return chars.length > limit ? `${chars.slice(0, limit).join('')}…` : line;
}

/** One collapsed line (icon, verb, object, meta, status text); the button toggles a kind-specific detail panel. */
function ActivityRow({ activity, turnState, children, subactivityCount = 0, subactivityState, subactivityExpanded = false, parentUnlinked = false, nestedDepth = 0 }: {
  activity: ActivitySummary; turnState: TurnState | null; children?: ReactNode; subactivityCount?: number;
  subactivityState?: Label; subactivityExpanded?: boolean; parentUnlinked?: boolean; nestedDepth?: number;
}) {
  const [open, toggle] = useDisclosure(activity.id, subactivityExpanded || subactivityState?.tone === 'attention' || subactivityState?.tone === 'failed'); const panel = useId();
  const { onOpenApproval, instances, workers } = useTranscript();
  const title = activityTitle(activity, instances, workers); const status = activityStatus(activity, turnState);
  const kind = kindOf(activity);
  const stat = diffStat(activity);
  const duration = activityDuration(activity);
  const exitText = activity.exit_code !== null && activity.exit_code !== 0 && kind === 'command' ? `退出码 ${activity.exit_code}` : null;
  const metaParts: ReactNode[] = [];
  if (exitText) metaParts.push(<span key="exit" className="activity-meta-error">{exitText}</span>);
  if (stat) {
    metaParts.push(
      <span key="diff" className="activity-meta-diff">
        {stat.additions !== null && <span className="diff-stat-add">+{stat.additions}</span>}
        {stat.additions !== null && stat.deletions !== null && ' '}
        {stat.deletions !== null && <span className="diff-stat-del">−{stat.deletions}</span>}
      </span>,
    );
  }
  if (duration) metaParts.push(<span key="dur" className="activity-meta-duration">{duration.text}</span>);
  const hasHighSignalMeta = Boolean(exitText || stat);
  const hasFields = activity.input.length > 0 || (activity.flags.hidden_fields ?? 0) > 0 || activity.flags.unsupported_shape;
  const hasOutput = activity.output_preview != null;
  const hasFiles = activity.files.length > 0 || activity.flags.private_file;
  const hasChildren = subactivityCount > 0;
  const hasError = activity.status === 'failed' || (activity.exit_code !== null && activity.exit_code !== 0);
  const hasKindBody = kind === 'command' || (kind === 'plan' && !!activity.plan) || (kind === 'lab_tool' && !!activity.task_id);
  const hasBody = hasFields || hasOutput || hasFiles || hasChildren || hasError || hasKindBody || !!activityStatusHelp(activity, turnState) || parentUnlinked;
  const errorPreview = !open && activity.status === 'failed' ? firstErrorLine(activity) : null;
  // Completed is the calm default for tool calls (silent, clean mono duration only); plans keep "已更新".
  const showStatus = !(status.tone === 'success' && kind !== 'plan');
  const Icon = activityIcon(activity);
  const rowContent = <>
    <Icon className="activity-icon" size={14} aria-hidden/>
    <span className="activity-verb">{title.verb}</span>
    {title.object && <span className={`activity-object${title.mono ? ' mono' : ''}`} title={title.object}>{title.object}</span>}
    {metaParts.length > 0 && <span className="activity-meta" data-signal={hasHighSignalMeta ? 'high' : 'low'}>{metaParts.map((part, index) => <Fragment key={index}>{index > 0 && <span className="activity-meta-sep"> · </span>}{part}</Fragment>)}</span>}
    {showStatus && <span className="activity-status"><span className="activity-dot" aria-hidden/><span className="activity-status-text" title={status.label}>{status.label}</span></span>}
    {hasBody && <ChevronRight className="activity-chevron" size={14} aria-hidden/>}
  </>;
  return <div className={`activity-row tone-${status.tone}${hasBody ? '' : ' is-static'}`} data-kind={kind} data-status={activity.status} data-transcript-anchor={`activity:${activity.id}`} data-native-depth={nestedDepth}>
    {hasBody ? <button type="button" className="activity-trigger" aria-expanded={open} aria-controls={subactivityCount ? open ? `${panel} ${panel}-children` : `${panel}-children` : open ? panel : undefined} onClick={toggle}>
      {rowContent}
    </button> : <div className="activity-trigger activity-static" title={activity.tool_name}>
      {rowContent}
    </div>}
    {errorPreview && <p className="activity-error-preview" title={errorPreview}>{errorPreview}</p>}
    {subactivityCount > 0 && <p className={`activity-subactivity-summary tone-${subactivityState?.tone ?? 'muted'}`}>{subactivityCount} 项子活动{subactivityState && ` · ${subactivityState.label}`}</p>}
    {/* Only an undecided approval offers "查看并决定"; once decided the row's status text carries the outcome. */}
    {activity.status === 'awaiting_approval' && <ApprovalBadge approvalId={activity.approval_id} onOpenApproval={onOpenApproval} showLabel={false}/>}
    {hasBody && <div className="transcript-accordion" data-open={open ? 'true' : 'false'}>
      <div className="transcript-accordion-inner">
        {open && <div className="activity-panel" id={panel}>{parentUnlinked && <p className="activity-status-help">父调用尚未关联</p>}<ActivityBody activity={activity} turnState={turnState}/></div>}
      </div>
    </div>}
    {subactivityCount > 0 && <div className="activity-child-items" id={`${panel}-children`} data-activity-children hidden={!open}>{children}</div>}
  </div>;
}
export default memo(ActivityRow);

export function ActivityBody({ activity, turnState }: { activity: ActivitySummary; turnState: TurnState | null }) {
  const kind = kindOf(activity); const help = activityStatusHelp(activity, turnState); const duration = activityDuration(activity);
  const hideEmptyFields = activity.output_preview != null || activity.files.length > 0;
  return <>
    {help && <p className="activity-status-help">{help}</p>}
    {kind === 'command' ? <CommandView activity={activity} turnState={turnState}/>
      : kind === 'file_change' ? <FileChangeView activity={activity}/>
      : kind === 'lab_tool' ? <LabToolView activity={activity}/>
      : kind === 'plan' && activity.plan ? <PlanView plan={activity.plan} truncated={activity.flags.unsupported_shape}/>
      : <><FieldsView fields={activity.input} flags={activity.flags} hideWhenEmpty={hideEmptyFields}/><OutputBlock activity={activity}/></>}
    <p className="activity-facts"><span>工具 <code>{activity.tool_name}</code></span>{kind !== 'command' && duration && <span>耗时 {duration.text}（{duration.source}）</span>}</p>
  </>;
}
