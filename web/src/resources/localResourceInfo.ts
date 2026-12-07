const NOTES: Record<string, string> = {
  native_skill_required: '包含脚本或其他附件，可由原 Agent 使用；当前文本包导入不复制这些文件。',
  linked_skill_content: '技能包内部含链接，保留在原 Agent 中使用。',
  skill_package_too_large: '技能包超过当前导入容量，保留在原 Agent 中使用。',
  skill_entry_too_large: 'SKILL.md 超过当前文本包的 64 KiB 导入上限，可继续由原 Agent 使用。',
  unsupported_skill_package: '当前文本包导入不支持这个目录格式，保留在原 Agent 中使用。',
  native_configuration_required: '包含当前导入不支持的原生配置项，保留在原 Agent 中使用。',
  unsupported_transport: '此连接方式暂不支持复制到资源库，保留原配置。',
  unsupported_configuration: '当前导入尚不支持此配置格式，保留原配置。',
  unreadable: '暂时无法读取，检查文件访问权限后刷新。',
  too_large: '配置文件超过读取容量。',
  invalid_configuration: '配置文件格式无法读取，其余来源仍可查看。',
  truncated: '目录超过本轮读取数量，当前显示已读取的资源。',
};

export function localResourceNote(code: string | null) { return code ? NOTES[code] ?? '请沿用原 Agent 中的配置。' : ''; }
