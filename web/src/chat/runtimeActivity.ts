import { isTerminalTurn } from './transcript/presentation';
import type { TurnState } from './feed/types';
import type { ProjectSnapshot, WorkerCard } from './types';
import { workerStartupFailure } from '../execution/startupFailure';

/** A display threshold, never an execution timeout or permission to send another turn. */
export const QUIET_AFTER_MS = 2 * 60 * 1000;

export function quietDuration(state: TurnState | null | undefined, lastActivity: number | null | undefined, now: number): number | null {
  if (state !== 'running' || lastActivity == null || !Number.isFinite(lastActivity)) return null;
  const elapsed = now - lastActivity;
  return elapsed >= QUIET_AFTER_MS ? elapsed : null;
}

type Actor = { instance_id: string; task_id: string | null; run_id?: string | null };

/** Only this actor's real question/approval suppresses inactivity; another worker's request is independent. */
export function runtimeWaitReason(project: ProjectSnapshot, actor: Actor): 'question' | 'approval' | null {
  const owns = (record: { instance_id: string; task_id: string | null; run_id?: string | null }) =>
    record.instance_id === actor.instance_id && record.task_id === actor.task_id
    && (!actor.run_id || !record.run_id || record.run_id === actor.run_id);
  const pending = project.pending_questions.some(question => {
    if (question.answer !== null || question.closed_reason) return false;
    const record = project.question_history.find(item => item.id === question.id);
    return record ? owns(record) : question.task_id === actor.task_id;
  });
  const delivering = project.question_history.some(question => owns(question) && !question.closed_reason
    && question.native && question.native.response_delivery !== 'resolved');
  if (pending || delivering) return 'question';
  return project.pending_approvals.some(owns) ? 'approval' : null;
}

export function canObserveCoordinator(project: ProjectSnapshot): boolean {
  if (!project.coordinator || project.status === 'paused' || project.status === 'needs_attention' || project.recovery || project.handoff_pending) return false;
  if (project.coordinator_process && project.coordinator_process.state !== 'running') return false;
  const actor = { instance_id: project.coordinator.instance_id, task_id: null };
  return !runtimeWaitReason(project, actor);
}

export function canObserveWorker(project: ProjectSnapshot, worker: WorkerCard): boolean {
  if (project.status === 'paused' || !worker.instance_id || !worker.run_id || !worker.started || worker.exit || worker.withdrawal
    || workerStartupFailure(worker) || worker.control !== 'active' || worker.pending_question || worker.submitted) return false;
  if (['completed', 'cancelled', 'paused', 'withdrawn', 'needs_attention', 'awaiting_review', 'awaiting_authorization', 'pending_execution'].includes(worker.status)) return false;
  if (worker.turn_state && isTerminalTurn(worker.turn_state)) return false;
  if (project.recovery_items.some(item => item.task_id === worker.task_id && item.run_id === worker.run_id)) return false;
  return !runtimeWaitReason(project, { instance_id: worker.instance_id, task_id: worker.task_id, run_id: worker.run_id });
}
