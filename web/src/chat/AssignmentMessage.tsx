import { CornerDownRight } from 'lucide-react';
import type { Requirements } from '../api';
import { RequirementView } from '../ui';
import TaskLine from './TaskLine';
import { useDisclosure } from './transcript/context';
import type { AgentInstance, Message } from './types';

type Assignment = { task: string; run: string; revision: number; requirements: Requirements };
const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);
const strings = (value: unknown): value is string[] => Array.isArray(value) && value.every(item => typeof item === 'string');

/** Only display a server-recognized assignment whose exact task/run match the message metadata. */
export function assignmentMessage(message: Message): Assignment | null {
  if (message.author !== 'coordinator' || message.kind !== 'text' || message.display_text == null || !message.task_id || !message.run_id) return null;
  if (message.target_run !== undefined && message.target_run !== message.run_id) return null;
  try {
    const value: unknown = JSON.parse(message.text);
    if (!object(value) || Object.keys(value).length !== 4 || value.task !== message.task_id || value.run !== message.run_id || !Number.isInteger(value.revision) || (value.revision as number) < 1 || !object(value.requirements)) return null;
    const r = value.requirements;
    if (Object.keys(r).some(key => !['goal', 'work_scope', 'deliverables', 'acceptance_criteria', 'fine_rules'].includes(key)) || typeof r.goal !== 'string' || typeof r.work_scope !== 'string' || !strings(r.deliverables) || !strings(r.acceptance_criteria)) return null;
    if (r.fine_rules != null) {
      const rules = r.fine_rules;
      if (!object(rules)) return null;
      if (rules.mode === 'all_ask') { if (Object.keys(rules).length !== 1) return null; }
      else if (rules.mode !== 'task_approved' || Object.keys(rules).length !== 3 || !strings(rules.edit_roots) || !Array.isArray(rules.test_commands)
        || !rules.test_commands.every(command => object(command) && Object.keys(command).length === 2 && typeof command.directory === 'string' && typeof command.command === 'string')) return null;
    }
    return value as Assignment;
  } catch { return null; }
}

/**
 * One dispatched task as a single line: who received it and its goal. The line opens the task (its live state, run
 * record and requirements live there); the requirements also unfold in place. `delivery` is passed only while the
 * delivery is not settled, so a normal dispatch carries no status text.
 */
export default function AssignmentMessage({ assignment, recipient, delivery, anchorKey, onOpenTask }: {
  assignment: Assignment; recipient?: AgentInstance; delivery?: string; anchorKey?: string; onOpenTask?: () => void;
}) {
  const [open, toggle] = useDisclosure(`assignment:${assignment.task}:${assignment.run}:${assignment.revision}`);
  const goal = assignment.requirements.goal; const name = recipient?.label ?? '执行者';
  return <TaskLine icon={CornerDownRight} label={`任务派发 · r${assignment.revision}：派给 ${name}，${goal}`} runtime={recipient?.runtime} name={name} text={goal} anchorKey={anchorKey}
    notes={<>{assignment.revision > 1 && <small>r{assignment.revision}</small>}{delivery && <small className="warning">{delivery}</small>}</>}
    onMain={onOpenTask ?? toggle} expanded={onOpenTask ? undefined : open} chevron={!!onOpenTask}
    secondary={onOpenTask ? { label: open ? '收起要求' : '任务要求', onClick: toggle, expanded: open } : undefined}
    detail={open ? <RequirementView value={assignment.requirements}/> : undefined}/>;
}
