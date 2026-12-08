import type { ChipTone } from '../ui';
import type { AgentEntry, AgentInstallMethod, AntigravityAuthMode, ApiAuth, ApiProtocol, AppliedStatus, CatalogPlatform, ChannelView, CheckKind, CheckSource, ConfigRuntime, DiscoveryItem, FieldDisplay, InstallShell, LocalCondition, OperationState } from './types';

export const PROTOCOL: Record<ApiProtocol, string> = { 'anthropic-messages': 'Anthropic Messages', 'openai-responses': 'OpenAI Responses', 'openai-chat': 'OpenAI Chat Completions' };
export const AUTH: Record<ApiAuth, string> = { 'x-api-key': 'x-api-key 请求头', bearer: 'Bearer 令牌', none: '无认证' };
export const MODEL_SOURCE: Record<string, string> = {
  native_alias: '原生别名',
  native_config: '本机配置',
  native_cache: '本机缓存',
  native_session: '原生会话',
  channel: '工作台渠道',
};
export function defaultProtocol(runtime: string): ApiProtocol {
  if (runtime === 'claude') return 'anthropic-messages';
  if (runtime === 'codex') return 'openai-responses';
  return 'openai-chat';
}
export function defaultAuth(runtime: string): ApiAuth {
  return runtime === 'claude' ? 'x-api-key' : 'bearer';
}
export const RUNTIME: Record<ConfigRuntime, string> = { claude: 'Claude Code', codex: 'Codex', opencode: 'OpenCode', pi: 'Pi', kimi: 'Kimi Code', qwen: 'Qwen Code', codebuddy: 'CodeBuddy', copilot: 'GitHub Copilot', droid: 'Droid', 'grok-build': 'Grok Build', dsh: 'DeepSeek Harness' };
export const pairedConfig = (runtime: ConfigRuntime) => ['pi', 'codebuddy', 'copilot', 'dsh'].includes(runtime);
export const SHELL: Record<InstallShell, string> = { powershell: 'PowerShell', cmd: 'CMD', posix_sh: 'POSIX sh' };
export const PLATFORM: Record<Exclude<CatalogPlatform, 'any'>, string> = { windows: 'Windows', macos: 'macOS', linux: 'Linux' };
export const INSTALL_METHOD: Record<AgentInstallMethod, string> = {
  self: '内置自更新',
  npm: 'npm 全局安装',
  bun: 'Bun 全局安装',
  pnpm: 'pnpm 全局安装',
  brew: 'Homebrew',
  unknown: '官方安装指引',
};

/** `current` describes the channel in use when Lab does not manage the fields (a managed target names its channel). */
export const APPLIED: Record<AppliedStatus, { label: string; tone: ChipTone; detail: string; current: string }> = {
  unmanaged: { label: '未由 Lab 管理', tone: 'neutral', detail: '本机配置保持原样，Lab 尚未写入任何字段。', current: '无（未由 Lab 写入）' },
  managed: { label: 'Lab 管理中', tone: 'teal', detail: 'Lab 已写入所选渠道并记录了这些字段的原值，可随时恢复。', current: '由 Lab 写入' },
  restored: { label: '已恢复原配置', tone: 'blue', detail: 'Lab 写入过的字段已还原为首次写入前的值。', current: '无（已恢复原配置）' },
  released: { label: '已停止管理', tone: 'muted', detail: 'Lab 不再跟踪这些字段；本机文件保持停止管理时的内容，原值备份仍保留在私有目录。', current: '不再由 Lab 跟踪（文件保留停止管理时写入的设置）' },
};

export const OPERATION: Record<OperationState, { label: string; tone: ChipTone }> = {
  sending: { label: '进行中', tone: 'teal' }, succeeded: { label: '已完成', tone: 'green' }, failed: { label: '未通过', tone: 'amber' }, outcome_unknown: { label: '结果未知', tone: 'amber' },
};

export const CHECK_KIND: Record<CheckKind, { label: string; summary: string }> = {
  local_conditions: { label: '本地条件检查', summary: '不联网，核对渠道字段、协议与本机配置。' },
  models: { label: '获取模型列表', summary: '会联网并使用此渠道的密钥，个别服务可能计费。' },
  minimal_request: { label: '最小请求', summary: '会联网向所选模型发送一次“hi”（不含项目内容），可能产生费用。' },
};

export const SOURCE: Record<CheckSource, string> = {
  direct_local: '直接沿用本机配置', copy_local: 'Lab 私有副本', private_login: 'Lab 私有登录', environment_only: '仅继承环境',
};

