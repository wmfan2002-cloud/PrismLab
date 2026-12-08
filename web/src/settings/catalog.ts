import { getDesktopShellCapabilities, isDesktopShell } from './preferences';

export type ReleaseSettingsTab =
  | 'general'
  | 'appearance'
  | 'shortcuts'
  | 'agents'
  | 'providers'
  | 'collaboration'
  | 'browser'
  | 'system'
  | 'about';

export type DeveloperSettingsTab =
  | 'dev-roadmap'
  | 'dev-usage'
  | 'dev-extensions'
  | 'dev-workspaces'
  | 'dev-network'
  | 'dev-remote'
  | 'dev-privacy'
  | 'dev-i18n';

export type SettingsTab = ReleaseSettingsTab | DeveloperSettingsTab;

/** Release-facing settings have zero planned stub tabs; roadmap views live behind hidden Developer Mode. */
export type PlannedSettingsTab = never;

export const PLANNED_SETTINGS_TABS: ReadonlySet<SettingsTab> = new Set<SettingsTab>();

export const DEVELOPER_SETTINGS_TABS: ReadonlySet<SettingsTab> = new Set<SettingsTab>([
  'dev-roadmap',
  'dev-usage',
  'dev-extensions',
  'dev-workspaces',
  'dev-network',
  'dev-remote',
  'dev-privacy',
  'dev-i18n',
]);

export function isDeveloperSettingsTab(tab: SettingsTab): tab is DeveloperSettingsTab {
  return DEVELOPER_SETTINGS_TABS.has(tab);
}

export function isPlannedSettingsTab(tab: SettingsTab): tab is PlannedSettingsTab {
  return PLANNED_SETTINGS_TABS.has(tab);
}

export type LegacySettingsTab =
  | 'writers'
  | 'channels'
  | 'team'
  | 'reading'
  | 'notifications'
  | 'data'
  | 'usage'
  | 'extensions'
  | 'workspaces'
  | 'network'
  | 'remote'
  | 'privacy';

export type AnySettingsTab = SettingsTab | LegacySettingsTab;

const LEGACY_TAB_MAP: Record<string, SettingsTab> = {
  general: 'general',
  notifications: 'general',
  appearance: 'appearance',
  reading: 'appearance',
  shortcuts: 'shortcuts',
  usage: 'general',
  agents: 'agents',
  writers: 'agents',
  providers: 'providers',
  channels: 'providers',
  collaboration: 'collaboration',
  team: 'collaboration',
  extensions: 'general',
  workspaces: 'system',
  network: 'system',
  browser: 'browser',
  remote: 'system',
  privacy: 'system',
  system: 'system',
  data: 'system',
  about: 'about',
  'dev-roadmap': 'dev-roadmap',
  'dev-usage': 'dev-usage',
  'dev-extensions': 'dev-extensions',
  'dev-workspaces': 'dev-workspaces',
  'dev-network': 'dev-network',
  'dev-remote': 'dev-remote',
  'dev-privacy': 'dev-privacy',
  'dev-i18n': 'dev-i18n',
};

/** Maps both current and legacy tab identifiers onto the active settings architecture. */
export function normalizeSettingsTab(tab?: string | null, includeDeveloper = false): SettingsTab {
  if (!tab) return 'general';
  const mapped = LEGACY_TAB_MAP[tab] ?? 'general';
  if (!includeDeveloper && isDeveloperSettingsTab(mapped)) return 'about';
  return mapped;
}

const LEGACY_SETTING_ID_MAP: Record<string, string> = {
  'close-to-tray': 'close-behavior',
  'agent-config': 'agent-management',
  'agent-directory': 'agent-management',
};

/** Resolves legacy setting anchor IDs to their consolidated catalog entry ID. */
export function resolveSettingId(id: string): string {
  return LEGACY_SETTING_ID_MAP[id] ?? id;
}

export type SettingsGroupId = 'workbench' | 'agents' | 'system' | 'developer';

export type SettingsNavGroup = {
  id: SettingsGroupId;
  label: string;
  tabs: readonly SettingsTab[];
  developerOnly?: boolean;
};

