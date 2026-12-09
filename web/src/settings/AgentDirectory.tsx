import { useEffect, useId, useMemo, useRef, useState, useSyncExternalStore, type FormEvent, type ReactNode } from 'react';
import { ArrowRight, ArrowUpRight, Check, CircleCheck, Copy, Download, ExternalLink, FolderInput, FolderOpen, RefreshCw, Search, Terminal, X } from 'lucide-react';
import { ApiError, asApiError, newId, type ApiClient, type RuntimeVersionCheck } from '../api';
import { capabilityClass, capabilityLabel, capabilityName } from '../capabilities';
import { displayPath } from '../chat/labels';
import AgentAvatar from '../chat/AgentAvatar';
import AgentVersionEvidence, { type InstalledAgentVersion } from '../chat/AgentVersionEvidence';
import type { LoginStatus, RuntimeOption } from '../chat/types';
import { Button, EmptyState, Field, IconButton, Modal, ModalFooter, Notice, publishToast } from '../ui';
import { asConfigError, isExecutablePickerUnsupportedError, type AgentConfigApi, type AgentConfigError } from './api';
import { getDesktopCapabilities, isTauriDesktop, pickDesktopExecutable, subscribeDesktopCapabilities } from '../shell/desktopBridge';
import { ErrorNotice } from './ErrorNotice';
import { INSTALL_METHOD, currentPlatform, diagnosticLabel, isCustomAgent } from './labels';
import type { AgentEntry, AgentUpdateInfo, AgentUpdateRunResult, AgentUpdatesView, AppliedView, Catalog, ConfigRuntime, Detections, DiscoveryItem, ExecutablePickerResult, InstallGuide, ScanView } from './types';
import { useScanPoll } from './usePoll';
import { useWrite } from './useWrite';
import { WriteStatus } from './WriteStatus';
import { ConfigPath } from './ConfigPath';
import AgentInstallGuides, { type InstallPlatform as Platform } from './AgentInstallGuides';

/**
 * The `/agent-runtimes` detection with the W1-6 fields. `RuntimeOption['detection']` in `chat/types.ts` still declares
 * only the older subset (and a narrower `version_source`), so the directory reads the full shape here.
 */
type RuntimeDetection = Omit<RuntimeOption['detection'], 'version_source'> & {
  path?: string | null;
  method?: string | null;
  version_source?: string | null;
  executables?: { path: string; executable: string; method: string; version: string | null; version_source: string | null }[];
  searched_locations?: string[];
  repair_suggestion?: string | null;
  diagnostics?: string[];
};
function detectionOf(runtime?: RuntimeOption) { return runtime?.detection as RuntimeDetection | undefined; }

/** How the service recognised an entry (`detection_method` in `crates/prismlab-web/src/agents.rs`), in plain words. */
const DETECTION_METHOD: Record<string, string> = {
  manual: '手动指定', official_installer: '官方安装器', managed_tool: '工具托管目录', path: 'PATH 中的命令',
  npm_global: 'npm 全局', pnpm_global: 'pnpm 全局', yarn_global: 'Yarn 全局', bun_global: 'Bun 全局',
  volta: 'Volta', nvm: 'nvm', fnm: 'fnm', homebrew: 'Homebrew', scoop: 'Scoop', chocolatey: 'Chocolatey',
  cargo: 'Cargo', uv_tool: 'uv tool', pipx: 'pipx', app_package: '应用包（WindowsApps / winget）',
};
function methodLabel(method?: string | null) { return method ? DETECTION_METHOD[method] ?? method : null; }

/** Where a version came from: file metadata read during detection, or the program itself when the user ran a check. */
const VERSION_SOURCE: Record<string, string> = {
  package_json: '包元数据', package_metadata: '包元数据', pe_resource: '程序文件版本信息', installer_metadata: '安装器记录',
  version_probe: '运行 --version', command: '运行 --version',
};
function versionSourceText(source?: string | null) { return source ? VERSION_SOURCE[source] ?? '' : ''; }

/** `--version` output can carry a product name; cards show only the number. */
function numericVersion(text: string) { return text.match(/\d+(?:\.\d+)+(?:[-+][0-9A-Za-z.-]+)?/)?.[0] ?? text; }

/** Package metadata and an explicitly probed version are different facts and are labelled separately. */
function executableFacts(item: DiscoveryItem, executable: DiscoveryItem['executables'][number]) {
  const probe = item.versions.find(version => version.executable === executable.executable);
  const probed = !probe ? null : probe.code ? '版本读取失败' : probe.version ? `命令读取版本 ${probe.version}` : '未能识别版本号';
  return [executable.package_version && `包版本 ${executable.package_version}（元数据）`, probed].filter(Boolean).join(' · ');
}

/** Where an entry came from, in one sentence: the package, the command found on the search path, its Node.js. */
function executableOrigin(executable: DiscoveryItem['executables'][number]) {
  return [executable.package_name && `软件包 ${executable.package_name}`,
    executable.discovered_path !== executable.executable && `命令入口 ${displayPath(executable.discovered_path)}`,
    executable.node_executable && `Node.js ${displayPath(executable.node_executable)}`].filter(Boolean).join(' · ');
}

type ReadinessTone = 'ready' | 'experimental' | 'pending' | 'missing';
type ReadinessLabel = '已就绪' | '需登录' | '待核对' | '未安装';

type ReadinessView = {
  found: boolean;
  uncertain: boolean;
  readyGroup: boolean;
  badge: ReadinessLabel;
  tone: ReadinessTone;
  experimental: boolean;
  rolesDetail: string;
  modeLabel: string | null;
  resumeLabel: string | null;
  versionText: string;
  versionSource: string;
};

type VersionCheckState = { state: 'running' } | { state: 'done'; result: RuntimeVersionCheck } | { state: 'failed'; message: string };

/**
 * Truthful readiness from detection, login status and catalog records. The roster detection (`/agent-runtimes`) decides
 * found / missing: launches use it and it honours a manual path, which the older agent-config scan does not. That scan
 * only decides when the roster could not be read.
 */
function agentReadiness(
  agent: AgentEntry,
  item: DiscoveryItem | undefined,
  runtime: RuntimeOption | undefined,
  login: LoginStatus | undefined,
  detectedReady: boolean,
  check?: VersionCheckState,
): ReadinessView {
  const found = runtime ? runtime.detection.status === 'found' : item?.status === 'executable_found';
  const uncertain = runtime
    ? runtime.detection.status === 'unusable'
    : item
      ? item.status === 'unknown'
      : detectedReady;
  const usableIntegration = agent.integration_status === 'integrated' || agent.integration_status === 'experimental';
  const experimental = agent.integration_status === 'experimental';

  let badge: ReadinessLabel;
  let tone: ReadinessTone;
  if (found && usableIntegration) {
    if (login?.state === 'logged_out') {
      badge = '需登录';
      tone = 'experimental';
    } else {
      badge = '已就绪';
      tone = 'ready';
    }
  } else if (found && !usableIntegration) {
    badge = '待核对';
    tone = 'pending';
  } else if (!detectedReady || uncertain) {
    badge = '待核对';
    tone = 'pending';
  } else {
    badge = '未安装';
    tone = 'missing';
  }

  const notIntegrated = agent.integration_status === 'not_integrated' || agent.integration_status === 'driver_pending';
  const coordinator = agent.capabilities.coordinator;
  const worker = agent.capabilities.worker;
  const capCanLead = coordinator?.status === 'supported';
  const capCanWork = worker?.status === 'supported';
  const runtimeCanLead = runtime?.roles?.includes('coordinator') ?? false;
  const runtimeCanWork = runtime?.roles?.includes('executor') ?? false;
  const hasExplicitCaps = capCanLead || capCanWork;
  let canLead = capCanLead || (!hasExplicitCaps && coordinator?.status !== 'unsupported' && runtimeCanLead);
  let canWork = capCanWork || (!hasExplicitCaps && worker?.status !== 'unsupported' && runtimeCanWork);
  if (experimental && !canLead && !canWork) {
    canLead = coordinator?.status !== 'unsupported';
    canWork = worker?.status !== 'unsupported';
  }
  const roleParts = notIntegrated ? [] : [canLead && '主控', canWork && '执行者'].filter(Boolean) as string[];
  const rolesVerified = (!canLead || coordinator?.verified === true) && (!canWork || worker?.verified === true);
  const rolesLabel = roleParts.length ? roleParts.join(' · ') : null;
  const rolesDetail = notIntegrated || !rolesLabel
    ? '暂不支持协作角色'
    : experimental
      ? `${rolesLabel}（实验性 · 待实测）`
      : rolesVerified
        ? rolesLabel
        : `${rolesLabel}（未实测）`;

  const resume = agent.capabilities.exact_resume;
  const resumeLabel = resume?.status === 'supported'
    ? (resume.verified ? '精确恢复' : '精确恢复（未实测）')
    : resume?.status === 'unsupported' ? '不支持精确恢复' : null;

  const preApproval = agent.capabilities.pre_execution_approval;
  const modeLabel = usableIntegration
    ? agent.automatic_only
      ? '仅自动模式'
      : preApproval?.status === 'supported'
        ? (preApproval.verified ? '自动 / 精细' : '自动 / 精细（未实测）')
        : '自动模式'
    : null;

  const version = versionSummary(item, runtime, check);
  return {
    found,
    uncertain,
    readyGroup: found && usableIntegration,
    badge,
    tone,
    experimental,
    rolesDetail,
    modeLabel,
    resumeLabel,
    versionText: version.value,
    versionSource: version.source,
  };
}

