import { useEffect, useRef, useState } from 'react';
import {
  ArrowRight,
  BookOpen,
  Code2,
  Compass,
  ExternalLink,
  Globe,
  History,
  PenTool,
  RefreshCw,
  Server,
  ShieldCheck,
  Sparkles,
  Wrench,
} from 'lucide-react';
import { AppUpdateSettingsRow, openAppUpdateModal } from '../shell/AppUpdateControl';
import { Button, IconButton, StatusChip, publishToast } from '../ui';
import { asConfigError, type AgentConfigApi, type AgentConfigError, type BrowserEnvironmentView } from './api';
import type { AppPreferencesSystemProps } from './AppPreferences';
import { ConfigPath } from './ConfigPath';
import { ErrorNotice } from './ErrorNotice';
import { useAppPreferences } from './preferences';

export type WorkbenchToolsSettingsProps = {
  api: AgentConfigApi;
  connected: boolean;
  onOpenResources?: () => void;
  onFailure?: (error: AgentConfigError) => void;
};

/**
 * Live overview of PrismLab's real built-in workbench tools:
 * - Built-in Chromium/Edge CDP browser (live /api/v1/browser/environment detection)
 * - Built-in Draw.io + Mermaid canvas
 * - PDF reader, bbox chart pinning & evidence annotations
 * - Curated research skills & experiment collaboration
 */
