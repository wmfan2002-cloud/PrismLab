import { describe, expect, it } from 'vitest';
import { capabilityClass, capabilityLabel, capabilityName } from './capabilities';

describe('capability evidence presentation', () => {
  it('requires real verification for a supported badge but keeps other assessment meanings', () => {
    expect(capabilityLabel({ status: 'supported', verified: false })).toBe('声明支持 · 未实测');
    expect(capabilityLabel({ status: 'supported', verified: true })).toBe('支持');
    expect(capabilityClass({ status: 'supported', verified: false })).toBe('declared');
    expect(capabilityClass({ status: 'supported', verified: true })).toBe('supported');
    for (const verified of [false, true]) {
      expect(capabilityLabel({ status: 'unsupported', verified })).toBe('不支持');
      expect(capabilityLabel({ status: 'unknown', verified })).toBe('未知');
      expect(capabilityClass({ status: 'unsupported', verified })).toBe('unsupported');
    }
  });
  it('names the eight recorded capabilities and keeps future keys readable', () => {
    expect(['coordinator', 'worker', 'exact_resume', 'structured_events', 'pre_execution_approval', 'disable_all_tools', 'model_override', 'lab_tool_injection'].map(capabilityName))
      .toEqual(['项目助手', '协作助手', '精确恢复', '结构化事件', '执行前审批', '禁用全部工具', '模型覆盖', 'Lab 工具注入']);
    expect(capabilityName('future_capability')).toBe('future_capability');
  });
});
