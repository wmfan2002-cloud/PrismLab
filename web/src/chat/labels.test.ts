import { describe, expect, it } from 'vitest';
import { instances } from '../test/chatFixtures';
import { AVAILABILITY, answererName, approvalStatusLabel, approvalTitle, displayPath, instanceName, instanceRuntimeLabel, isNativeRuntime, modeLabel, runtimeLabel } from './labels';
import { plan } from '../test/customizationFixtures';

describe('user-facing names', () => {
  it('keeps plan identity and confirmation receipts distinct from a new execution approval', () => {
    const approval = { id: 'a', instance_id: 'codex-one', task_id: null, kind: 'plan', summary: '请求摘要', proposed_plan: plan() };
    expect(approvalTitle(approval)).toBe('证据比较'); expect(approvalStatusLabel(approval)).toBe('待确认工作计划');
    expect(approvalStatusLabel({ ...approval, plan_tasks_created: true })).toBe('计划已生成 · 确认结果待补送');
    expect(approvalStatusLabel({ ...approval, recorded_decision: 'deny' })).toBe('退回通知待重试');
    expect(approvalTitle({ ...approval, proposed_plan: null }, '任务名称')).toBe('任务名称'); expect(approvalTitle({ ...approval, proposed_plan: null })).toBe('请求摘要');
  });
  it('distinguishes an unknown runtime check from a confirmed missing or incompatible runtime', () => {
    expect(AVAILABILITY.needs_check).toBe('状态待核对');
    expect(AVAILABILITY.missing).toBe('未安装'); expect(AVAILABILITY.unsupported).toBe('当前能力不支持');
  });
  it('names runtimes, modes and instances, and keeps missing instance names explicit', () => {
    expect(runtimeLabel('claude')).toBe('Claude Code'); expect(runtimeLabel('codex')).toBe('Codex'); expect(runtimeLabel('opencode')).toBe('opencode');
    expect(modeLabel('fine')).toBe('精细模式'); expect(modeLabel('automatic')).toBe('自动模式');
    expect(instanceName(instances, 'codex-one')).toBe('分析实例'); expect(instanceName(instances, 'removed-instance')).toBe('助手名称未记录');
    expect(instanceName(instances, null)).toBe('用户直接操作'); expect(instanceName(instances, undefined, '未指定')).toBe('未指定');
  });
  it('keeps the dedicated runtime labels and shows a catalog Agent by its catalog name, else its identifier', () => {
    expect(instanceRuntimeLabel({ runtime: 'codex', runtime_label: 'Codex CLI' })).toBe('Codex'); expect(instanceRuntimeLabel({ runtime: 'claude' })).toBe('Claude Code');
    expect(instanceRuntimeLabel({ runtime: 'opencode', runtime_label: 'OpenCode' })).toBe('OpenCode'); expect(instanceRuntimeLabel({ runtime: 'deleted-custom' })).toBe('deleted-custom');
    expect(isNativeRuntime('codex')).toBe(true); expect(isNativeRuntime('claude')).toBe(true); expect(isNativeRuntime('kimi')).toBe(false);
  });
  it('names the answerer of a question from the recorded role', () => {
    expect(answererName(instances, 'user')).toBe('用户'); expect(answererName(instances, 'coordinator:claude-one')).toBe('主控 审查实例');
    expect(answererName(instances, 'codex-one')).toBe('分析实例'); expect(answererName(instances, 'coordinator:gone')).toBe('主控（名称未记录）');
  });
  it('drops only the Windows extended-length prefix from displayed paths', () => {
    expect(displayPath('\\\\?\\D:\\work\\project')).toBe('D:\\work\\project'); expect(displayPath('\\\\?\\UNC\\server\\share')).toBe('\\\\?\\UNC\\server\\share');
    expect(displayPath('/home/user/project')).toBe('/home/user/project');
  });
});