export const SETTINGS_NAV_GROUPS: readonly SettingsNavGroup[] = [
  { id: 'workbench', label: '通用与界面', tabs: ['general', 'appearance', 'shortcuts'] },
  { id: 'agents', label: '智能体与模型', tabs: ['agents', 'providers', 'collaboration'] },
  { id: 'system', label: '工具与系统', tabs: ['browser', 'system', 'about'] },
];

export const DEVELOPER_NAV_GROUP: SettingsNavGroup = {
  id: 'developer',
  label: '开发视图 · 规划进度',
  developerOnly: true,
  tabs: [
    'dev-roadmap',
    'dev-usage',
    'dev-extensions',
    'dev-workspaces',
    'dev-network',
    'dev-remote',
    'dev-privacy',
    'dev-i18n',
  ],
};

export function getSettingsNavGroups(includeDeveloper = false): readonly SettingsNavGroup[] {
  return includeDeveloper ? [...SETTINGS_NAV_GROUPS, DEVELOPER_NAV_GROUP] : SETTINGS_NAV_GROUPS;
}

export type DesktopCapabilityKey = 'any' | 'tray' | 'pin' | 'keepAwake';
export type SettingEntry = {
  id: string;
  tab: SettingsTab;
  label: string;
  description: string;
  keywords: string;
  scope: string;
  planned?: boolean;
  desktopOnly?: boolean;
  desktopCapability?: DesktopCapabilityKey;
  webOnly?: boolean;
  developerOnly?: boolean;
};
export type SettingsLocation = { id: string; request: number };