function primaryInstallGuide(agent: AgentEntry, platform: Platform): InstallGuide | undefined {
  return agent.install_guides.find(guide => guide.command && guide.status === 'verified' && (guide.platform === platform || guide.platform === 'any'))
    ?? agent.install_guides.find(guide => guide.command && (guide.platform === platform || guide.platform === 'any'))
    ?? agent.install_guides.find(guide => !!guide.command);
}

/** Use a saved command result only for the same executable; other installations retain their own metadata. */
function installedVersion(item: DiscoveryItem, executable: DiscoveryItem['executables'][number]): InstalledAgentVersion {
  const probe = item.versions.find(version => version.executable === executable.executable);
  if (probe?.version && !probe.code) return { version: probe.version, source: 'command' };
  if (executable.package_version) return { version: executable.package_version, source: 'package_metadata' };
  return { version: null, note: probe?.code ? '版本读取失败' : probe ? '未能识别版本号' : '版本未读取' };
}

/** A version the program itself reported comes first, then the detection's file metadata, then the older scan. */
function versionSummary(item?: DiscoveryItem, runtime?: RuntimeOption, check?: VersionCheckState) {
  if (check?.state === 'done' && check.result.status === 'verified' && check.result.version) {
    return { value: numericVersion(check.result.version), source: versionSourceText('version_probe') };
  }
  const entries = item?.executables.map(executable => installedVersion(item, executable)) ?? [];
  const probed = entries.find(entry => entry.source === 'command' && entry.version);
  if (probed?.version) return { value: probed.version, source: versionSourceText('command') };
  const detection = detectionOf(runtime);
  if (detection?.status === 'found' && detection.version) {
    return { value: detection.version, source: versionSourceText(detection.version_source) };
  }
  if (entries.length) {
    const primary = entries[0]?.version ? entries[0] : entries.find(entry => entry.version);
    if (primary?.version) return { value: primary.version, source: versionSourceText(primary.source) };
    return { value: entries[0]?.note || [...new Set(entries.map(entry => entry.note).filter(Boolean))].join(' / ') || '版本未读取', source: '' };
  }
  if (detection?.status === 'found') return { value: '版本未读取', source: '' };
  return { value: '', source: '' };
}

const VERSION_PLACEHOLDERS = new Set(['版本未读取', '版本读取失败', '未能识别版本号']);

/** Format a clean tabular version number without placeholder text or redundant leading `v`. */
function cleanVersionTag(raw?: string | null): string | null {
  const trimmed = raw?.trim();
  if (!trimmed || VERSION_PLACEHOLDERS.has(trimmed)) return null;
  return /^v\d/i.test(trimmed) ? trimmed.slice(1) : trimmed;
}

/** A path kept on one line: the directory gives way first so the file name stays readable. */
function PathTail({ path }: { path: string }) {
  const value = displayPath(path);
  const split = Math.max(value.lastIndexOf('/'), value.lastIndexOf('\\')) + 1;
  return <span className="agent-path-tail"><span>{value.slice(0, split)}</span><span>{value.slice(split)}</span></span>;
}

/** Actionable card for locally ready Agents: version, how and where it was found, the configuration in use. */
function ReadyAgentCard({ agent, readiness, detection, target, updateInfo, connected, busy, onOpen, onOpenUpdate, onConfigure }: {
  agent: AgentEntry; readiness: ReadinessView; detection?: RuntimeDetection; target?: AppliedView; updateInfo?: AgentUpdateInfo; connected: boolean; busy: boolean;
  onOpen: () => void; onOpenUpdate?: () => void; onConfigure?: () => void;
}) {
  const channelManaged = target?.status === 'managed';
  const displayVersion = cleanVersionTag(readiness.versionText) ?? cleanVersionTag(updateInfo?.installed_version);
  const hasUpdate = !!(updateInfo?.update_available && updateInfo.latest_version && onOpenUpdate);
  const entry = detection?.status === 'found' ? detection.path ?? null : null;
  const method = methodLabel(detection?.method);
  const subtitle = channelManaged
    ? (target?.current?.model ? `工作台渠道 · ${target.current.model}` : '工作台渠道')
    : target?.current?.state === 'read' && target.current.model
      ? `本机配置 · ${target.current.model}`
      : '沿用本机配置';
  return <li className="agent-readiness-item">
    <article className="agent-readiness-card" data-readiness={readiness.tone} aria-label={agent.display_name}>
      <div className="agent-readiness-head">
        <button type="button" className="agent-readiness-main" data-agent-id={agent.id} aria-label={`查看 ${agent.display_name} 详情`} onClick={onOpen}>
          <AgentAvatar runtime={agent.id} className="agent-readiness-avatar"/>
          <span className="agent-readiness-title">
            <span className="agent-readiness-name-line">
              <strong title={agent.display_name}>{agent.display_name}</strong>
              {displayVersion && <span className="agent-readiness-version tabular-nums" title={readiness.versionSource ? `版本来源：${readiness.versionSource}` : undefined}>{displayVersion}</span>}
            </span>
            {entry && <span className="agent-readiness-entry" title={displayPath(entry)}>
              {method && <span className="agent-readiness-method">{method}</span>}
              <PathTail path={entry}/>
            </span>}
            <small>{subtitle}</small>
          </span>
        </button>
        <div className="agent-readiness-side">
          <span className="agent-readiness-pill" data-tone={readiness.tone}>{readiness.badge}</span>
          {hasUpdate && (
            <button type="button" className="agent-update-pill" onClick={onOpenUpdate}>
              <Download size={12} aria-hidden="true"/>
              <span>更新到 {updateInfo.latest_version}</span>
            </button>
          )}
        </div>
      </div>
      {onConfigure && <div className="agent-readiness-foot">
        <span className="agent-readiness-config-hint">{readiness.badge === '需登录' ? '需先完成登录' : channelManaged ? '已应用工作台渠道' : '原生配置与登录'}</span>
        <button type="button" className="agent-readiness-cta" disabled={!connected || busy} onClick={onConfigure}>
          {readiness.badge === '需登录' ? '去登录' : 'Agent 配置'}<ArrowUpRight size={12} aria-hidden="true"/>
        </button>
      </div>}
    </article>
  </li>;
}

/** Placeholder cards while the first detection runs. Static on purpose: a scan can take a while and should not repaint. */
function ReadySkeleton() {
  return <ul className="agent-readiness-grid" aria-hidden="true">{[0, 1, 2, 3].map(index => <li key={index} className="agent-readiness-item">
    <div className="agent-readiness-card agent-readiness-skeleton">
      <span className="agent-skeleton-avatar"/>
      <span className="agent-skeleton-line"/>
      <span className="agent-skeleton-line is-short"/>
    </div>
  </li>)}</ul>;
}

