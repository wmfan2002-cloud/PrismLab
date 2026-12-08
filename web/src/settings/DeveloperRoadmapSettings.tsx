import { useState } from 'react';
import {
  ArrowRight,
  BarChart3,
  Bell,
  BookOpen,
  Bot,
  CheckCircle2,
  Coins,
  Compass,
  Download,
  FolderOpen,
  Gauge,
  GitBranch,
  Globe,
  HardDrive,
  Info,
  KeyRound,
  Keyboard,
  Languages,
  Lock,
  Network,
  Palette,
  Puzzle,
  Server,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Terminal,
  Users,
  Waypoints,
  Zap,
  type LucideIcon,
} from 'lucide-react';
import { Button, StatusChip } from '../ui';
import type { DeveloperSettingsTab, SettingsTab } from './catalog';

type RowTint = 'blue' | 'purple' | 'amber' | 'green' | 'teal' | 'slate';
type CapabilityStatus = 'implemented' | 'partial' | 'planned';

type RoadmapItem = {
  title: string;
  description: string;
  icon: LucideIcon;
  tint: RowTint;
  status: CapabilityStatus;
  entryLabel?: string;
  targetTab?: SettingsTab;
  openResources?: boolean;
};

type RoadmapSectionSpec = {
  settingId: string;
  title: string;
  subtitle: string;
  summaryStatus: CapabilityStatus;
  implemented: readonly RoadmapItem[];
  planned: readonly RoadmapItem[];
};

type OverviewCapability = {
  id: string;
  title: string;
  description: string;
  icon: LucideIcon;
  tint: RowTint;
  status: CapabilityStatus;
  targetTab: SettingsTab;
  actionLabel: string;
};

