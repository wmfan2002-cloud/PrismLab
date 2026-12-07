import type { ConversationSummary, ProjectSnapshot } from '../chat/types';
import type { TeamOverviewItem } from './types';

export const CONVERSATION_STATUS: Record<ConversationSummary['status'], string> = {
  closed: '未打开', idle: '就绪', running: '进行中', paused: '已暂停', needs_attention: '待处理',
};

/** Stable key for one conversation of one project; the default conversation has no id of its own. */
export const conversationKey = (project: Pick<ProjectSnapshot, 'project_id' | 'conversation_id'>) => JSON.stringify([project.project_id, project.conversation_id ?? 'default']);

/** A team needs the user when it waits for an answer, approval, recovery, review or authorization. */
export function teamHasAttention(team: TeamOverviewItem) {
  const detail = team.detail;
  return team.status === 'needs_attention' || !!detail && (detail.attention.questions > 0 || detail.attention.approvals > 0 || detail.attention.recoveries > 0 || detail.task_counts.awaiting_review > 0 || detail.task_counts.needs_attention > 0 || detail.task_counts.awaiting_authorization > 0);
}

export function teamHasExecution(team: TeamOverviewItem) { return team.detail?.execution_active === true; }