/** Compact catalog tile for discoverable / not-yet-installed Agents with a single status badge. */
function AgentTile({ agent, readiness, onOpen }: { agent: AgentEntry; readiness: ReadinessView; onOpen: () => void }) {
  return <li><article aria-label={agent.display_name}><button type="button" className="agent-directory-tile" data-agent-id={agent.id} aria-label={`查看 ${agent.display_name} 详情`} onClick={onOpen}>
    <span className="agent-directory-app-icon-wrap">
      <AgentAvatar runtime={agent.id} className="agent-directory-app-icon"/>
    </span>
    <span className="agent-directory-app-name" title={agent.display_name}>{agent.display_name}</span>
    <span className="agent-readiness-badges justify-center">
      <span className="agent-readiness-pill" data-tone={readiness.tone}>{readiness.badge}</span>
    </span>
  </button></article></li>;
}

function AgentGroup({ title, count, label, missing = false, headerActions, children }: { title: string; count?: number; label: string; missing?: boolean; headerActions?: ReactNode; children: ReactNode }) {
  const id = `agent-directory-group-${label}`;
  return <section className={`agent-directory-group${missing ? ' is-missing' : ''}`} aria-labelledby={id}>
    <div className="agent-directory-group-head"><h3 id={id}>{title}{count !== undefined && <> <span className="tabular-nums">({count})</span></>}</h3>{headerActions}</div>
    {children}
  </section>;
}

function AgentCapabilitiesList({ agent }: { agent: AgentEntry }) {
  const capabilities = Object.entries(agent.capabilities);
  if (!capabilities.length) return null;
  const evidenceKinds: Record<string, string> = { test: '实测', help: '命令帮助', source: '源码', documentation: '文档' };
  return <ul className="agent-directory-capabilities" aria-label={`${agent.display_name} 的目录能力`}>{capabilities.map(([key, capability]) => <li key={key} className={capabilityClass(capability)}>
    <div className="agent-directory-capability-heading"><span>{capabilityName(key)}</span><small>{capabilityLabel(capability)}</small></div>
    {!!capability.evidence.length && <details className="agent-directory-evidence"><summary aria-label={`查看${capabilityName(key)}的依据`}>依据{[...new Set(capability.evidence.flatMap(evidence => evidence.version ? [evidence.version] : []))].map(version => <span key={version}> · {version}</span>)}</summary>
      <ul>{capability.evidence.map((evidence, index) => <li key={index}><span>{evidenceKinds[evidence.kind] ?? evidence.kind}{evidence.version && ` · ${evidence.version}`} · {evidence.date}</span><p>{evidence.ref}</p></li>)}</ul>
    </details>}
  </li>)}</ul>;
}

function AgentUpdateModal({ api, agent, update, item, currentVersion, platform, connected, busy, onPlatform, onUpdated, onRescan, onClose }: {
  api: AgentConfigApi; agent: AgentEntry; update: AgentUpdateInfo; item?: DiscoveryItem; currentVersion: string | null; platform: Platform;
  connected: boolean; busy: boolean; onPlatform: (platform: Platform) => void; onUpdated: (result: AgentUpdateRunResult) => void; onRescan: () => void; onClose: () => void;
}) {
  const [copied, setCopied] = useState<'idle' | 'copied' | 'failed'>('idle');
  const [updating, setUpdating] = useState(false);
  const [runResult, setRunResult] = useState<AgentUpdateRunResult | null>(null);
  const [runError, setRunError] = useState('');
  const copyTimer = useRef<number | null>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (copyTimer.current) window.clearTimeout(copyTimer.current);
    };
  }, []);
  const primaryExecutable = item?.executables[0]?.executable;
  const officialUrl = agent.install_guides[0]?.source_url;
  const fromVersion = cleanVersionTag(runResult?.ok ? runResult.installed_version : null) ?? currentVersion ?? cleanVersionTag(update.installed_version);
  const toVersion = cleanVersionTag(runResult?.latest_version ?? update.latest_version) ?? runResult?.latest_version ?? update.latest_version;

  function copyCommand() {
    if (!update.update_command) return;
    navigator.clipboard?.writeText(update.update_command).then(() => {
      if (!mounted.current) return;
      setCopied('copied');
      if (copyTimer.current) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => { if (mounted.current) setCopied('idle'); }, 2000);
    }).catch(() => { if (mounted.current) setCopied('failed'); });
  }

  async function runUpdate() {
    if (!connected || updating || !update.update_command) return;
    setUpdating(true);
    setRunError('');
    setRunResult(null);
    try {
      const result = await api.runAgentUpdate(agent.id);
      if (!mounted.current) return;
      setRunResult(result);
      if (result.ok) onUpdated(result);
    } catch (error) {
      if (!mounted.current) return;
      setRunError(asConfigError(error).message);
    } finally {
      if (mounted.current) setUpdating(false);
    }
  }

  return <Modal
    title={`更新 ${agent.display_name}`}
    className="agent-update-dialog"
    onClose={onClose}
  >
    <div className="modal-body agent-update-body">
      <div className="agent-update-versions" aria-label="版本对比">
        <div className="agent-update-version-badge">
          <span>当前版本</span>
          <code className="tabular-nums">{fromVersion ?? '未知'}</code>
        </div>
        <ArrowRight size={16} className="agent-update-arrow" aria-hidden="true"/>
        <div className="agent-update-version-badge is-latest">
          <span>最新版本</span>
          <code className="tabular-nums">{toVersion ?? '未知'}</code>
        </div>
      </div>

      <dl className="settings-facts agent-update-facts">
        <div><dt>安装方式</dt><dd>{INSTALL_METHOD[update.install_method]}</dd></div>
        {primaryExecutable && <div><dt>当前入口</dt><dd><ConfigPath path={primaryExecutable}/></dd></div>}
      </dl>

      {update.update_command ? (
        <div className="agent-update-command-section">
          <div className="agent-update-command-head">
            <span>更新命令</span>
            <div className="agent-update-command-actions">
              <Button
                size="sm"
                variant="primary"
                icon={<Download size={14} aria-hidden="true"/>}
                busy={updating}
                disabled={!connected || updating}
                onClick={() => void runUpdate()}
              >
                立即更新
              </Button>
              <Button
                size="sm"
                variant="secondary"
                icon={copied === 'copied' ? <Check size={14}/> : <Copy size={14}/>}
                onClick={copyCommand}
              >
                {copied === 'copied' ? '已复制' : '复制命令'}
              </Button>
            </div>
          </div>
          <pre className="agent-update-command"><code>{update.update_command}</code></pre>
          {copied === 'failed' && <p className="choice-help" role="status">无法访问剪贴板，请手动选中上方命令复制。</p>}
          {updating && <p className="choice-help" role="status">正在执行更新命令…</p>}
          {runResult && (runResult.ok ? (
            <Notice tone="success" compact role="status">
              {runResult.installed_version
                ? `已更新到 v${cleanVersionTag(runResult.installed_version) ?? runResult.installed_version}`
                : '已更新到最新版本'}
            </Notice>
          ) : (
            <ErrorNotice
              tone="error"
              compact
              role="alert"
              summary={runResult.error || '更新命令执行失败，请查看下方输出或复制命令手动更新。'}
              detail={runResult.exit_code !== null ? `退出码 ${runResult.exit_code}` : undefined}
            />
          ))}
          {runError && (
            <ErrorNotice
              tone="error"
              compact
              role="alert"
              summary="执行更新没有完成，请重试或复制命令手动更新。"
              detail={runError}
            />
          )}
          {runResult?.output.trim() && (
            <div className="agent-update-output-section">
              <span className="agent-update-output-label">命令输出</span>
              <pre className="agent-update-output"><code>{runResult.output}</code></pre>
            </div>
          )}
        </div>
      ) : (
        <div className="agent-update-fallback">
          <Notice tone="info" compact>
            没有找到对应的更新命令，请按原安装方式更新
            {officialUrl ? <>，或查看 <a className="agent-directory-official" href={officialUrl} target="_blank" rel="noreferrer noopener">官方更新说明<ExternalLink size={14} aria-hidden="true"/></a></> : null}。
          </Notice>
          {agent.install_guides.length > 0 && (
            <details className="agent-directory-disclosure">
              <summary>查看安装与升级指引</summary>
              <AgentInstallGuides guides={agent.install_guides} platform={platform} onPlatform={onPlatform}/>
            </details>
          )}
        </div>
      )}
    </div>
    <ModalFooter>
      <Button variant="secondary" onClick={onClose}>关闭</Button>
      <Button variant="primary" icon={<RefreshCw size={14}/>} busy={busy} disabled={!connected || busy || updating} onClick={onRescan}>
        更新完成后重新检测
      </Button>
    </ModalFooter>
  </Modal>;
}

