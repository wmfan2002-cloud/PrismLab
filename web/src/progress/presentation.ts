import type { TaskSummary } from '../api';
import type { ProjectSnapshot, TaskStageView, WorkerCard } from '../chat/types';
import type { MaterialView } from '../materials/types';

const GOAL_CATEGORIES = new Set(['目标', '计划', '决定', 'goal', 'plan', 'decision']);
export function isGoalCategory(category: string) { return GOAL_CATEGORIES.has(category.toLowerCase()); }

/** Category is explicit user data; titles and file types do not imply an accepted result. */
export function groupProjectMaterials(items: MaterialView[]) {
  const sorted = [...items].sort((a, b) => BigInt(a.created_at_ms) === BigInt(b.created_at_ms) ? a.material_id.localeCompare(b.material_id) : BigInt(a.created_at_ms) > BigInt(b.created_at_ms) ? -1 : 1);
  return { goals: sorted.filter(item => isGoalCategory(item.category)), evidence: sorted.filter(item => !isGoalCategory(item.category)) };
}

/** Snapshot questions and delivery recovery are distinct items, not a count of tasks. */
export function projectQuestions(project: ProjectSnapshot) {
  const unanswered = project.pending_questions.filter(item => item.answer === null && !item.closed_reason);
  const delivery = project.question_history.filter(item => item.answer !== null && !item.closed_reason && item.native?.response_delivery === 'not_queued');
  return { unanswered, delivery };
}

/** Only recovery rows exposing at least one real user action belong in attention counts. */
export function actionableRecoveryItems(project: ProjectSnapshot) {
  return project.recovery_items.filter(item => item.can_resume || item.can_end || item.can_start_new);
}

/** Older snapshots may expose coordinator recovery without a recovery_items entry. */
export function unlistedCoordinatorRecovery(project: ProjectSnapshot) {
  return project.recovery && project.recovery.available !== false && !project.recovery_items.some(item => item.session_id === project.recovery!.session_id) ? project.recovery : null;
}

/** An executor's question is answered by the coordinator first; the user may answer it, but it is not waiting for them. */
export function waitsForCoordinator(
  project: ProjectSnapshot,
  question: { id?: string; task_id: string | null; run_id?: string | null; stage?: Pick<TaskStageView, 'waiting_on'> | null },
  workers?: readonly Pick<WorkerCard, 'task_id' | 'run_id' | 'stage'>[],
) {
  const matchedWorker = question.task_id && workers
    ? workers.find(item => item.task_id === question.task_id && (!question.run_id || !item.run_id || item.run_id === question.run_id))
    : undefined;
  const stage = question.stage !== undefined ? question.stage : matchedWorker?.stage ?? null;
  const run = question.run_id !== undefined
    ? question.run_id
    : (project.question_history.find(item => item.id === question.id)?.run_id ?? matchedWorker?.run_id ?? null);
  return !!question.task_id
    && !!project.coordinator
    && !project.recovery
    && stage?.waiting_on !== 'user'
    && (stage?.waiting_on === 'coordinator' || (typeof run === 'string' && run.length > 0));
}

/**
 * Strictly counts genuine user-actionable collaboration items:
 * 1. Pending approvals
 * 2. Unanswered questions genuinely waiting on the user (excluding coordinator-owned executor questions)
 * 3. Actionable recovery items (`can_resume || can_end || can_start_new`) + unlisted actionable coordinator recovery
 * 4. Pending handoff ONLY when `handoff_recovery != null`
 * Never counts stale `question_history` `not_queued` delivery records, non-actionable recovery rows, draft hiccups, or feed errors.
 */
export function projectAttentionCount(
  project: ProjectSnapshot,
  workers?: readonly Pick<WorkerCard, 'task_id' | 'run_id' | 'stage'>[],
) {
  const { unanswered } = projectQuestions(project);
  const userQuestions = unanswered.filter(item => !waitsForCoordinator(project, item, workers)).length;
  const recoveries = actionableRecoveryItems(project).length + (unlistedCoordinatorRecovery(project) ? 1 : 0);
  const handoff = project.handoff_pending && project.handoff_recovery != null ? 1 : 0;
  return userQuestions + project.pending_approvals.length + recoveries + handoff;
}

export function tasksNeedingAction(tasks: TaskSummary[]) {
  return tasks.filter(task => task.status === 'awaiting_review' || task.status === 'needs_attention' || task.status === 'awaiting_authorization');
}