const OVERVIEW_CAPABILITIES: readonly OverviewCapability[] = [
  {
    id: 'core-general',
    title: '常规与桌面窗口',
    description: '关闭到托盘 / 每次询问 / 退出、窗口置顶、防休眠、后台通知与状态栏。',
    icon: SlidersHorizontal,
    tint: 'blue',
    status: 'implemented',
    targetTab: 'general',
    actionLabel: '打开页面',
  },
  {
    id: 'core-appearance',
    title: '外观、动效与阅读',
    description: '深浅主题、配色预设、输入框皮肤、活跃轨迹、流光色板、思考深度光谱与字号密度。',
    icon: Palette,
    tint: 'purple',
    status: 'implemented',
    targetTab: 'appearance',
    actionLabel: '打开页面',
  },
  {
    id: 'core-shortcuts',
    title: '快捷键体系',
    description: '命令面板、设置跳转、缩放、侧栏与右侧抽屉快捷键。',
    icon: Keyboard,
    tint: 'slate',
    status: 'implemented',
    targetTab: 'shortcuts',
    actionLabel: '打开页面',
  },
  {
    id: 'core-agents',
    title: 'Agent 发现、安装指引与多运行时适配',
    description: '26+ CLI 检测、原生登录终端、配置写入/漂移保护、动态模型与思考等级。',
    icon: Bot,
    tint: 'teal',
    status: 'implemented',
    targetTab: 'agents',
    actionLabel: '打开页面',
  },
  {
    id: 'core-providers',
    title: 'AI 提供商账户与 API 渠道（Magpie）',
    description: '官方订阅登录（含 Antigravity OAuth）、API 渠道管理、连通性检查与本机同步。',
    icon: KeyRound,
    tint: 'blue',
    status: 'implemented',
    targetTab: 'providers',
    actionLabel: '打开页面',
  },
  {
    id: 'core-collaboration',
    title: '多 Agent 协作偏好与团队预设',
    description: '默认成员组合、并行上限、分工规则与会话级动态切换。',
    icon: Users,
    tint: 'green',
    status: 'implemented',
    targetTab: 'collaboration',
    actionLabel: '打开页面',
  },
  {
    id: 'core-browser',
    title: '内置浏览器、Draw.io 画板与 PDF 证据标注',
    description: 'Chromium/Edge CDP 自动化与人工接管、Draw.io/Mermaid 画布、PDF 图表框选与锚定评论。',
    icon: Compass,
    tint: 'purple',
    status: 'implemented',
    targetTab: 'browser',
    actionLabel: '打开页面',
  },
  {
    id: 'core-system',
    title: '本地服务、备份恢复与脱敏诊断',
    description: '服务状态、离线备份与同路径恢复、存储路径与脱敏诊断包导出。',
    icon: Server,
    tint: 'teal',
    status: 'implemented',
    targetTab: 'system',
    actionLabel: '打开页面',
  },
  {
    id: 'core-about',
    title: '在线更新与版本日志',
    description: '自动检测官网/GitHub Release 新版本、应用内下载安装与双语变更日志。',
    icon: Info,
    tint: 'green',
    status: 'implemented',
    targetTab: 'about',
    actionLabel: '打开页面',
  },
  {
    id: 'dev-usage',
    title: '用量与额度总览',
    description: '单对话用量与原生额度已落地；跨项目趋势汇总、重置提醒与导出规划中。',
    icon: Gauge,
    tint: 'amber',
    status: 'partial',
    targetTab: 'dev-usage',
    actionLabel: '查看明细',
  },
  {
    id: 'dev-extensions',
    title: '插件与扩展生态',
    description: '按需 Skills 与远程 MCP OAuth 已落地；Hook 钩子、自定义斜杠命令与社区目录规划中。',
    icon: Puzzle,
    tint: 'purple',
    status: 'partial',
    targetTab: 'dev-extensions',
    actionLabel: '查看明细',
  },
  {
    id: 'dev-workspaces',
    title: '工作区默认策略与自动清理',
    description: '多项目切换与路径重绑已落地；默认根目录、快照自动归档与缓存清理策略规划中。',
    icon: FolderOpen,
    tint: 'blue',
    status: 'partial',
    targetTab: 'dev-workspaces',
    actionLabel: '查看明细',
  },
  {
    id: 'dev-network',
    title: '全局网络与代理',
    description: '渠道检查 HTTP 代理与 MCP 代理透传已落地；全局 SOCKS5 与向 Agent 下发代理规划中。',
    icon: Network,
    tint: 'teal',
    status: 'partial',
    targetTab: 'dev-network',
    actionLabel: '查看明细',
  },
  {
    id: 'dev-privacy',
    title: '隐私策略与高级安全规则',
    description: '私有目录凭据隔离、自动脱敏与精细审批已落地；自定义脱敏规则与命令白名单规划中。',
    icon: ShieldCheck,
    tint: 'green',
    status: 'partial',
    targetTab: 'dev-privacy',
    actionLabel: '查看明细',
  },
  {
    id: 'dev-i18n',
    title: '多语言国际化（i18n）',
    description: '公开英文 README/CHANGELOG 已就绪；应用内中英文实时切换与后端错误本地化规划中。',
    icon: Languages,
    tint: 'blue',
    status: 'planned',
    targetTab: 'dev-i18n',
    actionLabel: '查看明细',
  },
  {
    id: 'dev-remote',
    title: '远程连接、SSH 与 WSL 映射',
    description: 'SSH 远端主机、跳板机隧道与 WSL 运行时路径映射尚在规划阶段。',
    icon: Waypoints,
    tint: 'amber',
    status: 'planned',
    targetTab: 'dev-remote',
    actionLabel: '查看明细',
  },
];

