import type { TaskStatus } from '../api';
import type { ConversationSummary } from '../chat/types';

/** Current instance configuration, not a claim about a running model. */
export type TeamMember = {
  instance_id: string; version: string; label: string;
  runtime: string; runtime_label: string; model: string | null;
  configured_model?: string | null;
};
export type TeamWork = {
  task_id: string; title: string; status: TaskStatus;
  assignment: Pick<TeamMember, 'instance_id' | 'label' | 'runtime' | 'runtime_label'> | null;
};
export type TeamDetail = {
  coordinator: TeamMember | null; collaborators: TeamMember[];
  execution_active: boolean;
  total_tasks: number; task_counts: Record<TaskStatus, number>;
  attention: {
    questions: number; approvals: number; recoveries: number;
    /** Exact pending Lab request IDs; absent on older services. No question or approval content. */
    question_ids?: string[]; approval_ids?: string[];
  };
  work: TeamWork[]; work_total: number;
};
/** Closed teams retain their identity, but do not report invented empty detail. */
export type TeamOverviewItem = ConversationSummary & { detail: TeamDetail | null };
export type TeamOverview = { project_id: string; items: TeamOverviewItem[] };