const CONDITION: Record<string, string> = {
  channel_fields: '渠道字段', native_protocol: '协议与认证', native_configuration_and_drift: '本机配置与外部修改',
  selected_source_configuration: '所选来源的配置', executable_and_version: '入口与实际版本', authentication_validity: '认证是否有效',
  restricted_mode: '受限模式条件', native_launch: '实际启动',
};
export function conditionLabel(code: string) { return CONDITION[code] ?? code; }
export const CONDITION_STATUS: Record<LocalCondition['status'], { label: string; tone: ChipTone }> = { passed: { label: '通过', tone: 'green' }, blocked: { label: '阻断', tone: 'amber' }, unknown: { label: '未知', tone: 'neutral' } };

const CHECK_CODE: Record<string, string> = {
  timeout: '请求超时，提供方可能已收到请求，请稍后再试。', transport: '网络连接失败或中断，提供方可能已收到请求，请检查网络后再试。',
  proxy_connect_failed: '代理连接失败，请检查代理是否可用、是否允许连接目标端口。',
  proxy_authentication_required: '代理要求认证，请改用无需账号密码的代理。',
  proxy_forbidden: '代理拒绝连接目标，请检查代理访问规则。',
  certificate_untrusted: '证书不受信任（不支持企业私有 CA），请改用证书受信任的地址。',
  unauthorized: '提供方拒绝了认证（401），请核对密钥或认证方式。', forbidden: '提供方拒绝访问（403），请核对账号权限。',
  rate_limited: '提供方限流（429），请稍后再试。', redirect_blocked: '提供方返回了重定向，请改填最终地址。',
  response_too_large: '响应超过 1 MiB 上限，请核对端点。', invalid_response: '响应不符合所选协议，请核对端点和协议。',
  unsupported_encoding: '响应使用了不支持的压缩编码。', pagination_limit: '模型列表超过 20 页或 5000 项上限，结果已截断。',
  invalid_pagination: '模型列表的分页信息无效。', http_status: '提供方返回了错误状态码，请核对端点后再试。',
  unsupported_protocol: '所选 Agent 不支持此协议或认证方式。', native_configuration_invalid: '本机配置损坏、格式不受支持或存在冲突设置，请修正后重新检查。',
  config_drift: '本机配置已在 Lab 外修改，Lab 不会覆盖。', conditions_unknown: '登录与实际启动情况尚未核对。',
  outcome_unknown: '结果无法确认，请求可能已经发出。',
};
export function checkCodeLabel(code: string) { return CHECK_CODE[code] ?? '检查结果无法识别，原始代码见详情。'; }
/** False for a code this build has no sentence for: callers put the code itself in a collapsed 「详情」. */
export function checkCodeKnown(code: string) { return Object.hasOwn(CHECK_CODE, code); }

export const UNAVAILABLE_REASON: Record<string, string> = {
  acl_unavailable: '无法为私有配置目录设置仅本人可访问的权限。',
  invalid_root: '渠道配置根目录不安全，或与工作区、私有状态目录重叠。',
  storage_schema_unsupported: '私有配置文件来自不受支持的版本，为避免覆盖未读取。',
  storage_unavailable: '私有配置文件无法读取或已损坏。',
  worker_unavailable: '初始化任务异常结束。',
};

const DIAGNOSTIC: Record<string, string> = {
  filesystem_unavailable: '部分搜索位置不可访问。', unsupported_entry: '找到的入口类型不受支持。', identity_unverified: '同名程序的包身份未能核实。',
  node_missing: '找到 npm 入口，但缺少 Node.js。', invalid_metadata: '包元数据无效。',
  invalid_document: '文件不是有效的单条目录文档。', unsafe_or_unreadable_file: '文件不可读，或是链接/重解析点/硬链接。',
  file_too_large: '文件超过 128 KiB。', too_many_files: '目录内文件超过 64 项，整批未加载。', id_conflict: '与内置或其他自定义条目的标识冲突，已全部拒绝。',
};
export function diagnosticLabel(code: string) { return DIAGNOSTIC[code] ?? code; }
export const INTEGRATION: Record<AgentEntry['integration_status'], string> = { integrated: '已接入协作', experimental: '实验性 · 未实测', driver_pending: '驱动待合入', not_integrated: '尚未接入协作' };