export function WorkbenchToolsSettings({
  api,
  connected,
  onOpenResources,
  onFailure,
}: WorkbenchToolsSettingsProps) {
  const [env, setEnv] = useState<BrowserEnvironmentView | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [refreshTick, setRefreshTick] = useState(0);
  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;

  useEffect(() => {
    if (!connected) {
      setLoading(false);
      return;
    }
    let active = true;
    setLoading(true);
    setError('');
    api.browserEnvironment()
      .then(result => {
        if (!active) return;
        setEnv(result);
      })
      .catch(err => {
        if (!active) return;
        const next = asConfigError(err);
        if (next.status === 401 || next.status === 0) failureRef.current?.(next);
        if (next.status === 404 || next.status === 501) {
          setEnv(null);
          setError('');
        } else {
          setError(next.message);
        }
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => { active = false; };
  }, [api, connected, refreshTick]);

  const toolCount = env?.tool_count ?? 12;

  return (
    <section
      className="workbench-tools-page"
      aria-labelledby="settings-workbench-tools-title"
      data-setting-id="builtin-browser"
      tabIndex={-1}
    >
      <header className="preferences-heading settings-tab-heading">
        <div>
          <h2 id="settings-workbench-tools-title">内置浏览器与工具</h2>
          <p className="settings-scope">查看 PrismLab 已内置的浏览器自动化、画板、PDF 证据标注与科研技能入口。</p>
        </div>
        <IconButton
          size="sm"
          label="刷新浏览器环境检测"
          icon={<RefreshCw size={14} className={loading ? 'spin' : undefined} />}
          busy={loading}
          disabled={!connected || loading}
          onClick={() => setRefreshTick(value => value + 1)}
        />
      </header>

      <div className="preference-section">
        <header>
          <h2><Compass size={14} aria-hidden="true" />内置浏览器（CDP 自动化与人工接管）</h2>
        </header>
        <div className="preference-group">
          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="blue" aria-hidden="true">
                <Compass size={14} strokeWidth={1.75} />
              </span>
              <div className="preference-label">
                <div className="preference-title-row">
                  <h3>Chromium / Edge 浏览器环境</h3>
                  {!connected ? (
                    <StatusChip tone="neutral">未连接本地服务</StatusChip>
                  ) : loading && !env ? (
                    <StatusChip tone="neutral">检测中…</StatusChip>
                  ) : env?.detected ? (
                    <StatusChip tone="green" dot>{env.executable_name || '已检测到浏览器'}</StatusChip>
                  ) : env ? (
                    <StatusChip tone="amber">未检测到浏览器</StatusChip>
                  ) : (
                    <StatusChip tone="neutral">待检测</StatusChip>
                  )}
                </div>
                <p>
                  提供无新依赖的安全 CDP 自动化、可访问性树索引、实时画面流与人工接管；{toolCount} 个 Agent 浏览器工具随时就绪。
                </p>
              </div>
            </div>
            <div className="preference-control">
              <span className="workbench-tool-entry-tag">对话右侧抽屉 → 浏览器</span>
            </div>
          </div>

          <div className="workbench-tool-env-meta">
            {error && (
              <ErrorNotice tone="warning" compact summary="未能读取本机浏览器环境，请点击右上角刷新重试。" detail={error} />
            )}
            {env?.detected && env.executable_path ? (
              <ConfigPath path={env.executable_path} />
            ) : env && !env.detected ? (
              <p className="choice-help">
                未在本机标准目录发现 Google Chrome、Microsoft Edge 或 Chromium；可安装后刷新，或在启动前配置 <code>PRISMLAB_BROWSER_PATH</code> 指定可执行文件路径。
              </p>
            ) : null}
            <div className="workbench-tool-env-grid">
              <span className="workbench-tool-env-chip tabular-nums">
                Agent 工具：<strong>{toolCount} 个就绪</strong>
              </span>
              <span className="workbench-tool-env-chip">
                <code>PRISMLAB_BROWSER_PATH</code>
                <span>{env?.custom_path_override ? '已指定自定义路径' : '自动探测'}</span>
              </span>
              <span className="workbench-tool-env-chip">
                <code>PRISMLAB_BROWSER_ALLOWED_ORIGINS</code>
                <span>{env?.allowed_origins_configured ? '已配置私有源白名单' : '默认禁止私有网络'}</span>
              </span>
            </div>
          </div>
        </div>
      </div>

      <div className="preference-section">
        <header>
          <h2><Wrench size={14} aria-hidden="true" />工作台内置科研与协作工具</h2>
        </header>
        <div className="preference-group">
          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="purple" aria-hidden="true">
                <PenTool size={14} strokeWidth={1.75} />
              </span>
              <div className="preference-label">
                <h3>内置画板（Draw.io 无损画布 + Mermaid）</h3>
                <p>支持 `.drawio` / `.drawio.xml` 双向无损编辑，可在文件区直接点击 `.drawio` 文件打开。</p>
                <div className="workbench-tool-feature-chips">
                  <span className="workbench-tool-feature-chip">4 套内置模板</span>
                  <span className="workbench-tool-feature-chip">3 个 Agent 绘图工具</span>
                  <span className="workbench-tool-feature-chip">SVG / PNG 离线导出</span>
                  <span className="workbench-tool-feature-chip">Mermaid 预览</span>
                </div>
              </div>
            </div>
            <div className="preference-control">
              <span className="workbench-tool-entry-tag">对话右侧抽屉 → 画板</span>
            </div>
          </div>

          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="teal" aria-hidden="true">
                <BookOpen size={14} strokeWidth={1.75} />
              </span>
              <div className="preference-label">
                <h3>PDF 阅读、图表框选与证据标注</h3>
                <p>内置 PDF.js 渲染与 Rust 独立进程文本提取，支持图表区域 bbox 框选、划选文字引用与锚定评论线程。</p>
                <div className="workbench-tool-feature-chips">
                  <span className="workbench-tool-feature-chip">图表 bbox 框选</span>
                  <span className="workbench-tool-feature-chip">划选文字引用</span>
                  <span className="workbench-tool-feature-chip">锚定评论线程</span>
                  <span className="workbench-tool-feature-chip">KaTeX 公式</span>
                  <span className="workbench-tool-feature-chip">::orx:: 实验指标</span>
                </div>
              </div>
            </div>
            <div className="preference-control">
              <span className="workbench-tool-entry-tag">对话右侧抽屉 → 资料 / 文件</span>
            </div>
          </div>

          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="green" aria-hidden="true">
                <Sparkles size={14} strokeWidth={1.75} />
              </span>
              <div className="preference-label">
                <h3>精选科研技能与实验协作</h3>
                <p>按任务相关性自动按需注入精选科研 Skills 与已获准 MCP，配合版本化实验台账推进研究。</p>
              </div>
            </div>
            <div className="preference-control button-row">
              {onOpenResources ? (
                <Button size="sm" variant="secondary" onClick={onOpenResources}>
                  <span>打开资源库</span>
                  <ArrowRight size={13} aria-hidden="true" />
                </Button>
              ) : (
                <span className="workbench-tool-entry-tag">左侧栏 → 资源库</span>
              )}
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}

export type AboutSettingsSectionProps = {
  disabled?: boolean;
  system?: AppPreferencesSystemProps;
  onOpenSystem?: () => void;
  onOpenDeveloperRoadmap?: () => void;
};

const DEV_MODE_TAP_TARGET = 5;
const DEV_MODE_TAP_WINDOW_MS = 3000;

/** Honest About & Updates page backed by real AppUpdateSettingsRow and product architecture facts. */
export function AboutSettingsSection({
  disabled = false,
  system,
  onOpenSystem,
  onOpenDeveloperRoadmap,
}: AboutSettingsSectionProps) {
  const { preferences, update } = useAppPreferences();
  const tapState = useRef<{ count: number; lastAt: number }>({ count: 0, lastAt: 0 });

  function handleVersionTap() {
    if (disabled) return;
    if (preferences.developerMode) {
      publishToast({
        tone: 'info',
        id: 'developer-mode-status',
        message: '开发者模式已开启，可在下方开关随时关闭或打开「开发进度总览」。',
      });
      return;
    }
    const now = Date.now();
    const nextCount = now - tapState.current.lastAt <= DEV_MODE_TAP_WINDOW_MS
      ? tapState.current.count + 1
      : 1;
    tapState.current = { count: nextCount, lastAt: now };
    if (nextCount >= DEV_MODE_TAP_TARGET) {
      tapState.current = { count: 0, lastAt: 0 };
      update({ developerMode: true });
      publishToast({
        tone: 'success',
        id: 'developer-mode-status',
        message: '已开启开发者模式：设置侧栏已显示「开发视图 · 规划进度」看板。',
      });
      return;
    }
    const remaining = DEV_MODE_TAP_TARGET - nextCount;
    if (remaining <= 2) {
      publishToast({
        tone: 'info',
        id: 'developer-mode-status',
        message: `再点击 ${remaining} 次开启开发者模式`,
      });
    }
  }

  return (
    <section
      className="workbench-tools-page"
      aria-labelledby="settings-about-title"
      data-setting-id="about-updates"
      tabIndex={-1}
    >
      <header className="preferences-heading settings-tab-heading">
        <div>
          <h2 id="settings-about-title">关于与更新</h2>
          <p className="settings-scope">当前应用版本、在线更新检查与本地优先架构信息。</p>
        </div>
      </header>

      <div className="preference-section">
        <header>
          <h2><Sparkles size={14} aria-hidden="true" />应用与更新</h2>
        </header>
        <div className="preference-group">
          <AppUpdateSettingsRow
            api={system?.api}
            connected={
              system?.connectionStatus !== undefined
                ? system.connectionStatus === 'connected' && (system.active ?? true)
                : undefined
            }
            disabled={disabled}
            onVersionTap={handleVersionTap}
          />

          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="purple" aria-hidden="true">
                <Sparkles size={14} strokeWidth={1.75} />
              </span>
              <div className="preference-label">
                <h3>PrismLab</h3>
                <p>本地优先、面向研究的多 Agent 协作工作台，支持跨运行时任务分派、结果回流与上下文协作。</p>
              </div>
            </div>
            <div className="preference-control button-row">
              <Button size="sm" variant="quiet" icon={<History size={13} strokeWidth={1.75} />} disabled={disabled} onClick={() => openAppUpdateModal()}>
                更新日志
              </Button>
              <button
                type="button"
                className="planned-settings-value dev-mode-version-trigger"
                aria-label="PrismLab 架构与版本标识"
                onClick={handleVersionTap}
              >
                MIT · 本地优先
              </button>
            </div>
          </div>

          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="blue" aria-hidden="true">
                <Globe size={14} strokeWidth={1.75} />
              </span>
              <div className="preference-label">
                <h3>官方网站与开源仓库</h3>
                <p>访问产品主页、查看完整发布记录或在 GitHub 提交问题与建议。</p>
              </div>
            </div>
            <div className="preference-control button-row">
              <a
                href="https://prismlab.wmxs.tech/"
                target="_blank"
                rel="noopener noreferrer"
                className="app-update-release-link"
              >
                <span>prismlab.wmxs.tech</span>
                <ExternalLink size={12} strokeWidth={1.75} aria-hidden="true" />
              </a>
              <a
                href="https://github.com/wmfan2002-cloud/PrismLab"
                target="_blank"
                rel="noopener noreferrer"
                className="app-update-release-link"
              >
                <span>GitHub</span>
                <ExternalLink size={12} strokeWidth={1.75} aria-hidden="true" />
              </a>
            </div>
          </div>

          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="green" aria-hidden="true">
                <ShieldCheck size={14} strokeWidth={1.75} />
              </span>
              <div className="preference-label">
                <h3>凭据与隐私边界</h3>
                <p>API 密钥、渠道配置与远程 MCP OAuth 凭据均保存在本机用户私有目录，不写入项目、提示词、日志或诊断包。</p>
              </div>
            </div>
            <div className="preference-control">
              <span className="planned-settings-value">仅存本机私有目录</span>
            </div>
          </div>

          {preferences.developerMode && (
            <div className="preference-row" data-setting-id="developer-mode">
              <div className="preference-row-lead">
                <span className="pref-row-icon" data-tint="purple" aria-hidden="true">
                  <Code2 size={14} strokeWidth={1.75} />
                </span>
                <div className="preference-label">
                  <div className="preference-title-row">
                    <h3>开发者模式</h3>
                    <StatusChip tone="blue" dot>已开启</StatusChip>
                  </div>
                  <p>在设置侧栏展示规划中模块与功能实装进度看板（正式版默认关闭，对普通用户不可见）。</p>
                </div>
              </div>
              <div className="preference-control button-row">
                {onOpenDeveloperRoadmap && (
                  <Button size="sm" variant="secondary" disabled={disabled} onClick={onOpenDeveloperRoadmap}>
                    <span>开发进度总览</span>
                    <ArrowRight size={13} aria-hidden="true" />
                  </Button>
                )}
                <button
                  type="button"
                  role="switch"
                  aria-label="开发者模式"
                  aria-checked={preferences.developerMode}
                  className="pref-switch"
                  disabled={disabled}
                  onClick={() => {
                    update({ developerMode: false });
                    publishToast({
                      tone: 'info',
                      id: 'developer-mode-status',
                      message: '已关闭开发者模式，设置已恢复为面向用户的简洁视图。',
                    });
                  }}
                >
                  <span className="pref-switch-thumb" aria-hidden="true" />
                </button>
              </div>
            </div>
          )}

          {onOpenSystem && (
            <div className="preference-row">
              <div className="preference-row-lead">
                <span className="pref-row-icon" data-tint="teal" aria-hidden="true">
                  <Server size={14} strokeWidth={1.75} />
                </span>
                <div className="preference-label">
                  <h3>本地服务、备份与诊断</h3>
                  <p>前往“系统与数据”刷新本地服务连接、管理备份恢复、查看存储位置或导出脱敏诊断包。</p>
                </div>
              </div>
              <div className="preference-control">
                <Button size="sm" variant="secondary" disabled={disabled} onClick={onOpenSystem}>
                  <span>前往系统与数据</span>
                  <ArrowRight size={13} aria-hidden="true" />
                </Button>
              </div>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