/** The result of the user's own `--version` run, worded from what the service returned. */
function VersionCheckResult({ check }: { check?: VersionCheckState }) {
  if (!check || check.state === 'running') return null;
  if (check.state === 'failed') return <ErrorNotice tone="warning" compact role="alert" summary="版本验证没有完成，请重试。" detail={check.message}/>;
  const { result } = check;
  if (result.status === 'verified') {
    return <p className="agent-detection-check" data-tone="success" role="status"><CircleCheck size={14} aria-hidden/>已运行 --version：<code>{result.version}</code></p>;
  }
  // The service's reason and repair suggestion stay in 「详情」; the visible line is local.
  const summary = result.status === 'unverified' ? '找到了文件，但没有读到版本号。' : '没有可验证的入口，请重新检测。';
  return <ErrorNotice tone="warning" compact role="status" summary={summary} detail={[result.reason, result.repair_suggestion].filter(Boolean).join(' ')}/>;
}

/**
 * What detection found for one Agent: the entry, how it was recognised and its version; or why nothing usable was
 * found, what to do, and every location searched (collapsed). A manual path and the explicit version check live here too.
 */
function AgentDetection({ api, agent, detection, platform, connected, busy, checking, versionCheck, onScan, onVerify, onSavePath, onClearPath }: {
  api: AgentConfigApi; agent: AgentEntry; detection?: RuntimeDetection; platform: Platform; connected: boolean; busy: boolean; checking: boolean; versionCheck?: VersionCheckState;
  onScan: () => void; onVerify: () => void; onSavePath: (path: string) => Promise<void>; onClearPath: () => Promise<void>;
}) {
  const headingId = useId(); const errorId = useId();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  const [pending, setPending] = useState<'save' | 'clear' | null>(null);
  const [switchingPath, setSwitchingPath] = useState<string | null>(null);
  const [pathError, setPathError] = useState('');
  const [pathStatus, setPathStatus] = useState('');
  const desktopCapabilities = useSyncExternalStore(
    subscribeDesktopCapabilities,
    getDesktopCapabilities,
    getDesktopCapabilities,
  );
  const tauriDesktop = isTauriDesktop();
  const nativePickerAvailable = tauriDesktop && desktopCapabilities.pickers;
  const desktopPickerUnsupported = tauriDesktop && !desktopCapabilities.pickers;
  const [pickerUnsupported, setPickerUnsupported] = useState(false);
  const effectivePickerUnsupported = nativePickerAvailable
    ? false
    : pickerUnsupported || desktopPickerUnsupported;
  const [pickerRequestId, setPickerRequestId] = useState<string | null>(null);
  const pickerRequestRef = useRef<string | null>(null);
  const pickerInFlight = useRef(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      pickerRequestRef.current = null;
    };
  }, []);
  useEffect(() => {
    if (nativePickerAvailable) {
      setPickerUnsupported(false);
      return;
    }
    if (!connected || desktopPickerUnsupported || typeof api.executablePickerSupport !== 'function') return;
    let live = true;
    api.executablePickerSupport().then(result => {
      if (live) setPickerUnsupported(result.supported !== true);
    }).catch(error => {
      if (!live) return;
      if (isExecutablePickerUnsupportedError(asConfigError(error))) {
        setPickerUnsupported(true);
      }
    });
    return () => { live = false; };
  }, [api, connected, desktopPickerUnsupported, nativePickerAvailable]);
  const found = detection?.status === 'found';
  const manualPath = detection?.method === 'manual' && detection.path ? detection.path : null;
  const others = found ? (detection.executables ?? []).filter(entry => entry.path !== detection.path) : [];
  const searched = detection?.searched_locations ?? [];
  const diagnostics = detection?.diagnostics ?? [];
  const versionSource = versionSourceText(detection?.version_source);
  const verifying = versionCheck?.state === 'running';

  function cancelPicker() {
    pickerRequestRef.current = null;
    setPickerRequestId(null);
  }
  function consumePicker(result: ExecutablePickerResult, expectedId: string) {
    if (!mounted.current || pickerRequestRef.current !== expectedId) return;
    if (result.request_id !== expectedId) return;
    if (result.state === 'pending') return;
    pickerRequestRef.current = null;
    setPickerRequestId(null);
    if (result.state === 'selected' && result.path) {
      setDraft(result.path);
      setPathError('');
    } else if (result.state === 'failed' && result.message) {
      setPathError(result.message);
    }
  }
  async function readPicker(start: boolean, expectedId: string) {
    if (pickerInFlight.current) return;
    pickerInFlight.current = true;
    try {
      if (nativePickerAvailable) {
        try {
          const path = await pickDesktopExecutable('选择 Agent 可执行文件 — PrismLab');
          if (!mounted.current || pickerRequestRef.current !== expectedId) return;
          pickerRequestRef.current = null;
          setPickerRequestId(null);
          if (typeof path === 'string' && path.length > 0) {
            setDraft(path);
            setPathError('');
          }
        } catch (error) {
          if (!mounted.current || pickerRequestRef.current !== expectedId) return;
          pickerRequestRef.current = null;
          setPickerRequestId(null);
          const message =
            error instanceof Error && error.message.trim()
              ? error.message.trim()
              : typeof error === 'string' && error.trim()
                ? error.trim()
                : '未能打开本地文件选择器，请手动填写路径。';
          setPathError(message);
        }
        return;
      }
      const result = start
        ? await api.startExecutablePicker({ request_id: expectedId })
        : await api.executablePicker(expectedId);
      consumePicker(result, expectedId);
    } catch (error) {
      if (!mounted.current || pickerRequestRef.current !== expectedId) return;
      const next = asConfigError(error);
      pickerRequestRef.current = null;
      setPickerRequestId(null);
      if (isExecutablePickerUnsupportedError(next)) {
        setPickerUnsupported(true);
      } else {
        setPathError(next.message);
      }
    } finally {
      pickerInFlight.current = false;
    }
  }
  useEffect(() => {
    if (!pickerRequestId || !connected || nativePickerAvailable) return;
    const timer = window.setInterval(() => { void readPicker(false, pickerRequestId); }, 500);
    return () => window.clearInterval(timer);
  }, [pickerRequestId, connected, nativePickerAvailable]);
  function browseExecutable() {
    if (!connected || !!pending || !!switchingPath || !!pickerRequestId || effectivePickerUnsupported) return;
    const requestId = newId('executable');
    setPathError('');
    pickerRequestRef.current = requestId;
    setPickerRequestId(requestId);
    void readPicker(true, requestId);
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    const path = draft.trim();
    if (!path || pending || switchingPath) return;
    cancelPicker();
    setPending('save'); setPathError(''); setPathStatus('');
    try {
      await onSavePath(path);
      setEditing(false); setDraft(''); setPathStatus('已保存手动路径。');
    } catch (error) {
      setPathError(asApiError(error).message);
    } finally {
      setPending(null);
    }
  }
  async function useEntry(path: string) {
    if (!connected || pending || switchingPath) return;
    cancelPicker();
    setSwitchingPath(path); setPathError(''); setPathStatus('');
    try {
      await onSavePath(path);
      setPathStatus('已切换可执行文件入口。');
    } catch (error) {
      setPathError(asApiError(error).message);
    } finally {
      setSwitchingPath(null);
    }
  }
  async function clear() {
    if (pending || switchingPath) return;
    cancelPicker();
    setPending('clear'); setPathError(''); setPathStatus('');
    try {
      await onClearPath();
      setPathStatus('已清除手动路径，恢复自动查找。');
    } catch (error) {
      setPathError(asApiError(error).message);
    } finally {
      setPending(null);
    }
  }

  return <section className="agent-directory-detail-section agent-detection" aria-labelledby={headingId}>
    <div className="agent-directory-detail-heading">
      <h3 id={headingId}>本机检测</h3>
      <Button size="sm" variant="quiet" icon={<RefreshCw size={14}/>} busy={checking} disabled={!connected} aria-disabled={(busy || checking) || undefined} onClick={() => { if (!busy && !checking) onScan(); }}>重新检测</Button>
    </div>
    {!detection ? <p className="agent-directory-detail-note">{checking ? '正在检测本机入口…' : '还没有检测结果。'}</p>
      : found ? <>
        <dl className="settings-facts agent-directory-facts agent-detection-facts">
          {detection.path && <div><dt>路径</dt><dd><ConfigPath path={detection.path}/></dd></div>}
          <div><dt>识别方式</dt><dd className="agent-detection-inline">
            <span>{methodLabel(detection.method) ?? '未提供'}</span>
            {manualPath && <Button size="sm" variant="quiet" busy={pending === 'clear'} disabled={!connected} aria-disabled={!!pending || !!switchingPath || undefined} onClick={() => void clear()}>清除手动路径</Button>}
          </dd></div>
          <div><dt>版本</dt><dd className="agent-detection-inline">
            <span className="tabular-nums">{detection.version ?? '未读取'}{detection.version && versionSource && <span className="agent-detection-source"> · {versionSource}</span>}</span>
            <Button size="sm" variant="quiet" icon={<Terminal size={14}/>} busy={verifying} disabled={!connected} aria-disabled={verifying || undefined}
              onClick={() => { if (!verifying) onVerify(); }}>验证版本</Button>
          </dd></div>
          {others.length > 0 && <div><dt>其他入口</dt><dd><ul className="agent-detection-entries">{others.map(entry => <li key={entry.path}>
            <div className="agent-detection-entry-row">
              <ConfigPath path={entry.path}/>
              <Button
                size="sm"
                variant="quiet"
                busy={switchingPath === entry.path}
                disabled={!connected || !!pending || !!switchingPath}
                onClick={() => void useEntry(entry.path)}
              >
                使用此入口
              </Button>
            </div>
            <small>{[methodLabel(entry.method), entry.version && `${entry.version}${versionSourceText(entry.version_source) ? `（${versionSourceText(entry.version_source)}）` : ''}`].filter(Boolean).join(' · ')}</small>
          </li>)}</ul></dd></div>}
        </dl>
        <VersionCheckResult check={versionCheck}/>
      </> : <>
        <ErrorNotice
          tone={detection.status === 'unusable' ? 'warning' : 'info'} compact
          summary={detection.status === 'unusable' ? '找到的文件无法核实，请检查后重新检测或手动指定路径。' : `未找到 ${agent.display_name}，请安装后重新检测或手动指定路径。`}
          detail={[detection.reason, detection.repair_suggestion].filter(Boolean).join(' ')}
        >{diagnostics.length > 0 && ` ${diagnostics.map(diagnosticLabel).join(' ')}`}</ErrorNotice>
        {searched.length > 0 && <details className="agent-detection-searched">
          <summary><span>找过的位置</span><span className="tabular-nums">{searched.length} 处</span></summary>
          <ol className="agent-detection-locations">{searched.map((location, index) => <li key={`${index}-${location}`}>{displayPath(location)}</li>)}</ol>
        </details>}
      </>}
    <div className="agent-path">
      {manualPath && !found ? <div className="agent-path-current">
        <span>手动指定的路径</span>
        <ConfigPath path={manualPath}/>
        <Button size="sm" variant="quiet" busy={pending === 'clear'} disabled={!connected} aria-disabled={!!pending || !!switchingPath || undefined} onClick={() => void clear()}>清除</Button>
      </div> : editing ? <form className="agent-path-form" onSubmit={event => void save(event)} noValidate>
        <div className="agent-path-input-row">
          <Field label="可执行文件的绝对路径" className="agent-path-field">
            <input
              name="agent-executable-path" value={draft} autoComplete="off" spellCheck={false} autoFocus
              placeholder={platform === 'windows' ? `例如 C:\\Tools\\${agent.executable_names[0] ?? 'agent'}.exe` : `例如 /usr/local/bin/${agent.executable_names[0] ?? 'agent'}`}
              aria-invalid={pathError ? true : undefined} aria-describedby={pathError ? errorId : undefined}
              onChange={event => { setDraft(event.target.value); if (pathError) setPathError(''); }}
            />
          </Field>
          {!effectivePickerUnsupported && (
            <Button
              size="sm"
              variant="secondary"
              type="button"
              className="agent-path-browse"
              icon={<FolderOpen size={14} aria-hidden="true"/>}
              busy={!!pickerRequestId}
              disabled={!connected || !!pending || !!switchingPath || !!pickerRequestId}
              onClick={browseExecutable}
            >
              浏览文件…
            </Button>
          )}
        </div>
        {pathError && <div id={errorId}><ErrorNotice compact role="alert" summary="路径没有更新，请检查后重试。" detail={pathError}/></div>}
        <div className="agent-path-actions">
          <Button size="sm" variant="primary" type="submit" busy={pending === 'save'} disabled={!connected || !draft.trim()} aria-disabled={!!pending || undefined}>保存路径</Button>
          <Button size="sm" variant="quiet" onClick={() => { cancelPicker(); setEditing(false); setDraft(''); setPathError(''); }}>取消</Button>
        </div>
      </form> : <Button size="sm" variant="quiet" icon={<FolderInput size={14}/>} disabled={!connected} onClick={() => { setEditing(true); setPathStatus(''); }}>
        {found ? '改用其他可执行文件…' : '手动指定路径…'}
      </Button>}
      {!editing && pathError && <ErrorNotice compact role="alert" summary="路径没有更新，请检查后重试。" detail={pathError}/>}
      {pathStatus && <p className="agent-path-status" role="status">{pathStatus}</p>}
    </div>
  </section>;
}