/** Why a channel cannot be written into a runtime's native configuration, or null when it can. */
export function incompatibility(runtime: ConfigRuntime, channel: Pick<ChannelView, 'protocol' | 'auth' | 'default_model' | 'key_mask' | 'header_masks'>): string | null {
  if (runtime === 'claude' && channel.protocol !== 'anthropic-messages') return 'Claude Code 只支持 Anthropic Messages 协议。';
  if (runtime === 'claude' && channel.auth === 'none') return 'Claude Code 需要 x-api-key 或 Bearer 认证。';
  if (runtime === 'codex' && channel.protocol !== 'openai-responses') return channel.protocol === 'openai-chat' ? 'Codex 只支持 Responses；此渠道是 Chat Completions，不能应用。' : 'Codex 只支持 OpenAI Responses 协议。';
  if (runtime === 'codex' && channel.auth === 'x-api-key') return 'Codex 的提供方只支持 Bearer 令牌或无认证。';
  if ((runtime === 'kimi' || runtime === 'qwen') && (channel.protocol !== 'openai-chat' || channel.auth !== 'bearer')) return `${RUNTIME[runtime]} 需要 Chat Completions 协议和 Bearer 令牌。`;
  if (runtime === 'codebuddy' && (channel.protocol === 'anthropic-messages' || channel.auth !== 'bearer')) return 'CodeBuddy 需要 Chat Completions 或 Responses 协议，以及 Bearer 令牌。';
  if (runtime === 'copilot' && channel.protocol !== 'anthropic-messages' && channel.auth === 'x-api-key') return 'Copilot 的 OpenAI 连接需要 Bearer 令牌或无认证。';
  if (runtime === 'droid' && channel.protocol !== 'anthropic-messages' && channel.auth === 'x-api-key') return 'Droid 的 OpenAI 连接需要 Bearer 令牌或无认证。';
  if (runtime === 'grok-build' && channel.protocol !== 'anthropic-messages' && channel.auth === 'x-api-key') return 'Grok Build 的 OpenAI 连接需要 Bearer 令牌或无认证。';
  if (runtime === 'opencode' || runtime === 'pi' || runtime === 'dsh') {
    if (channel.protocol === 'anthropic-messages' && channel.auth !== 'x-api-key') return `${RUNTIME[runtime]} 的 Anthropic 连接需要 x-api-key 认证。`;
    if (channel.protocol !== 'anthropic-messages' && channel.auth !== 'bearer') return `${RUNTIME[runtime]} 的 OpenAI 连接需要 Bearer 令牌。`;
  }
  if (Object.keys(channel.header_masks ?? {}).length > 0 && ['qwen', 'codebuddy', 'copilot', 'droid', 'grok-build', 'dsh'].includes(runtime)) return `${RUNTIME[runtime]} 的当前渠道适配尚未接入额外请求头。`;
  if (!channel.default_model) return '应用前请在渠道中选择默认模型。';
  if (channel.auth !== 'none' && !channel.key_mask) return '此认证方式需要先保存密钥。';
  return null;
}

/** Display of one preview side: absent and masked values are labelled, never guessed. */
export function fieldValue(display: FieldDisplay) {
  if (display.kind === 'absent') return '（无）';
  if (display.kind === 'masked') return '已掩码';
  return typeof display.value === 'string' ? display.value : JSON.stringify(display.value);
}

/** Built-in entries carry capability evidence; agents.d entries are normalized to all-unknown without evidence. */
export function isCustomAgent(agent: AgentEntry) {
  const capabilities = Object.values(agent.capabilities ?? {});
  return agent.config_writer === 'none' && agent.integration_status === 'not_integrated' && agent.automatic_only
    && capabilities.length > 0 && capabilities.every(item => item.status === 'unknown' && (item.evidence?.length ?? 0) === 0);
}

export function currentPlatform(): Exclude<CatalogPlatform, 'any'> {
  const navigatorWithData = navigator as Navigator & { userAgentData?: { platform?: string } };
  const name = `${navigatorWithData.userAgentData?.platform ?? ''} ${navigator.platform ?? ''} ${navigator.userAgent ?? ''}`.toLowerCase();
  if (name.includes('win')) return 'windows';
  if (name.includes('mac')) return 'macos';
  return 'linux';
}

export function fileManagerLabel(platform: Exclude<CatalogPlatform, 'any'> = currentPlatform()): string {
  if (platform === 'windows') return '资源管理器';
  if (platform === 'macos') return '访达';
  return '文件管理器';
}