export const SETTINGS_CATALOG: SettingEntry[] = [
  { id: 'desktop-window', tab: 'general', label: '桌面窗口', description: '关闭行为、置顶与防休眠', keywords: 'desktop window close tray pin always on top keep awake 桌面 窗口 托盘 关闭 置顶 防休眠 保持唤醒', scope: '桌面端应用', desktopOnly: true, desktopCapability: 'any' },
  { id: 'close-behavior', tab: 'general', label: '关闭窗口时', description: '每次询问、最小化到托盘或直接退出', keywords: 'close behavior tray minimize quit exit ask background desktop 托盘 关闭到托盘 最小化 直接退出 每次询问 后台', scope: '桌面端应用', desktopOnly: true, desktopCapability: 'tray' },
  { id: 'always-on-top', tab: 'general', label: '窗口置顶', description: '保持在其他窗口之上', keywords: 'always on top pin float window desktop 置顶 窗口置顶 浮窗', scope: '桌面端应用', desktopOnly: true, desktopCapability: 'pin' },
  { id: 'keep-awake', tab: 'general', label: '防休眠', description: '运行期间阻止系统空闲休眠', keywords: 'keep awake sleep caffeine idle power desktop 防休眠 保持唤醒 休眠 电源 模式', scope: '桌面端应用', desktopOnly: true, desktopCapability: 'keepAwake' },
  { id: 'notifications', tab: 'general', label: '后台通知', description: '问题与审批、失败、提交与完成', keywords: 'notification bell permission alert 提醒 权限 消息 通知', scope: '此应用／浏览器' },
  { id: 'notification-sound', tab: 'general', label: '后台提示音', description: '播放提示音', keywords: 'sound audio chime bell notification 提示音 声音 音效 提醒 试听', scope: '此应用／浏览器' },
  { id: 'show-status-bar', tab: 'general', label: '底部状态栏', description: '底部的连接、Git、活动与通知状态', keywords: 'status bar footer bottom git hide show 状态栏 底部 隐藏 显示', scope: '此应用／浏览器' },
  { id: 'appearance', tab: 'appearance', label: '外观模式', description: '跟随系统、浅色或深色', keywords: 'theme appearance light dark system 主题 颜色 夜间 日间', scope: '此应用／浏览器' },
  { id: 'theme-preset', tab: 'appearance', label: '配色预设', description: '岩灰、暖纸、鸢尾或深墨', keywords: 'theme preset palette slate paper iris graphite color 配色 预设 主题 风格 岩灰 暖纸 鸢尾 石墨', scope: '此应用／浏览器' },
  { id: 'surface-light', tab: 'appearance', label: '表面光照', description: '关闭、柔和或明亮', keywords: 'surface light lighting elevation shadow glass bloom 光照 阴影 高光 玻璃 层次 扁平 卡片 高光边线', scope: '此应用／浏览器' },
  { id: 'composer-skin', tab: 'appearance', label: '输入框皮肤', description: '默认、磨砂玻璃、棱镜微光或曜石质感', keywords: 'composer skin glass prism obsidian input 输入框 皮肤 磨砂 玻璃 棱镜 曜石 动效', scope: '此应用／浏览器' },
  { id: 'activity-trail', tab: 'appearance', label: '工作活跃轨迹', description: '关闭、轻柔脉动、边框流光或底部极光', keywords: 'activity trail beam aurora pulse fx 工作 活跃 轨迹 脉动 流光 极光 动效', scope: '此应用／浏览器' },
  { id: 'sidebar-beam', tab: 'appearance', label: '侧栏运行流光', description: '关闭、底部扫光或脉冲微光', keywords: 'sidebar beam sweep pulse fx 侧栏 运行 流光 扫光 脉冲 动效', scope: '此应用／浏览器' },
  { id: 'visual-fx-palette', tab: 'appearance', label: '流光色板', description: '棱镜四色、极光青紫、霓虹电光或跟随主题色', keywords: 'visual fx palette prism aurora neon accent 流光 色板 棱镜 极光 霓虹 主题色', scope: '此应用／浏览器' },
  { id: 'effort-spectrum', tab: 'appearance', label: '思考深度光谱渐变', description: '为思考深度档位显示语义光谱色阶', keywords: 'effort spectrum reasoning gradient thinking 思考 深度 光谱 渐变 档位', scope: '此应用／浏览器' },
  { id: 'progress-orb', tab: 'appearance', label: '3D 任务粒子球', description: '以 3D 粒子球直观呈现任务推进进度', keywords: 'progress orb 3d particle sphere agy 粒子球 进度 动效 任务', scope: '此应用／浏览器' },
  { id: 'ui-zoom', tab: 'appearance', label: '界面缩放', description: '80%–150%，含缩放快捷键', keywords: 'zoom scale ui size 缩放 比例 放大 缩小 重置 快捷键', scope: '此应用／浏览器' },
  { id: 'density', tab: 'appearance', label: '界面密度', description: '紧凑、舒适或宽松', keywords: 'density compact comfortable cozy 间距 布局 紧凑 舒适 宽松 消息 卡片 列表', scope: '此应用／浏览器' },
  { id: 'motion', tab: 'appearance', label: '减少动态效果', description: '关闭过渡、闪烁与滚动动画', keywords: 'motion animation accessibility 动画 无障碍 过渡 闪烁 滚动', scope: '此应用／浏览器' },
  { id: 'font-size', tab: 'appearance', label: '正文大小', description: '对话中的消息正文', keywords: 'font size text reading 字体 字号 阅读 正文', scope: '此应用／浏览器' },
  { id: 'reading-width', tab: 'appearance', label: '阅读宽度', description: '标准、宽或全宽', keywords: 'conversation width wide full reading 对话 宽度 阅读', scope: '此应用／浏览器' },
  { id: 'code-font', tab: 'appearance', label: '代码字体', description: '代码块、终端与差异对比的等宽字体', keywords: 'code font mono monospace jetbrains cascadia 代码 字体 等宽 中文', scope: '此应用／浏览器' },
  { id: 'code-size', tab: 'appearance', label: '代码字号', description: '12–15 px', keywords: 'code size font 12 13 14 15 代码 字号 大小 代码块 终端 输出', scope: '此应用／浏览器' },
  { id: 'tool-detail', tab: 'appearance', label: '对话过程细节', description: '完整过程、精简摘要或仅正文', keywords: 'tool detail transcript reasoning concise hidden 过程 工具 推理 摘要 正文 精简 错误 审批 提问', scope: '此应用／浏览器' },
  { id: 'shortcuts', tab: 'shortcuts', label: '快捷键', description: '搜索、设置、缩放与右侧栏', keywords: 'keyboard shortcuts command palette zoom 快捷 操作 搜索 右栏 缩放', scope: '此应用／浏览器' },
  { id: 'agent-management', tab: 'agents', label: 'Agent 管理', description: '检测、版本更新、入口路径、模型来源与原生登录', keywords: 'agent directory config detect install update version path model source login auth claude codex pi kimi opencode antigravity gemini 管理 目录 配置 检测 安装 更新 模型来源 登录', scope: '本机 Agent' },
  { id: 'provider-accounts', tab: 'providers', label: 'AI 提供商账户', description: '官方订阅账号、原生登录与 Google / Antigravity 授权', keywords: 'provider account subscription oauth login anthropic openai google antigravity gemini copilot kimi opencode cursor grok deepseek qwen zhipu minimax volcengine 提供商 账户 账号 订阅 认证 登录 套餐', scope: '本机账户' },
  { id: 'channels', tab: 'providers', label: 'API 渠道', description: '本机 Magpie 网关、API 提供方、端点、密钥与模型', keywords: 'api channel magpie gateway provider endpoint key model proxy import 渠道 网关 代理 测试 连接 检查 导入', scope: '本机全部项目' },
  { id: 'collaboration-team', tab: 'collaboration', label: '协作偏好', description: '新对话未选用预设时的默认成员、模型与分工', keywords: 'team collaboration preference default member model role description parallel gather 团队 协作 偏好 全局默认 默认 成员 分工 默认模型 并行 回流', scope: '本机全部项目' },
  { id: 'builtin-browser', tab: 'browser', label: '内置浏览器与工具', description: '内置浏览器（CDP）、Draw.io 画板、PDF 图表标注与精选科研技能', keywords: 'browser cdp drawio mermaid pdf bbox katex orx skill workbench 浏览器 画板 标注 证据 科研技能 工具 工作台', scope: '本机工作台' },
  { id: 'lab-service', tab: 'system', label: '本地服务与诊断', description: '连接状态、应用更新、刷新与诊断包', keywords: 'service connection refresh diagnostics export update 服务 连接 刷新 诊断 导出 更新 项目 日志', scope: '本机服务' },
  { id: 'backups', tab: 'system', label: '备份与恢复', description: '备份配置与 Lab 状态，预览恢复内容', keywords: 'backup restore export local 备份 恢复 导出 数据', scope: '本机配置与 Lab 状态' },
  { id: 'storage', tab: 'system', label: '存储位置', description: '工作区、配置、状态与日志的位置', keywords: 'storage folder path log cache directory 存储 路径 目录 日志', scope: '本机；工作区跟随当前项目' },
  { id: 'lab-exit', tab: 'system', label: '退出 Lab', description: '离开页面或停止本地后台服务', keywords: 'quit exit shutdown stop service lab 退出 停止 服务 后台', scope: '本机服务', webOnly: true },
  { id: 'about-updates', tab: 'about', label: '关于与更新', description: '当前版本、应用更新与本地优先架构说明', keywords: 'about version update diagnostics architecture 关于 版本 更新 架构 诊断', scope: '应用信息' },
];

