import { describe, expect, it, vi } from 'vitest';
import { ApiClient, type CommandResponse, type DispatchResponse } from '../api';
import { error, json, task } from '../test/fixtures';
import type { AuthorizationRevokeWrite, DispatchRule, DispatchRulePreview, DispatchRuleWrite, DispatchSelection, ExecutionPolicyState, ExecutionPolicyWrite, GovernedDispatchWrite, RunSideEffectCheck, SideEffectCheckWrite, TaskExecutionPolicy } from './types';

const version = '18446744073709551615';
const rule: DispatchRule = {
  rule_id: 'rule/?', version,
  definition: { name: '证据收集', primary_instance_id: 'primary', fallback_instance_ids: ['second', 'third'], allow_pre_start_fallback: true },
};
const policy: TaskExecutionPolicy = { version, rule_ref: { rule_id: rule.rule_id, version }, authorized_retry_limit: 2, per_run_max_turns: 6 };
const state: ExecutionPolicyState = { policy, used_retries: 1, remaining_retries: 1 };
const selection: DispatchSelection = {
  policy_version: version, rule_ref: policy.rule_ref,
  instance: { instance_id: 'second', version, label: '材料分析', runtime: 'pi' }, mode: 'fine',
  model: { kind: 'inherit', id: null, source: 'native' },
  tools: { strategy: 'native_inherited', builtin_tools: null, external_mcp: 'inherited_unknown', skills: 'inherited_unknown', selection_supported: false },
  per_run_max_turns: 6, project_max_turns_at_dispatch: 30, native_configuration_source: 'owned_instance_profile',
  skipped_candidates: [{ instance_id: 'primary', kind: 'confirmed_unavailable', reason: '未安装' }],
};
const preview: DispatchRulePreview = {
  status: 'selected', blockers: [], expected_version: version, policy, selection,
  candidates: [{ instance_id: 'primary', status: 'confirmed_unavailable', reason: '未安装' }, { instance_id: 'second', status: 'selected', reason: '获准备选' }],
};
const check: RunSideEffectCheck = {
  check_id: 'check-one', task_id: 'task/?中文', run_id: 'run/?',
  observed_state: { terminal: 'failed', dispatched_revision: 2, adopted_revisions: [2], delivered: true, started: true, unconfirmed_inputs: [{ message_id: 7, attempt: 1, state: 'indeterminate' }] },
  conclusion: 'safe_to_retry', evidence: ['原进程已结束，输出目录已核对。'], checker: { project: 'p/?', subject: 'local-user', role: 'User' },
};
const ruleWrite: DispatchRuleWrite = { command_id: 'save-rule', expected_version: '0', definition: rule.definition };
const policyWrite: ExecutionPolicyWrite = { command_id: 'save-policy', expected_version: version, expected_policy_version: '0', policy: { rule_ref: policy.rule_ref, authorized_retry_limit: 2, per_run_max_turns: 6 } };
const dispatchWrite: GovernedDispatchWrite = { command_id: 'dispatch', expected_version: version, revision: 2, reason: '核对后重试', expected_selection: selection, side_effect_check_id: check.check_id };
const checkWrite: SideEffectCheckWrite = { command_id: 'check', expected_version: version, check_id: check.check_id, observed_terminal_state: 'failed', conclusion: 'safe_to_retry', evidence: check.evidence };
const revokeWrite: AuthorizationRevokeWrite = { command_id: 'revoke', expected_version: version, reason: '重新核对选择' };
const currentTask = task({
  version, execution_policy: state,
  governed_authorizations: [{ authorization_id: 'authorization/?', revision: 2, consumed_by: 'retry-run', revoked: null, selection }],
  runs: [{ id: 'retry-run', instance_id: 'second', dispatched_revision: 2, adopted_revisions: [], delivered: false, started: false, exit: null, review_closed: false, reason: { kind: 'retry', after: check.run_id, reason: dispatchWrite.reason }, dispatch_selection: selection, side_effect_checks: [check] }],
});
const receipt: CommandResponse = { command_id: 'revoke', committed_version: version, task: currentTask };

