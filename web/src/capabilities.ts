/** Catalog evidence is independent of launch permission and installed-version matching. */
export type CapabilityStatus = 'supported' | 'unsupported' | 'unknown';
export type CapabilityClaim = { status: CapabilityStatus; verified: boolean };

export function capabilityLabel(capability: CapabilityClaim): string {
  if (capability.status === 'supported') return capability.verified ? '支持' : '声明支持 · 未实测';
  return capability.status === 'unsupported' ? '不支持' : '未知';
}

/** Unverified declarations must not borrow the green treatment of tested support. */
export function capabilityClass(capability: CapabilityClaim): string {
  return capability.status === 'supported' && !capability.verified ? 'declared' : capability.status;
}

const CAPABILITY_NAMES: Record<string, string> = {
  coordinator: '项目助手', worker: '协作助手', exact_resume: '精确恢复', structured_events: '结构化事件',
  pre_execution_approval: '执行前审批', disable_all_tools: '禁用全部工具', model_override: '模型覆盖', lab_tool_injection: 'Lab 工具注入',
};
export function capabilityName(key: string): string { return CAPABILITY_NAMES[key] ?? key; }