export const DEVELOPER_SETTINGS_CATALOG: SettingEntry[] = [
  { id: 'dev-roadmap', tab: 'dev-roadmap', label: '开发进度总览', description: '全盘功能已实装与规划中状态一览', keywords: 'developer roadmap progress status dev 开发 进度 路线图 看板 规划', scope: '开发视图', developerOnly: true },
  { id: 'dev-usage', tab: 'dev-usage', label: '用量与额度（规划）', description: '全局 Token 趋势、多厂商额度与成本导出', keywords: 'usage quota token cost budget export 用量 额度 费用 统计 导出 规划', scope: '开发视图', developerOnly: true },
  { id: 'dev-extensions', tab: 'dev-extensions', label: '插件与扩展（规划）', description: 'Hook 生命周期钩子、斜杠命令与扩展目录', keywords: 'extension plugin hook slash command marketplace 插件 扩展 钩子 命令 目录 规划', scope: '开发视图', developerOnly: true },
  { id: 'dev-workspaces', tab: 'dev-workspaces', label: '工作区与清理（规划）', description: '默认目录、缓存归档与快照自动清理策略', keywords: 'workspace cleanup cache archive git worktree 工作区 清理 缓存 归档 规划', scope: '开发视图', developerOnly: true },
  { id: 'dev-network', tab: 'dev-network', label: '网络与代理（规划）', description: '全局 HTTP/SOCKS5 代理、Agent 环境变量透传与回环规则', keywords: 'network proxy http socks no_proxy cert 网络 代理 环境变量 回环 证书 规划', scope: '开发视图', developerOnly: true },
  { id: 'dev-remote', tab: 'dev-remote', label: '远程连接与 SSH（规划）', description: 'SSH 远端主机、WSL 映射与目录同步隧道', keywords: 'remote ssh wsl host tunnel sync 远程 主机 跳板 隧道 同步 规划', scope: '开发视图', developerOnly: true },
  { id: 'dev-privacy', tab: 'dev-privacy', label: '隐私与安全（规划）', description: '自定义脱敏规则、命令白名单与审计保留策略', keywords: 'privacy security redact allowlist audit 隐私 安全 脱敏 白名单 审计 规划', scope: '开发视图', developerOnly: true },
  { id: 'dev-i18n', tab: 'dev-i18n', label: '多语言（i18n · 规划）', description: '界面中英文切换、错误文案本地化与区域格式', keywords: 'i18n language locale english chinese translation 多语言 国际化 英文 中文 语言 规划', scope: '开发视图', developerOnly: true },
];

