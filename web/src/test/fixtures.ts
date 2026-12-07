import type { AttemptObservation, Audit, Requirements, SessionSummary, TaskDetail, Workspace } from '../api';

export const requirements: Requirements = {
  goal: '比较检索方法的证据质量', work_scope: '阅读现有材料，不执行实验。',
  deliverables: ['方法对比报告', '来源清单'], acceptance_criteria: ['结论有来源', '局限有记录'],
};
export function task(overrides: Partial<TaskDetail> = {}): TaskDetail {
  return {
    id: 'task-one', project_id: 'research', coordinator_id: null, version: '1',
    status: 'awaiting_authorization', control: 'active',
    current_revision: { number: 1, requirements, reason: null },
    run_count: 0, submission_count: 0, available_actions: ['revise', 'pause', 'cancel'],
    revisions: [{ number: 1, requirements, reason: null }], runs: [], submissions: [], ...overrides,
  };
}
export const workspace: Workspace = { project_id: 'research', workspace: 'D:\\projects\\research', capabilities: { task_editing: true, agent_execution: false, coordinator_chat: false } };
export const observation: AttemptObservation = {
  source_kind: 'direct_local', attribution: 'lab_channel', runtime_version: '0.1-test', resumed: true,
  channel_id: 'research', channel_version: '3', channel_label: '研究渠道', provider_label: 'Vendor', protocol: 'openai-responses',
  base_host: 'vendor.example', channel_model: 'channel-model', requested_model: 'channel-model', requested_provider: 'prismlab',
  confirmed: true, observed_model: 'native-model', observed_provider: 'prismlab', observed_at_ms: 1, confirmed_at_ms: 2,
};
export const session: SessionSummary = { session_id: 'lab-one', version: '4', instance_id: 'reviewer', runtime: 'codex', runtime_version: '0.1-test', native_confirmed: true, attempt_count: 2, current_attempt: { id: 'attempt-two', kind: 'resume', state: 'active', run_binding: { task: 'task-one', run: 'run-one', revision: 1 }, observation } };
export const audit: Audit = { sequence: '1', command_id: 'command-create', operation: 'create', version: '1' };
export function json(body: unknown, status = 200) { return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } }); }
export function error(code: string, status: number) { return json({ error: { code, message: `服务错误：${code}` } }, status); }
