import type { ProjectSnapshot } from '../chat/types';
import type { TurnState } from '../chat/feed/types';
export type ScheduledCheckState = 'scheduled' | 'held' | 'awaiting_approval' | 'queuing' | 'queued' | 'accepted' | 'running' | 'turn_ended' | 'delivery_failed' | 'reconcile' | 'cancelled';
export type ScheduledCheck = {
  check_id: string; task_id: string; run_id: string; revision: number; session_id: string; instance_id: string;
  due_at_ms: number; text: string; state: ScheduledCheckState; reason: string | null; approval_id: string | null;
  message_id: string | null; turn_id: string | null; turn_state: TurnState | null; created_mode: 'automatic' | 'fine';
  run_turn_limit: number | null; run_turns_at_schedule: number; project_turn_limit: number | null;
  rule_ref: { rule_id: string; version: string } | null; created_at_ms: number | null; observed_at_ms: number | null; can_cancel: boolean;
};
export type ScheduledCheckTarget = { task_id: string; run_id: string; revision: number; task_version: string; available: boolean; reason: string | null; run_turn_limit: number | null; used_run_turns: number };
export type ScheduledCheckOverview = { items: ScheduledCheck[]; target: ScheduledCheckTarget | null };
export type ScheduledCheckWrite = { command_id: string; expected_version: string; check_id: string; run_id: string; revision: number; expected_task_version: string; due_at_ms: string; text: string };
export type ScheduledCheckReceipt = { check: ScheduledCheck; project: ProjectSnapshot };
export const CHECK_LABEL: Record<ScheduledCheckState, string> = { scheduled: '已预约', held: '等待原条件', awaiting_approval: '已到期 · 待批准', queuing: '正在保存输入', queued: '已入原运行队列', accepted: '原生已接收', running: '检查轮次运行中', turn_ended: '检查轮次已结束', delivery_failed: '投递失败', reconcile: '输入待核对', cancelled: '已取消' };
export function checkReason(code: string | null) {
  if (!code) return null;
  const reasons: Record<string, string> = {
    task_ended: '原任务已结束，请先重新打开或继续，再重新预约。', run_ended: '原运行已结束，请先继续原任务并选择新运行。',
    revision_changed: '要求已修订，检查仍绑定旧修订，请核对后重新预约。', revision_authorization: '原运行尚未获准采用这一修订。',
    assignment_changed: '原派工来源已改变，请在原任务中核对。', member_assignment: '原成员分派尚待确认。', member_source_pending: '原派工来源尚待恢复。',
    session_changed: '原登记会话已不属于此运行，请核对后重新预约。', session_reconcile: '原登记会话需要核对恢复。', input_reconcile: '原输入结果待核对，不会自动重放。',
    run_stopping: '原运行正在停止，请等准确退出并核对。', conversation_paused: '对话已暂停，到期项保留，恢复后按原授权推进。', task_paused: '任务已暂停，到期项保留，恢复后按原授权推进。',
    authorization_required: '原模型或原生配置授权已关闭。', project_budget: '原对话的轮次预算已用尽。', budget: '原运行的轮次预算已用尽。', reported_budget: '原用量预算阻断，请核对原预算。',
    cost_reservation: '原费用预算暂不能为检查预留额度。', usage_unknown: '原运行用量未知，请核对原预算。', resume_required: '请在原运行的恢复入口恢复登记会话。', dependencies: '等待原任务依赖满足。',
    user_cancelled: '你已取消本次预约。', user_denied: '你未批准本次到期检查。',
    input_too_long: '检查内容加标识超过 16 KiB，请删减后重新预约。', input_invalid: '检查输入不符合原运行要求，请核对后重新预约。',
  };
  return reasons[code] ?? '原运行条件尚未满足，请查看原任务与运行。';
}