const MODULE_SPECS: Record<Exclude<DeveloperSettingsTab, 'dev-roadmap'>, RoadmapSectionSpec> = {
  'dev-usage': {
    settingId: 'dev-usage',
    title: '用量与额度',
    subtitle: '对照当前已落地的对话级用量能力与待实现的全局统计/提醒规划。',
    summaryStatus: 'partial',
    implemented: [
      {
        title: '单对话 Token 与费用统计',
        description: '对话右侧栏「用量」已支持展示当前会话各 Agent 的输入、输出、缓存与上报费用。',
        icon: BarChart3,
        tint: 'green',
        status: 'implemented',
        entryLabel: '对话右侧栏 → 用量',
      },
      {
        title: '原生上报额度消费',
        description: '仅消费各运行时原生报告的额度事实，不借用外部凭据抓取，支持按需开启预算上限。',
        icon: Gauge,
        tint: 'green',
        status: 'implemented',
        entryLabel: '主对话预算配置',
      },
    ],
    planned: [
      {
        title: '跨项目与多厂商额度总览页',
        description: '在设置内聚合全部工作区的周期剩余额度、Token 曲线与各运行时成本对比。',
        icon: Gauge,
        tint: 'blue',
        status: 'planned',
      },
      {
        title: '配额重置静默提醒',
        description: '接近配额阈值或周期重置时发送桌面通知提醒，不自动续作已暂停任务。',
        icon: Bell,
        tint: 'amber',
        status: 'planned',
      },
      {
        title: '计费币种折算与脱敏导出',
        description: '支持统一展示币种并将脱敏后的成本明细导出为 CSV / JSON。',
        icon: Coins,
        tint: 'teal',
        status: 'planned',
      },
    ],
  },
  'dev-extensions': {
    settingId: 'dev-extensions',
    title: '插件与扩展',
    subtitle: '对照已落地的 Skills / MCP 资源体系与后续扩展钩子规划。',
    summaryStatus: 'partial',
    implemented: [
      {
        title: '按需 Skills 注入与公开仓库导入',
        description: '按任务相关性自动组合核心 SKILL.md，支持公开仓库匿名预览导入与高风险启用审阅。',
        icon: BookOpen,
        tint: 'green',
        status: 'implemented',
        openResources: true,
        entryLabel: '打开资源库',
      },
      {
        title: '远程 MCP OAuth 与按需加载',
        description: '默认按需加载 MCP 服务，支持逐服务浏览器 OAuth 授权与凭据隔离保存。',
        icon: Puzzle,
        tint: 'green',
        status: 'implemented',
        openResources: true,
        entryLabel: '打开资源库',
      },
    ],
    planned: [
      {
        title: 'Hook 生命周期脚本钩子',
        description: '在任务派发、结果提交或文件变更节点挂载受控的本机校验脚本。',
        icon: Zap,
        tint: 'purple',
        status: 'planned',
      },
      {
        title: '自定义斜杠命令模板',
        description: '将高频研究步骤与提示模板注册为可复用的工作台快捷指令。',
        icon: Terminal,
        tint: 'blue',
        status: 'planned',
      },
      {
        title: '社区扩展目录与权限管理',
        description: '按领域浏览社区扩展，在导入前提供源码与外发权限完整预览。',
        icon: Globe,
        tint: 'teal',
        status: 'planned',
      },
    ],
  },
  'dev-workspaces': {
    settingId: 'dev-workspaces',
    title: '工作区与清理',
    subtitle: '对照已落地的工作区迁移/备份能力与待实现的自动清理策略。',
    summaryStatus: 'partial',
    implemented: [
      {
        title: '多项目隔离、工作区重绑与离线备份',
        description: '支持 Project 间完全隔离、目录移动后无损重绑、以及同路径预览恢复。',
        icon: HardDrive,
        tint: 'green',
        status: 'implemented',
        targetTab: 'system',
        entryLabel: '前往系统与数据',
      },
      {
        title: '时间旅行快照与回滚',
        description: '支持关键轮次前自动快照、差异预览与受保护恢复。',
        icon: GitBranch,
        tint: 'green',
        status: 'implemented',
        entryLabel: '对话右侧栏 → 时间线',
      },
    ],
    planned: [
      {
        title: '默认新建项目根目录',
        description: '配置新工作区的默认父目录与初始化命名约定。',
        icon: FolderOpen,
        tint: 'blue',
        status: 'planned',
      },
      {
        title: '历史快照与溢出日志自动清理',
        description: '按保留天数或体积上限清理旧快照、临时输出与缓存文件。',
        icon: Download,
        tint: 'amber',
        status: 'planned',
      },
    ],
  },
  'dev-network': {
    settingId: 'dev-network',
    title: '网络与代理',
    subtitle: '对照当前渠道代理能力与后续全局代理透传规划。',
    summaryStatus: 'partial',
    implemented: [
      {
        title: 'API 渠道连通性检查 HTTP 代理',
        description: '在渠道连通测试中支持手动填写 HTTP 代理，预览确认后执行且失败不自动直连重发。',
        icon: Network,
        tint: 'green',
        status: 'implemented',
        targetTab: 'providers',
        entryLabel: '前往模型与服务商',
      },
      {
        title: '内置浏览器私网源白名单',
        description: '通过 PRISMLAB_BROWSER_ALLOWED_ORIGINS 严格管控内置 CDP 浏览器的私有网络访问。',
        icon: Compass,
        tint: 'green',
        status: 'implemented',
        targetTab: 'browser',
        entryLabel: '前往内置浏览器与工具',
      },
    ],
    planned: [
      {
        title: '全局 HTTP / SOCKS5 代理配置',
        description: '统一管理应用更新、远端 Skill 导入与服务商连接检查的代理策略。',
        icon: Globe,
        tint: 'blue',
        status: 'planned',
      },
      {
        title: '向 Agent 运行时按需下发代理环境变量',
        description: '显式选择是否向子进程透传 HTTP_PROXY / HTTPS_PROXY / NO_PROXY 与自签 CA 证书。',
        icon: Server,
        tint: 'purple',
        status: 'planned',
      },
    ],
  },
  'dev-remote': {
    settingId: 'dev-remote',
    title: '远程连接与 SSH',
    subtitle: '面向远程算力与跨环境开发的远端工作区规划。',
    summaryStatus: 'planned',
    implemented: [
      {
        title: '本机多运行时直连与独立桌面侧车',
        description: '当前已完整支持本机 Windows/Linux/macOS 目录下的多 Agent 并发协作与进程树回收。',
        icon: Server,
        tint: 'green',
        status: 'implemented',
        targetTab: 'agents',
        entryLabel: '前往 Agent 管理',
      },
    ],
    planned: [
      {
        title: 'SSH 远程主机与跳板机配置',
        description: '复用本机 ~/.ssh/config 与密钥管理远程实验服务器连接。',
        icon: Terminal,
        tint: 'blue',
        status: 'planned',
      },
      {
        title: 'WSL 运行时自动发现与路径映射',
        description: '在 Windows 桌面端直接调用 WSL 内的 Agent CLI 并自动映射工作区路径。',
        icon: Waypoints,
        tint: 'purple',
        status: 'planned',
      },
      {
        title: '远端目录同步与端口转发隧道',
        description: '支持实验产物拉取与远端服务安全端口转发到本机预览。',
        icon: Globe,
        tint: 'teal',
        status: 'planned',
      },
    ],
  },
  'dev-privacy': {
    settingId: 'dev-privacy',
    title: '隐私与安全',
    subtitle: '对照已落地的凭据边界/精细审批与后续可配置安全规则规划。',
    summaryStatus: 'partial',
    implemented: [
      {
        title: '私有凭据隔离与全链路脱敏',
        description: 'API 密钥与 OAuth 凭据仅存本机私有目录，备份、日志、活动流与诊断包均自动脱敏。',
        icon: Lock,
        tint: 'green',
        status: 'implemented',
        targetTab: 'system',
        entryLabel: '前往系统与数据',
      },
      {
        title: '精细模式审批与工具规则边界',
        description: '区分自动模式（原生免审批）与精细模式（执行前审批 + 任务工具规则），内置跨运行时统一审批。',
        icon: ShieldCheck,
        tint: 'green',
        status: 'implemented',
        targetTab: 'collaboration',
        entryLabel: '前往协作偏好',
      },
    ],
    planned: [
      {
        title: '自定义敏感词与正则脱敏规则',
        description: '允许开发者补充项目专用内网域名、Token 前缀或字段名脱敏模式。',
        icon: ShieldAlert,
        tint: 'amber',
        status: 'planned',
      },
      {
        title: '命令白名单与高危拦截策略编辑',
        description: '可视化维护允许免确认命令与强制阻断的破坏性指令清单。',
        icon: ShieldCheck,
        tint: 'blue',
        status: 'planned',
      },
    ],
  },
  'dev-i18n': {
    settingId: 'dev-i18n',
    title: '多语言（i18n）',
    subtitle: '中英双语界面与本地化架构路线图。',
    summaryStatus: 'planned',
    implemented: [
      {
        title: '英文主文档与双语公开仓库',
        description: '公开仓库已提供英文主 README.md / CHANGELOG.md 与中文 README.zh.md 互链。',
        icon: BookOpen,
        tint: 'green',
        status: 'implemented',
        targetTab: 'about',
        entryLabel: '前往关于与更新',
      },
    ],
    planned: [
      {
        title: '前端界面文案字典化与中/英文切换',
        description: '抽出设置、主对话、任务流与侧栏文案为结构化语言包，支持不重启实时切换语言。',
        icon: Languages,
        tint: 'blue',
        status: 'planned',
      },
      {
        title: '后端错误码与系统消息本地化映射',
        description: '通过稳定错误码在前端按当前语言渲染错误详情、审批提示与状态说明。',
        icon: Globe,
        tint: 'purple',
        status: 'planned',
      },
    ],
  },
};

