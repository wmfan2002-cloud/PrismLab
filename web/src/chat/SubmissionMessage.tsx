import { CornerUpLeft, FileText } from 'lucide-react';
import { Button } from '../ui';
import TaskLine from './TaskLine';
import { useDisclosure } from './transcript/context';
import type { AgentInstance, Message } from './types';

type Submission = { summary: string; artifacts: string[]; checks: string[]; remaining_work: string[]; revision: number; applied: boolean; outcome?: SubmissionOutcome };
const FIELDS = ['summary', 'artifacts', 'checks', 'remaining_work', 'revision', 'applied'];
export type SubmissionOutcome = 'completed' | 'blocked' | 'no_change';
/** How the executor said the work ended, when it is not plainly done. */
export const OUTCOME_NOTE: Partial<Record<SubmissionOutcome, string>> = { blocked: '受阻', no_change: '无需改动' };

/** Only the server-recognized executor submission envelope is a result; ordinary message JSON remains prose. */
export function submissionMessage(message: Message): Submission | null {
  if (message.author !== 'executor' || message.kind !== 'submission' || message.display_text == null) return null;
  try {
    const value: unknown = JSON.parse(message.text);
    if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
    const record = value as Record<string, unknown>;
    const outcome = record.outcome;
    if (outcome !== undefined && outcome !== 'completed' && outcome !== 'blocked' && outcome !== 'no_change') return null;
    if (Object.keys(record).length !== FIELDS.length + (outcome === undefined ? 0 : 1) || !FIELDS.every(key => key in record)
      || typeof record.summary !== 'string' || typeof record.applied !== 'boolean'
      || !Number.isInteger(record.revision) || (record.revision as number) < 1
      || !['artifacts', 'checks', 'remaining_work'].every(key => Array.isArray(record[key]) && (record[key] as unknown[]).every(item => typeof item === 'string'))) return null;
    return record as Submission;
  } catch { return null; }
}

/**
 * A returned result as one line: who submitted and the summary. The line unfolds the full submission (summary,
 * artifacts, checks, unfinished items); inside the task's own record, where it is the outcome, it starts unfolded.
 */
export default function SubmissionMessage({ submission, author, messageId, anchorKey, onOpenTask, onOpenOutputs }: {
  submission: Submission; author?: AgentInstance; messageId?: string; anchorKey?: string; onOpenTask?: () => void; onOpenOutputs?: () => void;
}) {
  const [open, toggle] = useDisclosure(`submission:${messageId ?? `${submission.revision}:${submission.summary}`}`, !onOpenTask);
  const name = author?.label ?? '执行者';
  const groups = [{ label: '产物', values: submission.artifacts, code: true }, { label: '检查', values: submission.checks }, { label: '未完成项', values: submission.remaining_work }];
  return <TaskLine icon={CornerUpLeft} label={`提交结果 · r${submission.revision}：${name}，${submission.summary}`} runtime={author?.runtime} name={name} text={submission.summary} anchorKey={anchorKey}
    notes={<>{submission.outcome && OUTCOME_NOTE[submission.outcome] && <small className={submission.outcome === 'blocked' ? 'warning' : undefined}>{OUTCOME_NOTE[submission.outcome]}</small>}{submission.revision > 1 && <small>r{submission.revision}</small>}{!submission.applied && <small className="warning">提交已保存 · 等待运行证据</small>}</>}
    onMain={toggle} expanded={open} chevron secondary={onOpenTask ? { label: '查看任务', onClick: onOpenTask } : undefined}
    detail={open ? <section className="submission-message" aria-label={`提交结果 · r${submission.revision}`}>
      <p className="submission-message-result">{submission.summary}</p>
      {groups.some(group => group.values.length) && <dl>{groups.filter(group => group.values.length).map(group => <div key={group.label}><dt>{group.label}</dt><dd><ul>{group.values.map((value, index) => <li key={index}>{group.code ? <code>{value}</code> : value}</li>)}</ul></dd></div>)}</dl>}
      {onOpenOutputs && <div><Button size="sm" variant="quiet" icon={<FileText size={14}/>} onClick={onOpenOutputs}>查看运行成果</Button></div>}
    </section> : undefined}/>;
}