function AgentDetails({ api, agent, item, runtime, login, detectedReady, scanState, target, updateInfo, versionCheck, platform, connected, busy, checking, feedback, onScan, onVerify, onSavePath, onClearPath, onOpenUpdate, onConfigure, onPlatform, onClose }: {
  api: AgentConfigApi; agent: AgentEntry; item?: DiscoveryItem; runtime?: RuntimeOption; login?: LoginStatus; detectedReady: boolean; target?: AppliedView; updateInfo?: AgentUpdateInfo;
  versionCheck?: VersionCheckState; platform: Platform; scanState?: ScanView['state']; connected: boolean; busy: boolean; checking: boolean; feedback: ReactNode;
  onScan: () => void; onVerify: () => void; onSavePath: (path: string) => Promise<void>; onClearPath: () => Promise<void>;
  onOpenUpdate?: () => void; onConfigure?: () => void; onPlatform: (platform: Platform) => void; onClose: () => void;
}) {
  const [copiedInstall, setCopiedInstall] = useState<'idle' | 'copied' | 'failed'>('idle');
  const copyTimer = useRef<number | null>(null);
  useEffect(() => () => { if (copyTimer.current) window.clearTimeout(copyTimer.current); }, []);
  const custom = isCustomAgent(agent);
  const readiness = agentReadiness(agent, item, runtime, login, detectedReady, versionCheck);
  const { found, uncertain } = readiness;
  const displayVersion = cleanVersionTag(readiness.versionText) ?? cleanVersionTag(updateInfo?.installed_version);
  const hasUpdate = !!(updateInfo?.update_available && updateInfo.latest_version && onOpenUpdate);
  const interrupted = scanState === 'failed' || scanState === 'outcome_unknown';
  const pending = agent.integration_status === 'not_integrated' || agent.integration_status === 'driver_pending';
  const installGuide = primaryInstallGuide(agent, platform);
  const official = agent.install_guides[0]?.source_url;
  const testedVersions = Object.values(agent.capabilities).flatMap(capability => capability.evidence.filter(evidence => evidence.kind === 'test' && evidence.version?.trim()).map(evidence => evidence.version!));
  const origins = item?.executables.flatMap(executable => {
    const description = executableOrigin(executable); return description ? [{ executable: executable.executable, description }] : [];
  }) ?? [];
  const installedVersions: InstalledAgentVersion[] = item?.executables.length
    ? item.executables.map(executable => installedVersion(item, executable))
    : runtime?.detection.status === 'found' && runtime.detection.version
      ? [{ version: runtime.detection.version, note: versionSourceText(detectionOf(runtime)?.version_source) || undefined }]
      : [];
  function copyInstallCommand() {
    if (!installGuide?.command) return;
    navigator.clipboard?.writeText(installGuide.command).then(() => {
      setCopiedInstall('copied');
      if (copyTimer.current) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopiedInstall('idle'), 2000);
    }).catch(() => setCopiedInstall('failed'));
  }
  const configSourceSummary = agent.config_writer === 'none'
    ? `沿用 ${agent.display_name} 原生登录与模型配置`
    : target?.status === 'managed'
      ? `工作台渠道已应用${target.current?.model ? ` · 模型 ${target.current.model}` : ''}`
      : target?.current?.state === 'read'
        ? `沿用原生配置${target.current.model ? ` · 模型 ${target.current.model}` : ''}`
        : '可在“Agent 配置”中选择工作台渠道或沿用原生登录';
  const install = <details className="agent-directory-disclosure" open={!found}><summary>{found ? '安装与升级' : '安装指引'}</summary>
    <AgentInstallGuides guides={agent.install_guides} platform={platform} onPlatform={onPlatform}/></details>;

  return <Modal title={agent.display_name} subtitle={custom ? '自定义 Agent' : 'Agent 目录'} className="agent-directory-dialog" wide onClose={onClose}>
    <div className="modal-body">
      <div className="agent-directory-hero">
        <AgentAvatar runtime={agent.id} className="agent-directory-hero-icon"/>
        <div>
          <div className="agent-directory-hero-title">
            <strong aria-hidden="true">{agent.display_name}</strong>
            {displayVersion && <span className="agent-readiness-version tabular-nums">{displayVersion}</span>}
            {hasUpdate && (
              <button type="button" className="agent-update-pill" onClick={onOpenUpdate}>
                <Download size={12} aria-hidden="true"/>
                <span>更新到 {updateInfo.latest_version}</span>
              </button>
            )}
          </div>
          <div className="agent-readiness-badges agent-hero-badges">
            <span className="agent-readiness-pill" data-tone={readiness.tone}>{readiness.badge}</span>
            {readiness.experimental && <span className="agent-readiness-pill" data-tone="experimental">实验性</span>}
            {official && <a className="agent-directory-official" href={official} target="_blank" rel="noreferrer noopener">官方说明<ExternalLink size={14} aria-hidden/></a>}
          </div>
        </div>
      </div>

      {pending && <Notice tone="warning" compact>此 Agent 尚未接入协作，安装后仍不能在 Lab 中运行。</Notice>}
      {agent.notices?.map(notice => <Notice key={notice.code} tone="info" compact>{notice.message}</Notice>)}
      {!connected && <p className="choice-help" role="status">本地服务未连接，恢复连接后可重新检测。</p>}
      {feedback}

      <AgentDetection
        api={api}
        agent={agent}
        detection={detectionOf(runtime)}
        platform={platform}
        connected={connected}
        busy={busy}
        checking={checking}
        versionCheck={versionCheck}
        onScan={onScan}
        onVerify={onVerify}
        onSavePath={onSavePath}
        onClearPath={onClearPath}
      />

      <section className="agent-directory-detail-section">
        <dl className="settings-facts agent-directory-facts">
          <div><dt>协作角色</dt><dd>{readiness.rolesDetail}</dd></div>
          <div><dt>模式与恢复</dt><dd>{[readiness.modeLabel, readiness.resumeLabel].filter(Boolean).join(' · ') || '接入后提供'}</dd></div>
          <div><dt>配置来源</dt><dd>{configSourceSummary}{target?.target_path && <ConfigPath path={target.target_path}/>}</dd></div>
        </dl>
        {(onConfigure && (found || agent.config_writer !== 'none' || !!agent.login_guides?.length) || (!found && installGuide?.command)) && <div className="agent-directory-cta-row">
          {onConfigure && (found || agent.config_writer !== 'none' || !!agent.login_guides?.length) && (
            <Button size="sm" variant={found ? 'primary' : 'secondary'} disabled={!connected || busy} onClick={onConfigure}>
              {readiness.badge === '需登录' ? '前往登录与配置' : '前往 Agent 配置'}<ArrowUpRight size={14}/>
            </Button>
          )}
          {!found && installGuide?.command && (
            <Button size="sm" variant="secondary" icon={copiedInstall === 'copied' ? <Check size={14}/> : <Copy size={14}/>} onClick={copyInstallCommand}>
              {copiedInstall === 'copied' ? '已复制安装命令' : copiedInstall === 'failed' ? '复制失败' : '复制安装命令'}
            </Button>
          )}
        </div>}
      </section>

      {!found && install}

      <details className="agent-directory-disclosure">
        <summary><span className="agent-directory-disclosure-label">版本与能力</span></summary>
        <div className="agent-directory-disclosure-body">
          <AgentVersionEvidence
            installed={installedVersions}
            installedEmpty={uncertain ? '入口待确认' : interrupted ? '上次检测未完成' : found ? '版本未读取' : '未检测到可执行文件'}
            testedVersions={testedVersions}
          />
          {!!item?.executables.length && <ul className="agent-directory-sources" aria-label="完整扫描记录的入口">{item.executables.map(executable => {
            const facts = executableFacts(item, executable);
            return <li key={executable.executable}>
              <strong>{facts || '版本未读取'}</strong>
              <ConfigPath path={executable.executable}/>
            </li>;
          })}</ul>}
          <dl className="settings-facts agent-directory-facts">
            <div><dt>目录来源</dt><dd>{custom ? '自定义（agents.d）' : '内置目录'}</dd></div>
            <div><dt>可执行名</dt><dd className="mono">{agent.executable_names.join('、')}</dd></div>
            {!!item?.diagnostics.length && <div><dt>检测诊断</dt><dd><ul className="settings-guide-facts">{item.diagnostics.map(code => <li key={code}>{diagnosticLabel(code)}</li>)}</ul></dd></div>}
          </dl>
          {origins.length > 0 && <ul className="agent-directory-origins">{origins.map(origin => <li key={origin.executable}>{origins.length > 1 && <p>入口 {displayPath(origin.executable)}</p>}{origin.description}</li>)}</ul>}
          {!!item?.traces.length && <div className="agent-directory-traces"><h4>目录痕迹</h4>{item.traces.map(trace => <ConfigPath key={trace} path={trace}/>)}</div>}
          <AgentCapabilitiesList agent={agent}/>
        </div>
      </details>

      {found && install}
    </div>
  </Modal>;
}

