import type { CoordinatorPreview } from '../chat/types';

export function coordinatorPreview(overrides: Partial<CoordinatorPreview> = {}): CoordinatorPreview {
  return { project_id: 'project-research', version: '5', from: { instance_id: 'old', label: '原主控', version: '1' }, to: { instance_id: 'next', label: '新主控', version: '2' }, executor_ids: [], mode: 'fine', requires_handoff: true, blockers: [], tasks: [
    { task_id: 'unstarted', title: '尚未开工的核查', version: '3', revision: 2, status: 'pending_execution', transfer: true, from_instance_id: 'old', to_instance_id: 'next', actions: [{ kind: 'revoke_authorization', run_id: null, authorization_id: 'old-grant' }, { kind: 'withdraw_dispatch', run_id: 'not-started-run', authorization_id: null }, { kind: 'rebind', run_id: null, authorization_id: null }] },
    { task_id: 'historical', title: '已完成的材料整理', version: '8', revision: 1, status: 'completed', transfer: false, from_instance_id: 'old', to_instance_id: 'old', actions: [] },
  ], summary: '核查任务沿用原要求与完成标准；历史材料整理保留原归属。', ...overrides };
}