describe('execution governance HTTP contracts', () => {
  it.each([
    ['legacy', '/api/v1/tasks', '/api/v1/projects/p%2F%3F'],
    ['project', '/api/v1/projects/p%2F%3F/task-records', '/api/v1/projects/p%2F%3F'],
    ['conversation', '/api/v1/projects/p%2F%3F/conversations/c%2F%3F/task-records', '/api/v1/projects/p%2F%3F/conversations/c%2F%3F'],
  ])('uses the %s scope, exact methods and string versions for every governance endpoint', async (scope, taskRoot, ruleRoot) => {
    const updatedPolicy: CommandResponse & { policy: TaskExecutionPolicy } = { ...receipt, command_id: policyWrite.command_id, policy };
    const dispatched: DispatchResponse = { ...receipt, command_id: dispatchWrite.command_id, run_id: 'retry-run' };
    const checked: CommandResponse & { check: RunSideEffectCheck } = { ...receipt, command_id: checkWrite.command_id, check };
    const responses = [{ items: [rule] }, rule, state, updatedPolicy, preview, dispatched, { items: [check] }, checked, receipt];
    const transport = vi.fn<typeof fetch>();
    responses.forEach(response => transport.mockResolvedValueOnce(json(response)));
    const client = new ApiClient('test-key', transport);
    const api = scope === 'conversation' ? client.forConversation('p/?', 'c/?') : scope === 'project' ? client.forProject('p/?') : client;
    const results = [
      await api.dispatchRules('p/?'), await api.saveDispatchRule('p/?', 'rule/?', ruleWrite),
      await api.taskExecutionPolicy('task/?中文'), await api.setTaskExecutionPolicy('task/?中文', policyWrite),
      await api.dispatchRulePreview('task/?中文', { revision: 2 }), await api.dispatchByRule('task/?中文', dispatchWrite),
      await api.runSideEffectChecks('task/?中文', 'run/?'), await api.recordRunSideEffectCheck('task/?中文', 'run/?', checkWrite),
      await api.revokeGovernedAuthorization('task/?中文', 'authorization/?', revokeWrite),
    ];
    expect(results).toEqual(responses);
    const taskPath = `${taskRoot}/task%2F%3F%E4%B8%AD%E6%96%87`;
    expect(transport.mock.calls.map(([path]) => path)).toEqual([
      `${ruleRoot}/dispatch-rules`, `${ruleRoot}/dispatch-rules/rule%2F%3F`, `${taskPath}/execution-policy`, `${taskPath}/execution-policy`,
      `${taskPath}/dispatch-preview`, `${taskPath}/dispatch-by-rule`, `${taskPath}/runs/run%2F%3F/side-effect-checks`,
      `${taskPath}/runs/run%2F%3F/side-effect-checks`, `${taskPath}/authorizations/authorization%2F%3F/revoke`,
    ]);
    expect(transport.mock.calls.map(([, init]) => [init?.method, init?.body])).toEqual([
      ['GET', undefined], ['PUT', JSON.stringify(ruleWrite)], ['GET', undefined], ['POST', JSON.stringify(policyWrite)],
      ['POST', JSON.stringify({ revision: 2 })], ['POST', JSON.stringify(dispatchWrite)], ['GET', undefined],
      ['POST', JSON.stringify(checkWrite)], ['POST', JSON.stringify(revokeWrite)],
    ]);
    for (const [, init] of transport.mock.calls) expect(init).toMatchObject({ headers: expect.objectContaining({ Authorization: 'Bearer test-key' }), credentials: 'omit', cache: 'no-store' });
  });

  it('previews an explicit instance without creating a policy or authorizing a dispatch', async () => {
    const noPolicy: ExecutionPolicyState = { policy: null, used_retries: 0, remaining_retries: 0 };
    const blocked: DispatchRulePreview = { status: 'needs_check', blockers: [], candidates: [{ instance_id: 'opencode/?', status: 'needs_check', reason: '可用性待确认' }], selection: null, expected_version: version, policy: null };
    const transport = vi.fn<typeof fetch>().mockResolvedValueOnce(json(noPolicy)).mockResolvedValueOnce(json(blocked));
    const api = new ApiClient('key', transport).forProject('p');
    expect(await api.taskExecutionPolicy('legacy-task')).toEqual(noPolicy);
    expect(await api.dispatchRulePreview('legacy-task', { revision: 1, instance_id: 'opencode/?' })).toEqual(blocked);
    expect(transport.mock.calls[1][1]?.body).toBe(JSON.stringify({ revision: 1, instance_id: 'opencode/?' }));
    expect(transport).toHaveBeenCalledTimes(2);
  });

  it('keeps the caller-owned frozen selection and omits a check for an initial run', async () => {
    const selected = { ...selection, rule_ref: null, policy_version: '0', instance: { ...selection.instance, runtime: 'opencode' }, skipped_candidates: [] };
    const initial: GovernedDispatchWrite = { command_id: 'initial', expected_version: version, revision: 1, reason: '首次执行', expected_selection: selected };
    const transport = vi.fn<typeof fetch>().mockResolvedValue(json({ ...receipt, run_id: 'initial-run' }));
    await new ApiClient('key', transport).forConversation('p', 'c').dispatchByRule('task', initial);
    expect(transport.mock.calls[0][1]?.body).toBe(JSON.stringify(initial));
    expect(initial.expected_selection).toBe(selected);
    expect(transport).toHaveBeenCalledTimes(1);
  });

  it('keeps pending requests attached to their original conversation and rejects a different Project', async () => {
    const transport = vi.fn<typeof fetch>().mockImplementation(async () => json(state));
    const api = new ApiClient('key', transport);
    const first = api.forConversation('p', 'first');
    const pending = first.taskExecutionPolicy('same-task');
    const second = api.forConversation('p', 'second');
    await second.taskExecutionPolicy('same-task'); await pending;
    await expect(first.dispatchRules('other-project')).rejects.toMatchObject({ code: 'conversation_scope_mismatch', status: 400 });
    expect(transport.mock.calls.map(([path]) => path)).toEqual([
      '/api/v1/projects/p/conversations/first/task-records/same-task/execution-policy',
      '/api/v1/projects/p/conversations/second/task-records/same-task/execution-policy',
    ]);
  });

  it.each([
    ['version_conflict', 409, false], ['side_effect_check_required', 409, false], ['forbidden', 403, false], ['service_unavailable', 503, true],
  ] as const)('preserves %s without automatically changing the selection or retrying', async (code, status, uncertain) => {
    const transport = vi.fn<typeof fetch>().mockResolvedValue(error(code, status));
    await expect(new ApiClient('key', transport).forProject('p').dispatchByRule('task', dispatchWrite)).rejects.toMatchObject({ code, status, uncertain });
    expect(transport).toHaveBeenCalledTimes(1);
  });

  it('reports an unknown write outcome without revoking or repeating the authorization', async () => {
    const transport = vi.fn<typeof fetch>().mockRejectedValue(new TypeError('network unavailable'));
    await expect(new ApiClient('key', transport).revokeGovernedAuthorization('task', 'authorization', revokeWrite)).rejects.toMatchObject({ code: 'network_error', uncertain: true });
    expect(transport).toHaveBeenCalledTimes(1);
  });
});