type IntegrationFilter = 'all' | 'integrated' | 'experimental' | 'pending';

/**
 * Every catalog Agent (built-in and agents.d) with immediate read-only detection hydration from `/api/v1/agent-runtimes`
 * (zero manual "开始检测" barrier), clean 2-group layout, and on-demand version/capability evidence.
 */
export function AgentDirectory({ api, runtimeApi, catalog, detections, applied, connected, onDetections, onFailure, onConfigure, initialAgentId }: {
  api: AgentConfigApi; runtimeApi?: ApiClient; catalog: Catalog; detections: Detections; applied: Partial<Record<ConfigRuntime, AppliedView>>; connected: boolean;
  onDetections: (detections: ScanView) => void; onFailure?: (error: AgentConfigError) => void; onConfigure?: (agentId: string) => void;
  initialAgentId?: string;
}) {
  const latest = detections.state === 'not_scanned' ? null : detections as ScanView;
  // The poll adopts a new command one render later; until then its value belongs to the previous scan.
  const poll = useScanPoll(api, latest); const scan = poll.value && poll.value.command_id === latest?.command_id ? poll.value : latest;
  const write = useWrite(api, onFailure);
  const directory = useRef<HTMLElement>(null);
  const [platform, setPlatform] = useState<Platform>(currentPlatform); const [probeConfirm, setProbeConfirm] = useState(false);
  const [search, setSearch] = useState(''); const [selectedId, setSelectedId] = useState<string | null>(initialAgentId ?? null);
  const [catalogFilter, setCatalogFilter] = useState<IntegrationFilter>('all');
  const [hydrated, setHydrated] = useState<Record<string, RuntimeOption> | null>(null);
  // Starts true when a read will run on mount, so the first frame is the detecting state rather than an empty result.
  const [hydrating, setHydrating] = useState(() => connected && !!runtimeApi);
  const [hydrateError, setHydrateError] = useState('');
  const [hydrateAttempt, setHydrateAttempt] = useState(0);
  const [logins, setLogins] = useState<Record<string, LoginStatus>>({});
  const [versionChecks, setVersionChecks] = useState<Record<string, VersionCheckState>>({});
  const [updatesView, setUpdatesView] = useState<AgentUpdatesView | null>(null);
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [updateError, setUpdateError] = useState('');
  const [updateModalAgentId, setUpdateModalAgentId] = useState<string | null>(null);

  useEffect(() => {
    if (!connected || !runtimeApi) { setHydrating(false); return; }
    let live = true;
    setHydrating(true);
    const request = hydrateAttempt > 0
      ? runtimeApi.agentRuntimes({ refresh: true })
      : runtimeApi.agentRuntimes();
    request.then(result => {
      if (!live) return;
      const map = Object.fromEntries(result.items.map(item => [item.runtime, item]));
      setHydrated(map);
      setHydrateError('');
      const foundIds = result.items.filter(item => item.detection.status === 'found').map(item => item.runtime);
      if (foundIds.length > 0) {
        runtimeApi.agentRuntimeLogin({ runtimes: foundIds }).then(loginRes => {
          if (live) setLogins(Object.fromEntries(loginRes.items.map(item => [item.runtime, item.login])));
        }).catch(() => { /* Best-effort read-only login check. */ });
      }
    }).catch(error => {
      // Earlier results stay on screen; the failure is reported once, with a retry.
      if (live) setHydrateError(asApiError(error).message);
    }).finally(() => { if (live) setHydrating(false); });
    return () => { live = false; };
  }, [runtimeApi, connected, hydrateAttempt]);

  const autoCheckedUpdates = useRef(false);
  // Load cached agent updates on mount and after completed rescans; if not yet checked (`checked_at === null`),
  // run a quiet background check once (respecting backend TTL cache, no error toast spam when offline).
  useEffect(() => {
    if (!connected) return;
    let live = true;
    api.agentUpdates().then(view => {
      if (!live) return;
      setUpdatesView(view);
      if (view.checked_at === null && !autoCheckedUpdates.current) {
        autoCheckedUpdates.current = true;
        api.checkAgentUpdates(false).then(checked => {
          if (live) setUpdatesView(checked);
        }).catch(() => { /* Quiet background check: ignore offline/transient errors without toast spam. */ });
      }
    }).catch(() => { /* Cached updates are optional; ignore errors cleanly. */ });
    return () => { live = false; };
  }, [api, connected, hydrateAttempt, scan?.state === 'succeeded' ? scan.command_id : '']);

  async function handleCheckUpdates() {
    if (!connected || checkingUpdates) return;
    setCheckingUpdates(true);
    setUpdateError('');
    try {
      const view = await api.checkAgentUpdates(true);
      setUpdatesView(view);
      const count = view.items.filter(item => item.update_available && item.latest_version).length;
      publishToast({
        id: 'agent-updates-checked',
        message: count > 0 ? `发现 ${count} 个 Agent 有可用更新` : '已检测的 Agent 均已是最新版本',
        tone: count > 0 ? 'info' : 'success',
        durationMs: 4000,
      });
    } catch (err) {
      const next = asConfigError(err);
      if (next.status === 401 || next.status === 0) onFailure?.(next);
      setUpdateError(next.message);
    } finally {
      setCheckingUpdates(false);
    }
  }

  function closeDetails() {
    setSelectedId(null);
    // A rescan can move the tile to another group, replacing the dialog's original opener.
    queueMicrotask(() => [...directory.current?.querySelectorAll<HTMLButtonElement>('[data-agent-id]') ?? []].find(button => button.dataset.agentId === selectedId)?.focus());
  }
  useEffect(() => { if (poll.value && poll.value !== latest && poll.value.state !== 'sending') onDetections(poll.value); }, [poll.value]);
  function start(probe: boolean) {
    if (!connected || write.locked || scan?.state === 'sending') return;
    const body = { command_id: newId('scan'), probe_versions: probe }; setProbeConfirm(false);
    if (runtimeApi) setHydrateAttempt(value => value + 1);
    write.run(body.command_id, client => client.scan(body), operation => operation.kind === 'scan' && operation.receipt.command_id === body.command_id ? operation.receipt : null, onDetections);
  }
  /** One `--version` run for one Agent, only when the user asks; the result stays with that Agent while the page is open. */
  async function verifyVersion(agentId: string) {
    if (!runtimeApi || !connected || versionChecks[agentId]?.state === 'running') return;
    setVersionChecks(current => ({ ...current, [agentId]: { state: 'running' } }));
    try {
      const result = await runtimeApi.checkAgentRuntimeVersion(agentId);
      setVersionChecks(current => ({ ...current, [agentId]: { state: 'done', result } }));
    } catch (error) {
      setVersionChecks(current => ({ ...current, [agentId]: { state: 'failed', message: asApiError(error).message } }));
    }
  }
  /** A saved or cleared path changes which file detection reports, so an earlier version check no longer applies. */
  async function changePath(agentId: string, path: string | null) {
    if (!runtimeApi) throw new ApiError('runtime_api_unavailable', '本地服务未连接，暂时不能保存路径。', 0);
    if (path === null) await runtimeApi.clearAgentRuntimeExecutablePath(agentId);
    else await runtimeApi.setAgentRuntimeExecutablePath(agentId, path);
    setVersionChecks(current => Object.fromEntries(Object.entries(current).filter(([id]) => id !== agentId)));
    setHydrateAttempt(value => value + 1);
  }
  const scanning = scan?.state === 'sending'; const busy = scanning || write.locked;
  const detecting = scanning || write.busy || hydrating;
  // A rescan keeps the previous result on screen (the status line says it is running) instead of collapsing the groups.
  const [previous, setPrevious] = useState(scan?.result ?? null);
  useEffect(() => { if (scan?.result) setPrevious(scan.result); }, [scan?.result]);
  const result = scan?.result ?? (scanning ? previous : null);
  const items = useMemo(() => new Map((result?.items ?? []).map(item => [item.agent_id, item])), [result]);
  const detectedReady = !!result || hydrated !== null;
  const query = search.trim().toLocaleLowerCase();
  const matches = (agent: AgentEntry) => `${agent.display_name}\n${agent.executable_names.join(' ')}\n${agent.id}`.toLocaleLowerCase().includes(query);
  const integrationOrder: Record<AgentEntry['integration_status'], number> = { integrated: 0, experimental: 1, driver_pending: 2, not_integrated: 3 };
  const visible = catalog.agents.filter(matches).sort((left, right) => integrationOrder[left.integration_status] - integrationOrder[right.integration_status]);
  const readinessById = useMemo(() => {
    const map = new Map<string, ReadinessView>();
    for (const agent of catalog.agents) {
      map.set(agent.id, agentReadiness(agent, items.get(agent.id), hydrated?.[agent.id], logins[agent.id], detectedReady, versionChecks[agent.id]));
    }
    return map;
  }, [catalog.agents, items, hydrated, logins, detectedReady, versionChecks]);
  const readyAgents = visible.filter(agent => readinessById.get(agent.id)?.readyGroup);
  const discoverableAgents = visible.filter(agent => !readinessById.get(agent.id)?.readyGroup);
  const filteredDiscoverable = discoverableAgents.filter(agent => catalogFilter === 'all' ? true
    : catalogFilter === 'integrated' ? agent.integration_status === 'integrated'
    : catalogFilter === 'experimental' ? agent.integration_status === 'experimental'
    : agent.integration_status === 'driver_pending' || agent.integration_status === 'not_integrated');
  const updatesById = useMemo(
    () => new Map((updatesView?.items ?? []).map(item => [item.agent_id, item])),
    [updatesView],
  );
  const availableUpdatesCount = useMemo(
    () => readyAgents.filter(agent => {
      const info = updatesById.get(agent.id);
      return !!(info?.update_available && info.latest_version);
    }).length,
    [readyAgents, updatesById],
  );
  const selected = catalog.agents.find(agent => agent.id === selectedId);
  const updateModalAgent = catalog.agents.find(agent => agent.id === updateModalAgentId);
  const updateModalInfo = updateModalAgent ? updatesById.get(updateModalAgent.id) : undefined;
  // One status line for the whole page: the content below shows placeholders or results, never a second spinner.
  const status = detecting
    ? (detectedReady ? '正在重新检测本机 Agent…' : '正在检测本机 Agent…')
    : scan?.state === 'outcome_unknown'
      ? '上次检测结果未知'
      : scan?.state === 'failed'
        ? '检测未完成'
        : detectedReady
          ? `本机已就绪 ${readyAgents.length} 个${availableUpdatesCount > 0 ? ` · ${availableUpdatesCount} 个可更新` : ''}`
          : hydrateError
            ? '检测未完成'
            : '尚未检测';
  const scanFeedback = <><WriteStatus write={write}/>
    {poll.stalled && scanning && <Notice tone="warning" compact>检测仍在进行，已停止自动刷新。<Button size="sm" variant="quiet" onClick={() => void poll.refresh()}>刷新状态</Button></Notice>}
    {/* A command-id conflict is a local, already-readable sentence; other poll failures keep the raw text in 「详情」. */}
    {poll.error && (poll.error.code === 'command_conflict'
      ? <ErrorNotice compact role="alert" summary="此命令编号已用于其他操作，请重新检测。"/>
      : <ErrorNotice compact role="alert" summary="无法读取检测状态，请刷新重试。" detail={poll.error}/>)}
    {updateError && <ErrorNotice tone="warning" compact role="status" summary="检查更新没有完成，请重试。" detail={updateError}/>}</>;
  const missingFilters = discoverableAgents.length > 0 && <div className="agent-directory-subfilters" role="group" aria-label="筛选未安装目录">
    {([['all', '全部'], ['integrated', '正式接入'], ['experimental', '实验性'], ['pending', '待适配']] as const).map(([value, label]) => (
      <button key={value} type="button" aria-pressed={catalogFilter === value} onClick={() => setCatalogFilter(value)}>{label}</button>
    ))}
  </div>;

  return <section ref={directory} className="settings-section settings-agent-directory" aria-labelledby="settings-agents-title">
    <header className="preferences-heading settings-tab-heading">
      <div>
        <h2 id="settings-agents-title">Agent 目录</h2>
      </div>
    </header>
    <div className="agent-directory-toolbar">
      <span className="agent-directory-status tabular-nums" role="status">{status}</span>
      <label className="search-box"><Search size={16} aria-hidden/><input aria-label="搜索 Agent 目录" placeholder="搜索 Agent" value={search} onChange={event => setSearch(event.target.value)}/>{search && <IconButton label="清空 Agent 搜索" icon={<X size={16}/>} onClick={() => setSearch('')}/>}</label>
      <Button
        size="sm"
        variant="secondary"
        className="agent-directory-check-updates"
        icon={<Download size={14} aria-hidden="true"/>}
        busy={checkingUpdates}
        disabled={!connected || checkingUpdates}
        onClick={() => void handleCheckUpdates()}
      >
        检查更新
      </Button>
      <IconButton label="重新检测" className="agent-directory-rescan" icon={<RefreshCw size={16} className={detecting ? 'spin' : ''}/>} aria-busy={detecting || undefined} disabled={!connected} aria-disabled={busy || undefined} onClick={() => start(false)}/>
      <IconButton label="读取版本…" icon={<Terminal size={16}/>} disabled={!connected} aria-disabled={busy || undefined} onClick={() => { if (!busy) setProbeConfirm(true); }}/>
    </div>
    {!selected && scanFeedback}
    {catalog.diagnostics.length > 0 && <Notice tone="warning" title="部分自定义 Agent 文件未加载"><ul>{catalog.diagnostics.map(item => <li key={`${item.file_name}-${item.code}`}><code>{item.file_name}</code>：{diagnosticLabel(item.code)}</li>)}</ul></Notice>}
    {hydrateError && !detecting && <ErrorNotice
      tone="warning" compact role="alert" summary="本机检测结果没有载入，请重试。" detail={hydrateError}
      action={<Button size="sm" variant="quiet" icon={<RefreshCw size={14}/>} disabled={!connected} onClick={() => setHydrateAttempt(value => value + 1)}>重试</Button>}
    />}
    {!visible.length ? <EmptyState compact icon={<Search size={28}/>} title="没有匹配的 Agent" action={<Button size="sm" onClick={() => setSearch('')}>清空搜索</Button>}/>
      : !detectedReady && detecting ? <AgentGroup title="本机已就绪" label="detected"><ReadySkeleton/></AgentGroup>
      : <>
        {detectedReady && (readyAgents.length > 0 || !query) && <AgentGroup title="本机已就绪" count={readyAgents.length} label="detected">
          {readyAgents.length ? <ul className="agent-readiness-grid" aria-label="本机已就绪的 Agent">{readyAgents.map(agent => {
            const updateInfo = updatesById.get(agent.id);
            return <ReadyAgentCard
              key={agent.id}
              agent={agent}
              readiness={readinessById.get(agent.id)!}
              detection={detectionOf(hydrated?.[agent.id])}
              target={agent.config_writer === 'none' ? undefined : applied[agent.config_writer]}
              updateInfo={updateInfo}
              connected={connected}
              busy={busy}
              onOpen={() => setSelectedId(agent.id)}
              onOpenUpdate={updateInfo?.update_available && updateInfo.latest_version ? () => setUpdateModalAgentId(agent.id) : undefined}
              onConfigure={onConfigure ? () => onConfigure(agent.id) : undefined}
            />;
          })}</ul>
            : <p className="agent-directory-group-empty">暂未检测到已就绪的 Agent。</p>}
        </AgentGroup>}
        {discoverableAgents.length > 0 && <AgentGroup title={detectedReady ? '未就绪' : 'Agent 目录'} count={filteredDiscoverable.length} label="missing" missing headerActions={missingFilters}>
          {filteredDiscoverable.length ? <ul className="agent-directory-apps" aria-label="目录可发现或尚未安装的 Agent">{filteredDiscoverable.map(agent => (
            <AgentTile key={agent.id} agent={agent} readiness={readinessById.get(agent.id)!} onOpen={() => setSelectedId(agent.id)}/>
          ))}</ul>
            : <p className="agent-directory-group-empty">当前筛选下没有匹配的 Agent。</p>}
        </AgentGroup>}
      </>}
    {selected && <AgentDetails
      key={selected.id}
      api={api}
      agent={selected}
      item={items.get(selected.id)}
      runtime={hydrated?.[selected.id]}
      login={logins[selected.id]}
      detectedReady={detectedReady}
      scanState={scan?.state}
      target={selected.config_writer === 'none' ? undefined : applied[selected.config_writer]}
      updateInfo={updatesById.get(selected.id)}
      versionCheck={versionChecks[selected.id]}
      platform={platform}
      connected={connected}
      busy={busy}
      checking={detecting}
      feedback={scanFeedback}
      onScan={() => start(false)}
      onVerify={() => void verifyVersion(selected.id)}
      onSavePath={path => changePath(selected.id, path)}
      onClearPath={() => changePath(selected.id, null)}
      onOpenUpdate={updatesById.get(selected.id)?.update_available && updatesById.get(selected.id)?.latest_version ? () => setUpdateModalAgentId(selected.id) : undefined}
      onConfigure={onConfigure ? () => { setSelectedId(null); onConfigure(selected.id); } : undefined}
      onPlatform={setPlatform}
      onClose={closeDetails}
    />}
    {updateModalAgent && updateModalInfo && <AgentUpdateModal
      key={updateModalAgent.id}
      api={api}
      agent={updateModalAgent}
      update={updateModalInfo}
      item={items.get(updateModalAgent.id)}
      currentVersion={cleanVersionTag(readinessById.get(updateModalAgent.id)?.versionText)}
      platform={platform}
      connected={connected}
      busy={busy}
      onPlatform={setPlatform}
      onUpdated={result => {
        setUpdatesView(current => current ? {
          ...current,
          items: current.items.map(entry => entry.agent_id === result.agent_id ? {
            ...entry,
            installed_version: result.installed_version ?? entry.installed_version,
            latest_version: result.latest_version ?? entry.latest_version,
            update_available: result.update_available,
          } : entry),
        } : current);
        setVersionChecks(current => Object.fromEntries(Object.entries(current).filter(([id]) => id !== result.agent_id)));
        if (runtimeApi) setHydrateAttempt(value => value + 1);
        start(false);
      }}
      onRescan={() => {
        setUpdateModalAgentId(null);
        start(false);
      }}
      onClose={() => setUpdateModalAgentId(null)}
    />}
    {probeConfirm && <Modal title="读取 Agent 版本" onClose={() => setProbeConfirm(false)}>
      <div className="modal-body"><p>会重新查找入口，并对找到的每个入口运行一次版本命令（隐藏窗口、5 秒上限）；不会安装、登录、启动会话或调用模型。</p></div>
      <ModalFooter><Button variant="secondary" onClick={() => setProbeConfirm(false)}>取消</Button><Button variant="primary" disabled={!connected} onClick={() => start(true)}>读取版本</Button></ModalFooter>
    </Modal>}
  </section>;
}