function statusLabel(status: CapabilityStatus): string {
  switch (status) {
    case 'implemented': return '已实装';
    case 'partial': return '部分实装';
    case 'planned': return '规划中';
  }
}

function statusTone(status: CapabilityStatus): 'green' | 'blue' | 'amber' {
  switch (status) {
    case 'implemented': return 'green';
    case 'partial': return 'blue';
    case 'planned': return 'amber';
  }
}

export type DeveloperRoadmapSettingsProps = {
  tab: DeveloperSettingsTab;
  onNavigateTab?: (tab: SettingsTab) => void;
  onOpenResources?: () => void;
  onDisableDeveloperMode?: () => void;
};

/**
 * Developer-only settings roadmap and real-vs-planned implementation progress board.
 * Hidden by default in release builds; unlocked from About & Updates (5-tap version trigger).
 */
export function DeveloperRoadmapSettings({
  tab,
  onNavigateTab,
  onOpenResources,
  onDisableDeveloperMode,
}: DeveloperRoadmapSettingsProps) {
  const [filter, setFilter] = useState<'all' | CapabilityStatus>('all');

  if (tab === 'dev-roadmap') {
    const counts = {
      implemented: OVERVIEW_CAPABILITIES.filter(item => item.status === 'implemented').length,
      partial: OVERVIEW_CAPABILITIES.filter(item => item.status === 'partial').length,
      planned: OVERVIEW_CAPABILITIES.filter(item => item.status === 'planned').length,
    };
    const visible = filter === 'all'
      ? OVERVIEW_CAPABILITIES
      : OVERVIEW_CAPABILITIES.filter(item => item.status === filter);

    return (
      <section
        className="planned-settings-page"
        aria-labelledby="settings-dev-roadmap-title"
        data-setting-id="dev-roadmap"
        tabIndex={-1}
      >
        <header className="preferences-heading settings-tab-heading">
          <div>
            <h2 id="settings-dev-roadmap-title">开发进度总览</h2>
            <p className="settings-scope">仅开发者模式可见 · 实时对照已实装能力与规划中模块（正式版默认对普通用户隐藏）。</p>
          </div>
          {onDisableDeveloperMode && (
            <Button size="sm" variant="secondary" onClick={onDisableDeveloperMode}>
              退出开发视图
            </Button>
          )}
        </header>

        <div className="dev-roadmap-toolbar">
          <div className="dev-roadmap-summary" aria-label="功能进度统计">
            <StatusChip tone="green" dot>已实装 {counts.implemented}</StatusChip>
            <StatusChip tone="blue" dot>部分实装 {counts.partial}</StatusChip>
            <StatusChip tone="amber" dot>规划中 {counts.planned}</StatusChip>
          </div>
          <div className="dev-roadmap-filters" role="group" aria-label="按实现状态筛选">
            {([
              ['all', `全部 (${OVERVIEW_CAPABILITIES.length})`],
              ['implemented', '已实装'],
              ['partial', '部分实装'],
              ['planned', '规划中'],
            ] as const).map(([key, label]) => (
              <button
                key={key}
                type="button"
                className="dev-roadmap-filter-btn"
                aria-pressed={filter === key}
                onClick={() => setFilter(key)}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="planned-settings-group-block">
          <h3 className="planned-settings-group-label">全盘功能状态矩阵</h3>
          <div className="planned-settings-card">
            {visible.map(item => {
              const RowIcon = item.icon;
              return (
                <div key={item.id} className="planned-settings-row">
                  <div className="planned-settings-lead">
                    <span className="planned-row-icon" data-tint={item.tint} aria-hidden="true">
                      <RowIcon size={14} strokeWidth={1.75} />
                    </span>
                    <div className="planned-settings-copy">
                      <h4>{item.title}</h4>
                      <p>{item.description}</p>
                    </div>
                  </div>
                  <div className="planned-settings-right dev-roadmap-row-actions">
                    <StatusChip tone={statusTone(item.status)} dot>{statusLabel(item.status)}</StatusChip>
                    {onNavigateTab && (
                      <Button size="sm" variant="quiet" onClick={() => onNavigateTab(item.targetTab)}>
                        <span>{item.actionLabel}</span>
                        <ArrowRight size={13} aria-hidden="true" />
                      </Button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      </section>
    );
  }

  const spec = MODULE_SPECS[tab];
  const headingId = `settings-dev-title-${tab}`;

  return (
    <section
      className="planned-settings-page"
      aria-labelledby={headingId}
      data-setting-id={spec.settingId}
      tabIndex={-1}
    >
      <header className="preferences-heading settings-tab-heading">
        <div>
          <h2 id={headingId}>{spec.title}</h2>
          <p className="settings-scope">{spec.subtitle}</p>
        </div>
        <StatusChip tone={statusTone(spec.summaryStatus)} dot>
          开发视图 · {statusLabel(spec.summaryStatus)}
        </StatusChip>
      </header>

      <div className="planned-settings-group-block">
        <h3 className="planned-settings-group-label">
          已实装（现已可用 · {spec.implemented.length}）
        </h3>
        <div className="planned-settings-card">
          {spec.implemented.map(row => {
            const RowIcon = row.icon;
            return (
              <div key={row.title} className="planned-settings-row">
                <div className="planned-settings-lead">
                  <span className="planned-row-icon" data-tint={row.tint} aria-hidden="true">
                    <RowIcon size={14} strokeWidth={1.75} />
                  </span>
                  <div className="planned-settings-copy">
                    <h4>{row.title}</h4>
                    <p>{row.description}</p>
                  </div>
                </div>
                <div className="planned-settings-right dev-roadmap-row-actions">
                  <StatusChip tone="green">
                    <CheckCircle2 size={11} aria-hidden="true" />
                    <span>已实装</span>
                  </StatusChip>
                  {row.targetTab && onNavigateTab ? (
                    <Button size="sm" variant="secondary" onClick={() => onNavigateTab(row.targetTab!)}>
                      <span>{row.entryLabel ?? '打开页面'}</span>
                      <ArrowRight size={13} aria-hidden="true" />
                    </Button>
                  ) : row.openResources && onOpenResources ? (
                    <Button size="sm" variant="secondary" onClick={onOpenResources}>
                      <span>{row.entryLabel ?? '打开资源库'}</span>
                      <ArrowRight size={13} aria-hidden="true" />
                    </Button>
                  ) : row.entryLabel ? (
                    <span className="workbench-tool-entry-tag">{row.entryLabel}</span>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
      </div>

      <div className="planned-settings-group-block">
        <h3 className="planned-settings-group-label">
          待实现（规划中 · {spec.planned.length}）
        </h3>
        <div className="planned-settings-card">
          {spec.planned.map(row => {
            const RowIcon = row.icon;
            return (
              <div key={row.title} className="planned-settings-row">
                <div className="planned-settings-lead">
                  <span className="planned-row-icon" data-tint={row.tint} aria-hidden="true">
                    <RowIcon size={14} strokeWidth={1.75} />
                  </span>
                  <div className="planned-settings-copy">
                    <h4>{row.title}</h4>
                    <p>{row.description}</p>
                  </div>
                </div>
                <div className="planned-settings-right">
                  <StatusChip tone="amber">规划中</StatusChip>
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </section>
  );
}