export const SETTING_TAB_LABELS: Record<SettingsTab, string> = {
  general: '常规与窗口',
  appearance: '外观与阅读',
  shortcuts: '快捷键',
  agents: 'Agent 管理',
  providers: '模型与服务商',
  collaboration: '协作偏好',
  browser: '内置浏览器与工具',
  system: '系统与数据',
  about: '关于与更新',
  'dev-roadmap': '开发进度总览',
  'dev-usage': '用量与额度',
  'dev-extensions': '插件与扩展',
  'dev-workspaces': '工作区与清理',
  'dev-network': '网络与代理',
  'dev-remote': '远程连接与 SSH',
  'dev-privacy': '隐私与安全',
  'dev-i18n': '多语言（i18n）',
};

/**
 * Returns settings entries visible in the current environment.
 * When `includeDesktop` is omitted, filters desktop-only entries against live desktop shell capabilities.
 */
export function getSettingsCatalog(includeDesktop?: boolean, includeDeveloper = false): SettingEntry[] {
  const base = includeDeveloper ? [...SETTINGS_CATALOG, ...DEVELOPER_SETTINGS_CATALOG] : SETTINGS_CATALOG;
  if (includeDesktop === true) return base.filter(item => !item.webOnly);
  if (includeDesktop === false) return base.filter(item => !item.desktopOnly);
  const desktop = isDesktopShell();
  const capabilities = getDesktopShellCapabilities();
  return base.filter(item => {
    if (item.webOnly && desktop) return false;
    if (!item.desktopOnly) return true;
    if (!capabilities.available) return false;
    switch (item.desktopCapability) {
      case 'tray': return capabilities.tray;
      case 'pin': return capabilities.pin;
      case 'keepAwake': return capabilities.keepAwake;
      default: return capabilities.available;
    }
  });
}

export function searchSettings(query: string, includeDesktop?: boolean, includeDeveloper = false): SettingEntry[] {
  const words = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  return getSettingsCatalog(includeDesktop, includeDeveloper).filter(item =>
    words.every(word => `${item.label} ${item.description} ${item.keywords} ${SETTING_TAB_LABELS[item.tab]}`.toLocaleLowerCase().includes(word)),
  );
}
