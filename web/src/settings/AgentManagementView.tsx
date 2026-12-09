import { useEffect, useId, useMemo, useRef, useState, useSyncExternalStore, type FormEvent, type RefObject } from 'react';
import {
  ArrowRight,
  Check,
  ChevronDown,
  CircleCheck,
  Copy,
  Download,
  ExternalLink,
  FolderInput,
  FolderOpen,
  Info,
  RefreshCw,
  Search,
  Settings2,
  Terminal,
  UserCheck,
  X,
} from 'lucide-react';
import { ApiError, asApiError, newId, type ApiClient, type RuntimeVersionCheck } from '../api';
import AgentAvatar from '../chat/AgentAvatar';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import { displayPath } from '../chat/labels';
import type { LoginStatus, RuntimeOption } from '../chat/types';
import { Button, EmptyState, Field, IconButton, Modal, ModalFooter, Notice, StatusChip, publishToast } from '../ui';
import { asConfigError, isExecutablePickerUnsupportedError, type AgentConfigApi, type AgentConfigError } from './api';
import { getDesktopCapabilities, isTauriDesktop, pickDesktopExecutable, subscribeDesktopCapabilities } from '../shell/desktopBridge';
import AgentInstallGuides, { type InstallPlatform as Platform } from './AgentInstallGuides';
import { AgentLiveConfig } from './AgentLiveConfig';
import { AntigravityAuth } from './AntigravityAuth';
import { ConfigPath } from './ConfigPath';
import { ErrorNotice } from './ErrorNotice';
import { INSTALL_METHOD, currentPlatform, diagnosticLabel, isCustomAgent } from './labels';
import { MagpieAndAccountsApi, type AgentModelSourceView } from './magpieAndAccountsApi';
import NativeLoginCard from './NativeLoginCard';
import { WriterCard } from './NativeWrite';
import type {
  AgentEntry,
  AgentUpdateInfo,
  AgentUpdateRunResult,
  AgentUpdatesView,
  AppliedView,
  Catalog,
  ChannelView,
  ChannelWriteReceipt,
  ConfigRuntime,
  Detections,
  DiscoveryItem,
  ExecutablePickerResult,
  Preset,
  ScanView,
} from './types';
import { useScanPoll } from './usePoll';
import { useWrite } from './useWrite';
import { WriteStatus } from './WriteStatus';

type RuntimeDetection = Omit<RuntimeOption['detection'], 'version_source'> & {
  path?: string | null;
  method?: string | null;
  version_source?: string | null;
  executables?: { path: string; executable: string; method: string; version: string | null; version_source: string | null }[];
  searched_locations?: string[];
  repair_suggestion?: string | null;
  diagnostics?: string[];
};

function detectionOf(runtime?: RuntimeOption) {
  return runtime?.detection as RuntimeDetection | undefined;
}

const DETECTION_METHOD: Record<string, string> = {
  manual: '手动指定',
  official_installer: '官方安装器',
  managed_tool: 'PrismLab 内置目录',
  path: 'PATH 中的命令',
  npm_global: 'npm 全局',
  pnpm_global: 'pnpm 全局',
  yarn_global: 'Yarn 全局',
  bun_global: 'Bun 全局',
  volta: 'Volta',
  nvm: 'nvm',
  fnm: 'fnm',
  homebrew: 'Homebrew',
  scoop: 'Scoop',
  chocolatey: 'Chocolatey',
  cargo: 'Cargo',
  uv_tool: 'uv tool',
  pipx: 'pipx',
  app_package: '应用包（WindowsApps / winget）',
};

function methodLabel(method?: string | null) {
  return method ? DETECTION_METHOD[method] ?? method : null;
}

const VERSION_SOURCE: Record<string, string> = {
  package_json: '包元数据',
  package_metadata: '包元数据',
  pe_resource: '程序文件版本信息',
  installer_metadata: '安装器记录',
  version_probe: '运行 --version',
  command: '运行 --version',
};

function versionSourceText(source?: string | null) {
  return source ? VERSION_SOURCE[source] ?? '' : '';
}

function numericVersion(text: string) {
  return text.match(/\d+(?:\.\d+)+(?:[-+][0-9A-Za-z.-]+)?/)?.[0] ?? text;
}

const VERSION_PLACEHOLDERS = new Set(['版本未读取', '版本读取失败', '未能识别版本号']);

function cleanVersionTag(raw?: string | null): string | null {
  const trimmed = raw?.trim();
  if (!trimmed || VERSION_PLACEHOLDERS.has(trimmed)) return null;
  return /^v\d/i.test(trimmed) ? trimmed.slice(1) : trimmed;
}

function normalizeExecutablePath(path?: string | null): string {
  if (!path) return '';
  const normalized = path.trim().replace(/\\/g, '/').replace(/^\/\/\?\//, '');
  return /^[a-z]:\//i.test(normalized) ? normalized.toLowerCase() : normalized;
}

function findVersionProbe(
  item: DiscoveryItem | undefined,
  candidates: readonly (string | null | undefined)[],
): DiscoveryItem['versions'][number] | undefined {
  if (!item?.versions?.length) return undefined;
  const targets = new Set(candidates.map(normalizeExecutablePath).filter(Boolean));
  if (!targets.size) return undefined;
  return item.versions.find(version => targets.has(normalizeExecutablePath(version.executable)));
}

function liveExecutablePaths(detection?: RuntimeDetection): Set<string> {
  const paths = new Set<string>();
  if (!detection || detection.status !== 'found') return paths;
  if (detection.executables?.length) {
    for (const entry of detection.executables) {
      const executable = normalizeExecutablePath(entry.executable);
      if (executable) paths.add(executable);
      const discovered = normalizeExecutablePath(entry.path);
      if (discovered) paths.add(discovered);
    }
  } else if (detection.path) {
    const primary = normalizeExecutablePath(detection.path);
    if (primary) paths.add(primary);
  }
  return paths;
}

type InstalledAgentVersion = {
  version: string | null;
  source?: 'package_metadata' | 'command';
  note?: string;
};

function installedVersion(item: DiscoveryItem, executable: DiscoveryItem['executables'][number]): InstalledAgentVersion {
  const probe = findVersionProbe(item, [executable.executable, executable.discovered_path]);
  if (probe?.version && !probe.code) return { version: probe.version, source: 'command' };
  if (executable.package_version) return { version: executable.package_version, source: 'package_metadata' };
  return { version: null, note: probe?.code ? '版本读取失败' : probe ? '未能识别版本号' : '版本未读取' };
}

type VersionCheckState =
  | { state: 'running' }
  | { state: 'done'; result: RuntimeVersionCheck }
  | { state: 'failed'; message: string };

function versionSummary(item?: DiscoveryItem, runtime?: RuntimeOption, check?: VersionCheckState) {
  if (check?.state === 'done' && check.result.status === 'verified' && check.result.version) {
    return { value: numericVersion(check.result.version), source: versionSourceText('version_probe') };
  }
  const detection = detectionOf(runtime);
  if (detection) {
    if (detection.status !== 'found') return { value: '', source: '' };
    const livePaths = liveExecutablePaths(detection);
    const liveEntries = detection.executables ?? [];
    const primaryCandidates = liveEntries.length > 0
      ? [liveEntries[0].executable, liveEntries[0].path]
      : detection.path
        ? [detection.path]
        : [];
    const primaryProbe = findVersionProbe(item, primaryCandidates);
    if (primaryProbe?.version && !primaryProbe.code) {
      return { value: primaryProbe.version, source: versionSourceText('command') };
    }
    if (detection.version) {
      return { value: detection.version, source: versionSourceText(detection.version_source) };
    }
    if (livePaths.size > 0 && item) {
      const probed = item.versions.find(
        version => version.version && !version.code && livePaths.has(normalizeExecutablePath(version.executable)),
      );
      if (probed?.version) {
        return { value: probed.version, source: versionSourceText('command') };
      }
      const matchingItems = item.executables.filter(
        executable =>
          livePaths.has(normalizeExecutablePath(executable.executable))
          || livePaths.has(normalizeExecutablePath(executable.discovered_path)),
      );
      const entries = matchingItems.map(executable => installedVersion(item, executable));
      if (entries.length) {
        const primary = entries[0]?.version ? entries[0] : entries.find(entry => entry.version);
        if (primary?.version) return { value: primary.version, source: versionSourceText(primary.source) };
        return { value: entries[0]?.note || [...new Set(entries.map(entry => entry.note).filter(Boolean))].join(' / ') || '版本未读取', source: '' };
      }
      const failedProbe = item.versions.find(version => livePaths.has(normalizeExecutablePath(version.executable)));
      if (failedProbe) {
        return { value: failedProbe.code ? '版本读取失败' : '未能识别版本号', source: '' };
      }
    }
    return { value: '版本未读取', source: '' };
  }
  const entries = item?.executables.map(executable => installedVersion(item, executable)) ?? [];
  const probed = entries.find(entry => entry.source === 'command' && entry.version);
  if (probed?.version) return { value: probed.version, source: versionSourceText('command') };
  if (entries.length) {
    const primary = entries[0]?.version ? entries[0] : entries.find(entry => entry.version);
    if (primary?.version) return { value: primary.version, source: versionSourceText(primary.source) };
    return { value: entries[0]?.note || [...new Set(entries.map(entry => entry.note).filter(Boolean))].join(' / ') || '版本未读取', source: '' };
  }
  return { value: '', source: '' };
}

const MAINSTREAM_AGENT_ORDER: readonly string[] = [
  'claude', 'codex', 'antigravity', 'pi', 'opencode', 'grok-build',
  'cursor', 'copilot', 'kimi', 'dsh', 'mimocode', 'minimax-code',
  'qwen', 'codebuddy', 'mistral', 'omp', 'hermes', 'droid',
  'cline', 'commandcode', 'kilocode', 'snow', 'stepcode', 'amp',
  'gemini', 'devin',
];

function mainstreamRank(agentId: string): number {
  const index = MAINSTREAM_AGENT_ORDER.indexOf(agentId);
  return index >= 0 ? index : MAINSTREAM_AGENT_ORDER.length;
}

type ReadinessTone = 'ready' | 'needs_login' | 'missing' | 'unsupported';
type ReadinessLabel = '已就绪' | '需登录' | '未检测到' | '暂不支持';

type ReadinessView = {
  found: boolean;
  unsupported: boolean;
  badge: ReadinessLabel;
  tone: ReadinessTone;
  rolesDetail: string | null;
  modeLabel: string | null;
  resumeLabel: string | null;
  versionText: string;
  versionSource: string;
};

function agentReadiness(
  agent: AgentEntry,
  item: DiscoveryItem | undefined,
  runtime: RuntimeOption | undefined,
  login: LoginStatus | undefined,
  check?: VersionCheckState,
): ReadinessView {
  const found = runtime ? runtime.detection.status === 'found' : item?.status === 'executable_found';
  const unsupported = agent.integration_status === 'not_integrated';
  const usableIntegration = agent.integration_status === 'integrated' || agent.integration_status === 'experimental';

  let badge: ReadinessLabel;
  let tone: ReadinessTone;
  if (unsupported) {
    badge = '暂不支持';
    tone = 'unsupported';
  } else if (found) {
    if (login?.state === 'logged_out') {
      badge = '需登录';
      tone = 'needs_login';
    } else {
      badge = '已就绪';
      tone = 'ready';
    }
  } else {
    badge = '未检测到';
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
  if (agent.integration_status === 'experimental' && !canLead && !canWork) {
    canLead = coordinator?.status !== 'unsupported';
    canWork = worker?.status !== 'unsupported';
  }
  const roleParts = notIntegrated ? [] : [canLead && '主控', canWork && '执行者'].filter(Boolean) as string[];
  const rolesDetail = roleParts.length ? roleParts.join(' · ') : null;

  const resume = agent.capabilities.exact_resume;
  const resumeLabel = resume?.status === 'supported' ? '精确恢复' : null;

  const preApproval = agent.capabilities.pre_execution_approval;
  const modeLabel = usableIntegration
    ? agent.automatic_only
      ? '仅自动模式'
      : preApproval?.status === 'supported'
        ? '自动 / 精细'
        : '自动模式'
    : null;

  const version = versionSummary(item, runtime, check);
  return {
    found,
    unsupported,
    badge,
    tone,
    rolesDetail,
    modeLabel,
    resumeLabel,
    versionText: version.value,
    versionSource: version.source,
  };
}

function probeFacts(probe?: DiscoveryItem['versions'][number]) {
  return !probe ? null : probe.code ? '版本读取失败' : probe.version ? `命令读取版本 ${probe.version}` : '未能识别版本号';
}

function executableFacts(item: DiscoveryItem, executable: DiscoveryItem['executables'][number]) {
  const probe = findVersionProbe(item, [executable.executable, executable.discovered_path]);
  return [executable.package_version && `包版本 ${executable.package_version}（元数据）`, probeFacts(probe)].filter(Boolean).join(' · ');
}

function liveExecutableFacts(
  entry: NonNullable<RuntimeDetection['executables']>[number],
  item?: DiscoveryItem,
) {
  const candidates = [entry.executable, entry.path];
  const targets = new Set(candidates.map(normalizeExecutablePath).filter(Boolean));
  const matchedDiscovered = targets.size > 0
    ? item?.executables.find(
      candidate =>
        targets.has(normalizeExecutablePath(candidate.executable))
        || targets.has(normalizeExecutablePath(candidate.discovered_path)),
    )
    : undefined;
  const metadataVersion = entry.version ?? matchedDiscovered?.package_version ?? null;
  let metadataLabel: string | null = null;
  if (metadataVersion) {
    if (
      entry.version_source === 'package_json'
      || entry.version_source === 'package_metadata'
      || (!entry.version && matchedDiscovered?.package_version)
    ) {
      metadataLabel = `包版本 ${metadataVersion}（元数据）`;
    } else {
      const sourceText = versionSourceText(entry.version_source);
      metadataLabel = sourceText ? `版本 ${metadataVersion}（${sourceText}）` : `版本 ${metadataVersion}`;
    }
  }
  const probe = findVersionProbe(item, candidates);
  return [metadataLabel, probeFacts(probe)].filter(Boolean).join(' · ');
}

type ScannedExecutableRow = {
  key: string;
  path: string;
  facts: string;
};

function scannedExecutableEntries(item?: DiscoveryItem, runtime?: RuntimeOption): ScannedExecutableRow[] {
  const detection = detectionOf(runtime);
  if (detection) {
    if (detection.status !== 'found') return [];
    const liveEntries = detection.executables?.length
      ? detection.executables
      : detection.path
        ? [{ path: detection.path, executable: detection.path, method: detection.method ?? '', version: detection.version ?? null, version_source: detection.version_source ?? null }]
        : [];
    return liveEntries.map((entry, index) => {
      const path = entry.path || entry.executable;
      return {
        key: `${path}-${index}`,
        path,
        facts: liveExecutableFacts(entry, item) || '版本未读取',
      };
    });
  }
  return (item?.executables ?? []).map((executable, index) => ({
    key: `${executable.executable}-${index}`,
    path: executable.executable,
    facts: executableFacts(item!, executable) || '版本未读取',
  }));
}

function VersionCheckResult({ check }: { check?: VersionCheckState }) {
  if (!check || check.state === 'running') return null;
  if (check.state === 'failed') return <ErrorNotice tone="warning" compact role="alert" summary="版本验证没有完成，请重试。" detail={check.message} />;
  const { result } = check;
  if (result.status === 'verified') {
    return <p className="agent-detection-check" data-tone="success" role="status"><CircleCheck size={14} aria-hidden="true" />已运行 --version：<code>{result.version}</code></p>;
  }
  const summary = result.status === 'unverified' ? '找到了文件，但没有读到版本号。' : '没有可验证的入口，请重新检测。';
  return <ErrorNotice tone="warning" compact role="status" summary={summary} detail={[result.reason, result.repair_suggestion].filter(Boolean).join(' ')} />;
}

function InlineAgentUpdateBanner({
  api,
  agent,
  update,
  currentVersion,
  connected,
  busy,
  lastResult,
  onResult,
  onDismissResult,
  onUpdated,
  onRescan,
}: {
  api: AgentConfigApi;
  agent: AgentEntry;
  update?: AgentUpdateInfo;
  currentVersion: string | null;
  connected: boolean;
  busy: boolean;
  lastResult?: AgentUpdateRunResult | null;
  onResult: (result: AgentUpdateRunResult | null) => void;
  onDismissResult?: () => void;
  onUpdated: (result: AgentUpdateRunResult) => void;
  onRescan: () => void;
}) {
  const [copied, setCopied] = useState<'idle' | 'copied' | 'failed'>('idle');
  const [updating, setUpdating] = useState(false);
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

  const runResult = lastResult ?? null;
  const hasAvailableUpdate = Boolean(update?.update_available && update.latest_version);
  const fromVersion = cleanVersionTag(runResult?.ok ? runResult.installed_version : null) ?? currentVersion ?? cleanVersionTag(update?.installed_version);
  const toVersion = cleanVersionTag(runResult?.latest_version ?? update?.latest_version) ?? runResult?.latest_version ?? update?.latest_version;

  function copyCommand() {
    if (!update?.update_command) return;
    navigator.clipboard?.writeText(update.update_command).then(() => {
      if (!mounted.current) return;
      setCopied('copied');
      if (copyTimer.current) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => { if (mounted.current) setCopied('idle'); }, 2000);
    }).catch(() => { if (mounted.current) setCopied('failed'); });
  }

  async function runUpdate() {
    if (!connected || updating || !update?.update_command) return;
    setUpdating(true);
    setRunError('');
    onResult(null);
    try {
      const result = await api.runAgentUpdate(agent.id);
      if (!mounted.current) return;
      onResult(result);
      if (result.ok) onUpdated(result);
    } catch (error) {
      if (!mounted.current) return;
      setRunError(asConfigError(error).message);
    } finally {
      if (mounted.current) setUpdating(false);
    }
  }

  return (
    <div className="agent-mgmt-update-banner" aria-label={`${agent.display_name} 可用更新`}>
      {hasAvailableUpdate && update && (
        <div className="agent-mgmt-update-row">
          <div className="agent-mgmt-update-copy">
            <div className="agent-mgmt-update-title">
              <Download size={14} aria-hidden="true" />
              <strong>发现新版本</strong>
              <span className="agent-mgmt-update-ver tabular-nums">
                <code>{fromVersion ?? '当前'}</code>
                <ArrowRight size={12} aria-hidden="true" />
                <code>{toVersion ?? '最新'}</code>
              </span>
              <span className="agent-mgmt-update-method">{INSTALL_METHOD[update.install_method]}</span>
            </div>
            {update.update_command && (
              <code className="agent-mgmt-update-cmd">{update.update_command}</code>
            )}
          </div>
          <div className="agent-mgmt-update-actions">
            {update.update_command && (
              <>
                <Button
                  size="sm"
                  variant="primary"
                  icon={<Download size={14} aria-hidden="true" />}
                  busy={updating}
                  disabled={!connected || updating}
                  onClick={() => void runUpdate()}
                >
                  立即更新
                </Button>
                <Button
                  size="sm"
                  variant="secondary"
                  icon={copied === 'copied' ? <Check size={14} /> : <Copy size={14} />}
                  onClick={copyCommand}
                >
                  {copied === 'copied' ? '已复制' : '复制命令'}
                </Button>
              </>
            )}
            <Button
              size="sm"
              variant="quiet"
              icon={<RefreshCw size={14} />}
              disabled={!connected || busy || updating}
              onClick={onRescan}
            >
              重新检测版本
            </Button>
          </div>
        </div>
      )}

      {copied === 'failed' && <p className="choice-help" role="status">无法访问剪贴板，请手动复制上方命令。</p>}
      {updating && <p className="choice-help" role="status">正在执行更新命令…</p>}
      {runResult && (runResult.ok ? (
        <Notice
          tone="success"
          compact
          role="status"
          action={!hasAvailableUpdate && onDismissResult ? (
            <Button size="sm" variant="quiet" onClick={onDismissResult}>关闭</Button>
          ) : undefined}
        >
          {runResult.installed_version
            ? `已更新到 v${cleanVersionTag(runResult.installed_version) ?? runResult.installed_version}`
            : '已更新到最新版本'}
        </Notice>
      ) : (
        <ErrorNotice
          tone="error"
          compact
          role="alert"
          summary={runResult.error || '更新命令执行失败，请查看输出或复制命令手动更新。'}
          detail={runResult.exit_code !== null ? `退出码 ${runResult.exit_code}` : undefined}
        />
      ))}
      {runError && (
        <ErrorNotice tone="error" compact role="alert" summary="执行更新没有完成，请重试或复制命令手动更新。" detail={runError} />
      )}
      {runResult?.output.trim() && (
        <pre className="agent-update-output"><code>{runResult.output}</code></pre>
      )}
    </div>
  );
}

function AgentExecutableSection({
  api,
  agent,
  detection,
  platform,
  connected,
  busy,
  checking,
  versionCheck,
  onScan,
  onVerify,
  onSavePath,
  onClearPath,
}: {
  api: AgentConfigApi;
  agent: AgentEntry;
  detection?: RuntimeDetection;
  platform: Platform;
  connected: boolean;
  busy: boolean;
  checking: boolean;
  versionCheck?: VersionCheckState;
  onScan: () => void;
  onVerify: () => void;
  onSavePath: (path: string) => Promise<void>;
  onClearPath: () => Promise<void>;
}) {
  const errorId = useId();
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

  useEffect(() => {
    setEditing(false);
    setDraft('');
    setPathError('');
    setPathStatus('');
    pickerRequestRef.current = null;
    setPickerRequestId(null);
  }, [agent.id]);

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
    if (result.request_id !== expectedId || result.state === 'pending') return;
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
    setPending('save');
    setPathError('');
    setPathStatus('');
    try {
      await onSavePath(path);
      setEditing(false);
      setDraft('');
      setPathStatus('已保存手动路径。');
    } catch (error) {
      setPathError(asApiError(error).message);
    } finally {
      setPending(null);
    }
  }

  async function useEntry(path: string) {
    if (!connected || pending || switchingPath) return;
    cancelPicker();
    setSwitchingPath(path);
    setPathError('');
    setPathStatus('');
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
    setPending('clear');
    setPathError('');
    setPathStatus('');
    try {
      await onClearPath();
      setPathStatus('已清除手动路径，恢复自动查找。');
    } catch (error) {
      setPathError(asApiError(error).message);
    } finally {
      setPending(null);
    }
  }

  return (
    <div className="agent-mgmt-detection">
      <div className="agent-mgmt-section-head">
        <h4>安装与可执行入口</h4>
        <div className="agent-mgmt-section-actions">
          {found && (
            <Button
              size="sm"
              variant="quiet"
              icon={<Terminal size={14} />}
              busy={verifying}
              disabled={!connected}
              aria-disabled={verifying || undefined}
              onClick={() => { if (!verifying) onVerify(); }}
            >
              验证版本
            </Button>
          )}
          <Button
            size="sm"
            variant="quiet"
            icon={<RefreshCw size={14} />}
            busy={checking}
            disabled={!connected}
            aria-disabled={(busy || checking) || undefined}
            onClick={() => { if (!busy && !checking) onScan(); }}
          >
            检测当前入口
          </Button>
        </div>
      </div>

      {!detection ? (
        <div className="agent-mgmt-missing-block">
          <p className="choice-help">{checking ? '正在检测本机入口…' : `未检测到 ${agent.display_name}，可重新检测或手动指定可执行文件路径。`}</p>
          {!checking && !editing && (
            <div className="agent-mgmt-missing-actions">
              <Button size="sm" variant="secondary" icon={<RefreshCw size={14} />} disabled={!connected || busy} onClick={onScan}>
                重新检测
              </Button>
              <Button size="sm" variant="quiet" icon={<FolderInput size={14} />} disabled={!connected} onClick={() => { setEditing(true); setPathStatus(''); }}>
                手动指定路径…
              </Button>
            </div>
          )}
        </div>
      ) : found ? (
        <>
          <dl className="settings-facts agent-detection-facts">
            {detection.path && <div><dt>当前入口</dt><dd><ConfigPath path={detection.path} /></dd></div>}
            <div>
              <dt>识别方式</dt>
              <dd className="agent-detection-inline">
                <span>{methodLabel(detection.method) ?? '未提供'}</span>
                {manualPath && (
                  <Button size="sm" variant="quiet" busy={pending === 'clear'} disabled={!connected} aria-disabled={!!pending || !!switchingPath || undefined} onClick={() => void clear()}>
                    清除手动路径
                  </Button>
                )}
              </dd>
            </div>
            <div>
              <dt>安装版本</dt>
              <dd className="tabular-nums">
                {detection.version ?? '未读取'}
                {detection.version && versionSource && <span className="agent-detection-source"> · {versionSource}</span>}
              </dd>
            </div>
            {others.length > 0 && (
              <div>
                <dt>其他入口</dt>
                <dd>
                  <ul className="agent-detection-entries">
                    {others.map(entry => (
                      <li key={entry.path}>
                        <div className="agent-detection-entry-row">
                          <ConfigPath path={entry.path} />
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
                      </li>
                    ))}
                  </ul>
                </dd>
              </div>
            )}
          </dl>
          <VersionCheckResult check={versionCheck} />
        </>
      ) : (
        <div className="agent-mgmt-missing-block">
          <ErrorNotice
            tone={detection.status === 'unusable' ? 'warning' : 'info'}
            compact
            summary={detection.status === 'unusable' ? '找到的文件暂时无法直接运行，请重新检测或手动指定可执行文件路径。' : `未在本机检测到 ${agent.display_name}，可按下方指引安装后重新检测，或手动指定路径。`}
            detail={[detection.reason, detection.repair_suggestion].filter(Boolean).join(' ')}
          >
            {diagnostics.length > 0 && ` ${diagnostics.map(diagnosticLabel).join(' ')}`}
          </ErrorNotice>
          {!editing && (
            <div className="agent-mgmt-missing-actions">
              <Button size="sm" variant="secondary" icon={<RefreshCw size={14} />} busy={checking} disabled={!connected || busy} onClick={onScan}>
                重新检测
              </Button>
              <Button size="sm" variant="quiet" icon={<FolderInput size={14} />} disabled={!connected} onClick={() => { setEditing(true); setPathStatus(''); }}>
                手动指定路径…
              </Button>
            </div>
          )}
          {searched.length > 0 && (
            <details className="agent-detection-searched">
              <summary><span>找过的位置</span><span className="tabular-nums">{searched.length} 处</span></summary>
              <ol className="agent-detection-locations">{searched.map((location, index) => <li key={`${index}-${location}`}>{displayPath(location)}</li>)}</ol>
            </details>
          )}
        </div>
      )}

      <div className="agent-path">
        {manualPath && !found ? (
          <div className="agent-path-current">
            <span>手动指定的路径</span>
            <ConfigPath path={manualPath} />
            <Button size="sm" variant="quiet" busy={pending === 'clear'} disabled={!connected} aria-disabled={!!pending || !!switchingPath || undefined} onClick={() => void clear()}>
              清除
            </Button>
          </div>
        ) : editing ? (
          <form className="agent-path-form" onSubmit={event => void save(event)} noValidate>
            <div className="agent-path-input-row">
              <Field label="可执行文件的绝对路径" className="agent-path-field">
                <input
                  name="agent-executable-path"
                  value={draft}
                  autoComplete="off"
                  spellCheck={false}
                  autoFocus
                  placeholder={platform === 'windows' ? `例如 C:\\Tools\\${agent.executable_names[0] ?? 'agent'}.exe` : `例如 /usr/local/bin/${agent.executable_names[0] ?? 'agent'}`}
                  aria-invalid={pathError ? true : undefined}
                  aria-describedby={pathError ? errorId : undefined}
                  onChange={event => { setDraft(event.target.value); if (pathError) setPathError(''); }}
                />
              </Field>
              {!effectivePickerUnsupported && (
                <Button
                  size="sm"
                  variant="secondary"
                  type="button"
                  className="agent-path-browse"
                  icon={<FolderOpen size={14} aria-hidden="true" />}
                  busy={!!pickerRequestId}
                  disabled={!connected || !!pending || !!switchingPath || !!pickerRequestId}
                  onClick={browseExecutable}
                >
                  浏览文件…
                </Button>
              )}
            </div>
            {pathError && <div id={errorId}><ErrorNotice compact role="alert" summary="路径没有更新，请检查后重试。" detail={pathError} /></div>}
            <div className="agent-path-actions">
              <Button size="sm" variant="primary" type="submit" busy={pending === 'save'} disabled={!connected || !draft.trim()} aria-disabled={!!pending || undefined}>保存路径</Button>
              <Button size="sm" variant="quiet" onClick={() => { cancelPicker(); setEditing(false); setDraft(''); setPathError(''); }}>取消</Button>
            </div>
          </form>
        ) : found ? (
          <Button size="sm" variant="quiet" icon={<FolderInput size={14} />} disabled={!connected} onClick={() => { setEditing(true); setPathStatus(''); }}>
            改用其他可执行文件…
          </Button>
        ) : null}
        {!editing && pathError && <ErrorNotice compact role="alert" summary="路径没有更新，请检查后重试。" detail={pathError} />}
        {pathStatus && <p className="agent-path-status" role="status">{pathStatus}</p>}
      </div>
    </div>
  );
}

type ListFilter = 'all' | 'available' | 'missing';
type DetailView = 'overview' | 'config';

export type AgentManagementViewProps = {
  token: string;
  api: AgentConfigApi;
  runtimeApi: ApiClient;
  catalog: Catalog;
  detections: Detections;
  applied: Partial<Record<ConfigRuntime, AppliedView>>;
  channels: ChannelView[];
  presets: Preset[];
  projectId?: string;
  connected: boolean;
  selectedAgentId: string | null;
  onSelectAgent: (agentId: string) => void;
  openConfigRequest?: number;
  onConsumeOpenConfigRequest?: () => void;
  requestedChannel?: { channel: ChannelView; runtime?: ConfigRuntime } | null;
  onDismissRequestedChannel?: () => void;
  onAppliedChannel?: () => void;
  liveRefreshNonce: number;
  writerListRef?: RefObject<HTMLDivElement | null>;
  writersPaneRef?: RefObject<HTMLDivElement | null>;
  onDetections: (detections: ScanView) => void;
  onCreateChannel: (writer: { runtime: ConfigRuntime; name: string }) => void;
  onEditChannel: (channel: ChannelView, writer: { runtime: ConfigRuntime; name: string }) => void;
  onChannelSaved: (receipt: ChannelWriteReceipt) => void;
  onRefreshWriters: () => void;
  onOpenProviders?: () => void;
  onWriteBusyChange?: (busy: boolean) => void;
  onFailure?: (error: AgentConfigError) => void;
};

/**
 * Unified Magpie-style Agent Management screen (`设置 → Agent 管理`).
 * Combines local Agent detection, version verification, 1-click CLI updates, custom executable path selection,
 * capability/install evidence, and per-Agent mutually exclusive 模型来源 (AI 提供商账户 vs API 渠道) into one flow.
 */
export function AgentManagementView({
  token,
  api,
  runtimeApi,
  catalog,
  detections,
  applied,
  channels,
  presets,
  projectId,
  connected,
  selectedAgentId,
  onSelectAgent,
  openConfigRequest = 0,
  onConsumeOpenConfigRequest,
  requestedChannel,
  onDismissRequestedChannel,
  onAppliedChannel,
  liveRefreshNonce,
  writerListRef,
  writersPaneRef,
  onDetections,
  onCreateChannel,
  onEditChannel,
  onChannelSaved,
  onRefreshWriters,
  onOpenProviders,
  onWriteBusyChange,
  onFailure,
}: AgentManagementViewProps) {
  const magpieApi = useMemo(() => new MagpieAndAccountsApi(token), [token]);
  const latest = detections.state === 'not_scanned' ? null : detections as ScanView;
  const poll = useScanPoll(api, latest);
  const scan = poll.value && poll.value.command_id === latest?.command_id ? poll.value : latest;
  const write = useWrite(api, onFailure);

  const [platform, setPlatform] = useState<Platform>(currentPlatform);
  const [probeConfirm, setProbeConfirm] = useState(false);
  const [search, setSearch] = useState('');
  const [listFilter, setListFilter] = useState<ListFilter>('all');
  const [detailView, setDetailView] = useState<DetailView>(() => (
    requestedChannel || openConfigRequest > 0 ? 'config' : 'overview'
  ));

  const [hydrated, setHydrated] = useState<Record<string, RuntimeOption> | null>(null);
  const [hydrating, setHydrating] = useState(() => connected);
  const [hydrateError, setHydrateError] = useState('');
  const [hydrateAttempt, setHydrateAttempt] = useState(0);
  const [logins, setLogins] = useState<Record<string, LoginStatus>>({});
  const [versionChecks, setVersionChecks] = useState<Record<string, VersionCheckState>>({});
  const [updatesView, setUpdatesView] = useState<AgentUpdatesView | null>(null);
  const [lastUpdateResults, setLastUpdateResults] = useState<Record<string, AgentUpdateRunResult>>({});
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [updateError, setUpdateError] = useState('');
  const [modelSources, setModelSources] = useState<Record<string, AgentModelSourceView | null>>({});

  useEffect(() => {
    if (requestedChannel) setDetailView('config');
  }, [requestedChannel]);

  const lastConfigRequestRef = useRef(0);
  useEffect(() => {
    if (openConfigRequest > 0 && openConfigRequest !== lastConfigRequestRef.current) {
      lastConfigRequestRef.current = openConfigRequest;
      setDetailView('config');
      onConsumeOpenConfigRequest?.();
    }
  }, [openConfigRequest, onConsumeOpenConfigRequest]);

  function handleSelectAgent(agentId: string) {
    onSelectAgent(agentId);
    const target = catalog.agents.find(entry => entry.id === agentId);
    const isUnsupported = target?.integration_status === 'not_integrated';
    const matchesRequested = !isUnsupported && Boolean(requestedChannel && (!requestedChannel.runtime || requestedChannel.runtime === agentId));
    setDetailView(matchesRequested ? 'config' : 'overview');
  }

  useEffect(() => {
    if (!connected) { setHydrating(false); return; }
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
        }).catch(() => { /* Best-effort read-only login hydration. */ });
      }
    }).catch(error => {
      if (live) setHydrateError(asApiError(error).message);
    }).finally(() => {
      if (live) setHydrating(false);
    });
    return () => { live = false; };
  }, [runtimeApi, connected, hydrateAttempt, liveRefreshNonce]);

  const autoCheckedUpdates = useRef(false);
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
        }).catch(() => { /* Quiet background check. */ });
      }
    }).catch(() => { /* Updates endpoint is optional. */ });
    return () => { live = false; };
  }, [api, connected, hydrateAttempt, scan?.state === 'succeeded' ? scan.command_id : '']);

  useEffect(() => {
    if (poll.value && poll.value !== latest && poll.value.state !== 'sending') {
      onDetections(poll.value);
    }
  }, [poll.value, latest, onDetections]);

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

  function startScan(probe: boolean) {
    if (!connected || write.locked || scan?.state === 'sending') return;
    const body = { command_id: newId('scan'), probe_versions: probe };
    setProbeConfirm(false);
    setHydrateAttempt(value => value + 1);
    write.run(
      body.command_id,
      client => client.scan(body),
      operation => operation.kind === 'scan' && operation.receipt.command_id === body.command_id ? operation.receipt : null,
      onDetections,
    );
  }

  async function verifyVersion(agentId: string) {
    if (!connected || versionChecks[agentId]?.state === 'running') return;
    setVersionChecks(current => ({ ...current, [agentId]: { state: 'running' } }));
    try {
      const result = await runtimeApi.checkAgentRuntimeVersion(agentId);
      setVersionChecks(current => ({ ...current, [agentId]: { state: 'done', result } }));
    } catch (error) {
      setVersionChecks(current => ({ ...current, [agentId]: { state: 'failed', message: asApiError(error).message } }));
    }
  }

  async function changePath(agentId: string, path: string | null) {
    if (!connected) throw new ApiError('runtime_api_unavailable', '本地服务未连接，暂时不能保存路径。', 0);
    if (path === null) await runtimeApi.clearAgentRuntimeExecutablePath(agentId);
    else await runtimeApi.setAgentRuntimeExecutablePath(agentId, path);
    setVersionChecks(current => Object.fromEntries(Object.entries(current).filter(([id]) => id !== agentId)));
    setHydrateAttempt(value => value + 1);
  }

  const scanning = scan?.state === 'sending';
  const busy = scanning || write.locked;
  const detecting = scanning || write.busy || hydrating;
  const [previous, setPrevious] = useState(scan?.result ?? null);
  useEffect(() => { if (scan?.result) setPrevious(scan.result); }, [scan?.result]);
  const result = scan?.result ?? (scanning ? previous : null);
  const itemsById = useMemo(() => new Map((result?.items ?? []).map(item => [item.agent_id, item])), [result]);
  const detectedReady = !!result || hydrated !== null;

  const readinessById = useMemo(() => {
    const map = new Map<string, ReadinessView>();
    for (const agent of catalog.agents) {
      map.set(agent.id, agentReadiness(agent, itemsById.get(agent.id), hydrated?.[agent.id], logins[agent.id], versionChecks[agent.id]));
    }
    return map;
  }, [catalog.agents, itemsById, hydrated, logins, versionChecks]);

  const updatesById = useMemo(
    () => new Map((updatesView?.items ?? []).map(item => [item.agent_id, item])),
    [updatesView],
  );

  const sortedAgents = useMemo(() => {
    const tierOf = (agentId: string) => {
      const readiness = readinessById.get(agentId);
      if (readiness?.unsupported) return 2;
      return readiness?.found ? 0 : 1;
    };
    return [...catalog.agents].sort((left, right) => {
      const leftTier = tierOf(left.id);
      const rightTier = tierOf(right.id);
      if (leftTier !== rightTier) return leftTier - rightTier;
      const leftRank = mainstreamRank(left.id);
      const rightRank = mainstreamRank(right.id);
      if (leftRank !== rightRank) return leftRank - rightRank;
      return left.display_name.localeCompare(right.display_name);
    });
  }, [catalog.agents, readinessById]);

  const needle = search.trim().toLocaleLowerCase();
  const visibleAgents = useMemo(() => (
    sortedAgents.filter(agent => {
      const readiness = readinessById.get(agent.id);
      const available = Boolean(readiness?.found && !readiness?.unsupported);
      if (listFilter === 'available' && !available) return false;
      if (listFilter === 'missing' && (readiness?.found || readiness?.unsupported)) return false;
      if (!needle) return true;
      return `${agent.display_name} ${agent.id} ${agent.executable_names.join(' ')}`.toLocaleLowerCase().includes(needle);
    })
  ), [sortedAgents, readinessById, listFilter, needle]);

  const activeAgent = sortedAgents.find(agent => agent.id === selectedAgentId)
    ?? sortedAgents[0];

  useEffect(() => {
    if (!connected || !activeAgent) return;
    let live = true;
    const controller = new AbortController();
    magpieApi.agentModelSource(activeAgent.id, controller.signal)
      .then(view => {
        if (live) setModelSources(current => ({ ...current, [activeAgent.id]: view }));
      })
      .catch(() => {
        // Endpoint may not be enabled on older servers; WriterCard derives gracefully from applied state.
      });
    return () => {
      live = false;
      controller.abort();
    };
  }, [magpieApi, connected, activeAgent?.id, liveRefreshNonce]);

  useEffect(() => {
    writersPaneRef?.current?.scrollTo?.(0, 0);
  }, [activeAgent?.id, detailView, writersPaneRef]);

  const writers = useMemo(
    () => catalog.agents.flatMap(agent => agent.config_writer === 'none' ? [] : [{ runtime: agent.config_writer, name: agent.display_name, id: agent.id }]),
    [catalog.agents],
  );

  const availableCount = sortedAgents.filter(agent => {
    const readiness = readinessById.get(agent.id);
    return Boolean(readiness?.found && !readiness?.unsupported);
  }).length;
  const missingCount = sortedAgents.filter(agent => {
    const readiness = readinessById.get(agent.id);
    return Boolean(!readiness?.found && !readiness?.unsupported);
  }).length;
  const availableUpdates = useMemo(() => sortedAgents.filter(agent => {
    const readiness = readinessById.get(agent.id);
    const info = updatesById.get(agent.id);
    if (!info?.update_available || !info.latest_version) return false;
    if (readiness?.unsupported) return false;
    return detectedReady ? Boolean(readiness?.found) : Boolean(info.installed_version);
  }), [sortedAgents, readinessById, updatesById, detectedReady]);
  const availableUpdatesCount = availableUpdates.length;

  useEffect(() => {
    if (!updatesView) return;
    window.dispatchEvent(
      new CustomEvent('prismlab:agent-updates-changed', {
        detail: {
          count: availableUpdates.length,
          names: availableUpdates.map(agent => agent.display_name),
        },
      }),
    );
  }, [updatesView, availableUpdates]);

  const statusLine = detecting
    ? (detectedReady ? '正在重新检测本机 Agent…' : '正在检测本机 Agent…')
    : scan?.state === 'outcome_unknown'
      ? '上次检测结果未知'
      : scan?.state === 'failed'
        ? '检测未完成'
        : detectedReady
          ? `本机可用 ${availableCount} / ${sortedAgents.length}${availableUpdatesCount > 0 ? ` · ${availableUpdatesCount} 个可更新` : ''}`
          : hydrateError
            ? '检测未完成'
            : `目录共 ${sortedAgents.length} 个 Agent`;

  const activeReadiness = activeAgent ? readinessById.get(activeAgent.id) : undefined;
  const activeItem = activeAgent ? itemsById.get(activeAgent.id) : undefined;
  const activeRuntime = activeAgent ? hydrated?.[activeAgent.id] : undefined;
  const activeScannedExecutables = scannedExecutableEntries(activeItem, activeRuntime);
  const activeUpdate = activeAgent ? updatesById.get(activeAgent.id) : undefined;
  const activeLastUpdateResult = activeAgent ? lastUpdateResults[activeAgent.id] : undefined;
  const activeDisplayVersion = activeReadiness
    ? (cleanVersionTag(activeReadiness.versionText) ?? cleanVersionTag(activeUpdate?.installed_version))
    : null;
  const activeHasUpdate = Boolean(!activeReadiness?.unsupported && activeUpdate?.update_available && activeUpdate.latest_version);
  const activeCustom = activeAgent ? isCustomAgent(activeAgent) : false;
  const activeOfficialUrl = activeAgent?.install_guides[0]?.source_url;
  const activePendingIntegration = activeAgent?.integration_status === 'driver_pending';
  const effectiveDetailView: DetailView = activeReadiness?.unsupported ? 'overview' : detailView;

  const activeApplied = activeAgent && activeAgent.config_writer !== 'none' ? applied[activeAgent.config_writer] : undefined;
  const activeManaged = activeApplied?.status === 'managed';
  const activeChannelName = activeManaged && activeApplied?.channel_id
    ? (channels.find(channel => channel.id === activeApplied.channel_id)?.name ?? '工作台渠道')
    : null;
  const activeModelSource = activeAgent ? modelSources[activeAgent.id] : null;
  const activeSourceHost = activeModelSource?.base_url
    ? activeModelSource.base_url.replace(/^https?:\/\//i, '').replace(/\/.*$/, '')
    : activeApplied?.current?.base_host ?? null;
  const activeSourceLabel = activeManaged
    ? `API 渠道：${activeChannelName ?? activeModelSource?.channel_name ?? '工作台渠道'}`
    : activeModelSource?.source === 'magpie'
      ? activeSourceHost
        ? `本机 Magpie（${activeSourceHost}）`
        : (activeModelSource.channel_name ?? '本机 Magpie')
      : activeModelSource?.source === 'custom_api'
        ? activeSourceHost
          ? `自定义 API（${activeSourceHost}）`
          : '自定义 API'
        : activeModelSource?.mode === 'api_channel'
          ? `API 渠道：${activeModelSource.channel_name ?? activeSourceHost ?? '本机 API 配置'}`
          : '原生账户';
  const activeDefaultModel = activeApplied?.current?.model ?? activeModelSource?.default_model ?? null;
  const heroMetaItems = activeReadiness
    ? [activeReadiness.rolesDetail, activeReadiness.modeLabel, activeReadiness.resumeLabel].filter((item): item is string => Boolean(item))
    : [];

  return (
    <section className="settings-section agent-mgmt-section" aria-labelledby="settings-agents-title" data-setting-id="agent-management" tabIndex={-1}>
      <header className="preferences-heading settings-tab-heading">
        <div>
          <h2 id="settings-agents-title">Agent 管理</h2>
          <p className="settings-scope">统一管理本机 Agent 检测、版本更新、入口路径、模型来源与原生登录。</p>
        </div>
        <div className="agent-mgmt-toolbar-actions">
          <Button
            size="sm"
            variant="secondary"
            icon={<Download size={14} aria-hidden="true" />}
            busy={checkingUpdates}
            disabled={!connected || checkingUpdates}
            onClick={() => void handleCheckUpdates()}
          >
            检查更新
          </Button>
          <IconButton
            size="sm"
            label="重新检测"
            icon={<RefreshCw size={14} className={detecting ? 'spin' : undefined} />}
            aria-busy={detecting || undefined}
            disabled={!connected}
            aria-disabled={busy || undefined}
            onClick={() => startScan(false)}
          />
          <IconButton
            size="sm"
            label="读取版本…"
            icon={<Terminal size={14} />}
            disabled={!connected}
            aria-disabled={busy || undefined}
            onClick={() => { if (!busy) setProbeConfirm(true); }}
          />
        </div>
      </header>

      <div className="agent-mgmt-status-strip">
        <span className="agent-directory-status tabular-nums" role="status">{statusLine}</span>
        {onOpenProviders && (
          <Button size="sm" variant="quiet" onClick={onOpenProviders}>
            管理 AI 提供商账户与 API 渠道
          </Button>
        )}
      </div>

      <WriteStatus write={write} />
      {poll.stalled && scanning && (
        <Notice tone="warning" compact>
          检测仍在进行，已停止自动刷新。
          <Button size="sm" variant="quiet" onClick={() => void poll.refresh()}>刷新状态</Button>
        </Notice>
      )}
      {poll.error && (poll.error.code === 'command_conflict'
        ? <ErrorNotice compact role="alert" summary="此命令编号已用于其他操作，请重新检测。" />
        : <ErrorNotice compact role="alert" summary="无法读取检测状态，请刷新重试。" detail={poll.error} />)}
      {updateError && <ErrorNotice tone="warning" compact role="status" summary="检查更新没有完成，请重试。" detail={updateError} />}
      {catalog.diagnostics.length > 0 && (
        <Notice tone="warning" title="部分自定义 Agent 文件未加载">
          <ul>{catalog.diagnostics.map(item => <li key={`${item.file_name}-${item.code}`}><code>{item.file_name}</code>：{diagnosticLabel(item.code)}</li>)}</ul>
        </Notice>
      )}
      {hydrateError && !detecting && (
        <ErrorNotice
          tone="warning"
          compact
          role="alert"
          summary="本机检测结果没有载入，请重试。"
          detail={hydrateError}
          action={<Button size="sm" variant="quiet" icon={<RefreshCw size={14} />} disabled={!connected} onClick={() => setHydrateAttempt(value => value + 1)}>重试</Button>}
        />
      )}
      {requestedChannel && !requestedChannel.runtime && (
        <div className="settings-selected-channel settings-selected-channel-banner" role="status">
          <span>
            选择使用 <strong>{channels.find(channel => channel.id === requestedChannel.channel.id)?.name ?? requestedChannel.channel.name}</strong> 的 Agent
          </span>
          {onDismissRequestedChannel && (
            <Button size="sm" variant="quiet" onClick={onDismissRequestedChannel}>清除选择</Button>
          )}
        </div>
      )}

      <div className="settings-agent-workspace agent-mgmt-workspace">
        <label className="settings-agent-mobile">
          Agent
          <select className="select" value={activeAgent?.id ?? ''} onChange={event => handleSelectAgent(event.target.value)}>
            {sortedAgents.map(agent => <option key={agent.id} value={agent.id}>{agent.display_name}</option>)}
          </select>
        </label>

        <aside className="settings-agent-sidebar agent-mgmt-rail">
          <label className="search-box">
            <Search size={14} aria-hidden="true" />
            <input
              aria-label="搜索可配置的 Agent"
              placeholder="搜索 Agent…"
              value={search}
              onChange={event => setSearch(event.target.value)}
            />
            {search && <IconButton size="sm" label="清空 Agent 搜索" icon={<X size={14} />} onClick={() => setSearch('')} />}
          </label>
          <div className="agent-mgmt-rail-filters segmented" role="group" aria-label="筛选 Agent 状态">
            {([
              ['all', `全部 (${sortedAgents.length})`],
              ['available', `可用 (${availableCount})`],
              ['missing', `未检测到 (${missingCount})`],
            ] as const).map(([id, label]) => (
              <button key={id} type="button" aria-pressed={listFilter === id} onClick={() => setListFilter(id)}>
                {label}
              </button>
            ))}
          </div>
          <nav className="settings-agent-list" aria-label="选择要配置的 Agent">
            {visibleAgents.map(agent => {
              const readiness = readinessById.get(agent.id);
              const unsupported = Boolean(readiness?.unsupported);
              const installed = Boolean(readiness?.found);
              const usable = installed && !unsupported;
              const managed = !unsupported && agent.config_writer !== 'none' && applied[agent.config_writer]?.status === 'managed';
              const agentSource = modelSources[agent.id];
              const updateInfo = updatesById.get(agent.id);
              const hasUpdate = Boolean(usable && updateInfo?.update_available && updateInfo.latest_version);
              const version = cleanVersionTag(readiness?.versionText) ?? cleanVersionTag(updateInfo?.installed_version);
              const statusText = unsupported
                ? '暂不支持'
                : !installed
                  ? '未检测到'
                  : managed
                    ? 'API 渠道'
                    : agentSource?.source === 'magpie'
                      ? '本机 Magpie'
                      : agentSource?.source === 'custom_api'
                        ? '自定义 API'
                        : readiness?.badge === '需登录'
                          ? '需登录'
                          : version
                            ? `v${version}`
                            : '已就绪';
              return (
                <button
                  type="button"
                  key={agent.id}
                  aria-current={activeAgent?.id === agent.id ? 'true' : undefined}
                  data-installed={usable ? 'true' : undefined}
                  data-missing={!installed && !unsupported ? 'true' : undefined}
                  data-unsupported={unsupported ? 'true' : undefined}
                  data-managed={managed ? 'true' : undefined}
                  onClick={() => handleSelectAgent(agent.id)}
                >
                  <AgentAvatar runtime={agent.id} />
                  <span>
                    <strong>{agent.display_name}</strong>
                    <small className={usable ? 'is-installed tabular-nums' : 'tabular-nums'}>
                      <span>{statusText}</span>
                      {hasUpdate && <span className="agent-mgmt-update-tag"> · 可更新</span>}
                    </small>
                  </span>
                </button>
              );
            })}
          </nav>
          {!visibleAgents.length && (
            <EmptyState compact icon={<Search size={20} />} title="没有匹配的 Agent" action={<Button size="sm" variant="quiet" onClick={() => { setSearch(''); setListFilter('all'); }}>重置筛选</Button>} />
          )}
        </aside>

        <div ref={writersPaneRef} className="settings-writers-pane agent-mgmt-detail-pane">
          {activeAgent && activeReadiness && (
            <div className="agent-mgmt-detail-stack">
              <section
                key={activeAgent.id}
                className={`agent-mgmt-card${effectiveDetailView === 'overview' ? ' agent-mgmt-overview' : ' agent-mgmt-hero-only'}`}
                data-unsupported={activeReadiness.unsupported ? 'true' : undefined}
                aria-label={`${activeAgent.display_name} 状态与安装`}
              >
                <header className="agent-mgmt-hero">
                  <div className="agent-mgmt-hero-main">
                    <AgentAvatar runtime={activeAgent.id} className="agent-mgmt-hero-avatar" />
                    <div className="agent-mgmt-hero-info">
                      <div className="agent-mgmt-hero-title-row">
                        <h3>{activeAgent.display_name}</h3>
                        {activeDisplayVersion && (
                          <span className="agent-readiness-version tabular-nums" title={activeReadiness.versionSource ? `版本来源：${activeReadiness.versionSource}` : undefined}>
                            v{activeDisplayVersion}
                          </span>
                        )}
                        {activeReadiness.unsupported ? (
                          <span className="agent-readiness-pill" data-tone="unsupported">
                            {activeReadiness.badge}
                          </span>
                        ) : (
                          <StatusChip
                            tone={activeReadiness.tone === 'ready' ? 'green' : activeReadiness.tone === 'needs_login' ? 'amber' : 'neutral'}
                            dot={activeReadiness.tone === 'ready'}
                          >
                            {activeReadiness.badge}
                          </StatusChip>
                        )}
                      </div>
                      {(heroMetaItems.length > 0 || activeOfficialUrl) && (
                        <p className="agent-mgmt-hero-meta">
                          {heroMetaItems.map((item, index) => (
                            <span key={item} className="agent-mgmt-hero-meta-item">
                              {index > 0 && <span aria-hidden="true">·</span>}
                              <span>{item}</span>
                            </span>
                          ))}
                          {activeOfficialUrl && (
                            <span className="agent-mgmt-hero-meta-item">
                              {heroMetaItems.length > 0 && <span aria-hidden="true">·</span>}
                              <a className="agent-directory-official" href={activeOfficialUrl} target="_blank" rel="noreferrer noopener">
                                官方说明<ExternalLink size={12} aria-hidden="true" />
                              </a>
                            </span>
                          )}
                        </p>
                      )}
                    </div>
                  </div>

                  <div className="agent-mgmt-view-toggle segmented" role="tablist" aria-label={`${activeAgent.display_name} 详情视图`}>
                    <button
                      type="button"
                      role="tab"
                      id={`agent-view-overview-${activeAgent.id}`}
                      aria-selected={effectiveDetailView === 'overview'}
                      aria-controls={`agent-view-panel-${activeAgent.id}`}
                      onClick={() => setDetailView('overview')}
                    >
                      <Info size={13} aria-hidden="true" />
                      <span>概览</span>
                    </button>
                    <button
                      type="button"
                      role="tab"
                      id={`agent-view-config-${activeAgent.id}`}
                      aria-selected={effectiveDetailView === 'config'}
                      aria-controls={`agent-view-panel-${activeAgent.id}`}
                      disabled={activeReadiness.unsupported}
                      title={activeReadiness.unsupported ? '该 Agent 当前暂不支持接入协作配置' : undefined}
                      onClick={() => { if (!activeReadiness.unsupported) setDetailView('config'); }}
                    >
                      <Settings2 size={13} aria-hidden="true" />
                      <span>配置</span>
                    </button>
                  </div>
                </header>

                {effectiveDetailView === 'overview' && (
                  <div
                    id={`agent-view-panel-${activeAgent.id}`}
                    role="tabpanel"
                    aria-labelledby={`agent-view-overview-${activeAgent.id}`}
                    className="agent-mgmt-overview-body"
                  >
                    {activeReadiness.unsupported && (
                      <Notice tone="info" compact>
                        该 Agent 当前暂不支持接入 PrismLab 协作运行（保留目录与账户入口，后续协议就绪后开放）。
                      </Notice>
                    )}
                    {!activeReadiness.unsupported && activePendingIntegration && (
                      <Notice tone="warning" compact>此 Agent 尚未接入协作，安装后仍不能在 Lab 中运行。</Notice>
                    )}
                    {activeAgent.notices
                      ?.filter(notice => !notice.code.startsWith('experimental') && !/实验性|待核对|待实测|未实测|仍待.*实测/.test(notice.message))
                      .map(notice => (
                        <Notice key={notice.code} tone="info" compact>{notice.message}</Notice>
                      ))}

                    {activeReadiness.found && !activeReadiness.unsupported && (
                      <div className="agent-mgmt-source-strip">
                        <div className="agent-mgmt-source-copy">
                          <span className="agent-mgmt-source-label">当前模型来源</span>
                          <div className="agent-mgmt-source-value-row">
                            <strong>{activeSourceLabel}</strong>
                            {activeDefaultModel && (
                              <span className="agent-mgmt-source-model-wrap">
                                <ModelBrandIcon model={activeDefaultModel} size={13} />
                                <code className="agent-mgmt-source-model">{activeDefaultModel}</code>
                              </span>
                            )}
                          </div>
                        </div>
                        <Button size="sm" variant="secondary" onClick={() => setDetailView('config')}>
                          <span>去配置</span>
                          <ArrowRight size={13} aria-hidden="true" />
                        </Button>
                      </div>
                    )}

                    {((activeHasUpdate && activeUpdate) || activeLastUpdateResult) && (
                      <InlineAgentUpdateBanner
                        key={activeAgent.id}
                        api={api}
                        agent={activeAgent}
                        update={activeUpdate}
                        currentVersion={activeDisplayVersion}
                        connected={connected}
                        busy={busy}
                        lastResult={activeLastUpdateResult}
                        onResult={result => {
                          setLastUpdateResults(current => {
                            if (!result) {
                              const { [activeAgent.id]: _removed, ...rest } = current;
                              return rest;
                            }
                            return { ...current, [activeAgent.id]: result };
                          });
                        }}
                        onDismissResult={() => {
                          setLastUpdateResults(current => {
                            const { [activeAgent.id]: _removed, ...rest } = current;
                            return rest;
                          });
                        }}
                        onUpdated={updatedResult => {
                          setUpdatesView(current => current ? {
                            ...current,
                            items: current.items.map(entry => entry.agent_id === updatedResult.agent_id ? {
                              ...entry,
                              installed_version: updatedResult.installed_version ?? entry.installed_version,
                              latest_version: updatedResult.latest_version ?? entry.latest_version,
                              update_available: updatedResult.update_available,
                            } : entry),
                          } : current);
                          setVersionChecks(current => Object.fromEntries(Object.entries(current).filter(([id]) => id !== updatedResult.agent_id)));
                          setHydrateAttempt(value => value + 1);
                          startScan(false);
                        }}
                        onRescan={() => startScan(false)}
                      />
                    )}

                    <AgentExecutableSection
                      api={api}
                      agent={activeAgent}
                      detection={detectionOf(activeRuntime)}
                      platform={platform}
                      connected={connected}
                      busy={busy}
                      checking={detecting}
                      versionCheck={versionChecks[activeAgent.id]}
                      onScan={() => startScan(false)}
                      onVerify={() => void verifyVersion(activeAgent.id)}
                      onSavePath={path => changePath(activeAgent.id, path)}
                      onClearPath={() => changePath(activeAgent.id, null)}
                    />

                    {!activeReadiness.found && activeAgent.install_guides.length > 0 && (
                      <details className="agent-directory-disclosure" open>
                        <summary><span>安装指引</span></summary>
                        <AgentInstallGuides guides={activeAgent.install_guides} platform={platform} onPlatform={setPlatform} />
                      </details>
                    )}

                    <details className="agent-directory-disclosure">
                      <summary><span>路径与诊断详情</span></summary>
                      <div className="agent-directory-disclosure-body">
                        {activeScannedExecutables.length > 0 && (
                          <ul className="agent-directory-sources" aria-label="完整扫描记录的入口">
                            {activeScannedExecutables.map(entry => (
                              <li key={entry.key}>
                                <strong>{entry.facts || '版本未读取'}</strong>
                                <ConfigPath path={entry.path} />
                              </li>
                            ))}
                          </ul>
                        )}
                        <dl className="settings-facts agent-directory-facts">
                          <div><dt>目录来源</dt><dd>{activeCustom ? '自定义（agents.d）' : '内置目录'}</dd></div>
                          <div><dt>可执行名</dt><dd className="mono">{activeAgent.executable_names.join('、')}</dd></div>
                          {!!activeItem?.diagnostics?.length && (
                            <div><dt>检测诊断</dt><dd><ul className="settings-guide-facts">{activeItem.diagnostics.map(code => <li key={code}>{diagnosticLabel(code)}</li>)}</ul></dd></div>
                          )}
                        </dl>
                        {!!activeItem?.traces?.length && (
                          <div className="agent-directory-traces">
                            <h4>目录痕迹</h4>
                            {activeItem.traces.map(trace => <ConfigPath key={trace} path={trace} />)}
                          </div>
                        )}
                        {activeReadiness.found && activeAgent.install_guides.length > 0 && (
                          <div className="agent-mgmt-install-secondary">
                            <h4>安装与升级指引</h4>
                            <AgentInstallGuides guides={activeAgent.install_guides} platform={platform} onPlatform={setPlatform} />
                          </div>
                        )}
                      </div>
                    </details>
                  </div>
                )}
              </section>

              <div
                id={effectiveDetailView === 'config' ? `agent-view-panel-${activeAgent.id}` : undefined}
                role={effectiveDetailView === 'config' ? 'tabpanel' : undefined}
                aria-labelledby={effectiveDetailView === 'config' ? `agent-view-config-${activeAgent.id}` : undefined}
                ref={writerListRef}
                hidden={effectiveDetailView !== 'config'}
                className="settings-writers agent-mgmt-config-host"
              >
                {writers.map(writer => {
                  const isActiveWriter = effectiveDetailView === 'config' && writer.id === activeAgent.id;
                  return (
                    <div key={writer.id} hidden={!isActiveWriter}>
                      <WriterCard
                        api={api}
                        runtime={writer.runtime}
                        agentName={writer.name}
                        applied={applied[writer.runtime]}
                        channels={channels}
                        presets={presets}
                        visible={isActiveWriter}
                        refreshNonce={liveRefreshNonce}
                        modelSource={modelSources[writer.id]}
                        nativeAccountContent={
                          isActiveWriter ? (
                            <NativeLoginCard
                              api={runtimeApi}
                              runtime={writer.id}
                              projectId={projectId}
                              guides={catalog.agents.find(entry => entry.id === writer.id)?.login_guides}
                              connected={connected}
                              onInstall={() => { setDetailView('overview'); }}
                            />
                          ) : undefined
                        }
                        requestedChannel={
                          requestedChannel && (requestedChannel.runtime === writer.runtime || (!requestedChannel.runtime && isActiveWriter))
                            ? requestedChannel.channel
                            : undefined
                        }
                        onCreateChannel={() => onCreateChannel({ runtime: writer.runtime, name: writer.name })}
                        onEditChannel={channel => onEditChannel(channel, { runtime: writer.runtime, name: writer.name })}
                        onChannelSaved={onChannelSaved}
                        onAppliedChannel={onAppliedChannel}
                        connected={connected}
                        onChanged={onRefreshWriters}
                        onWriteBusyChange={onWriteBusyChange}
                        onFailure={onFailure}
                      />
                    </div>
                  );
                })}

                {effectiveDetailView === 'config' && activeAgent.config_writer === 'none' && (
                    <article className="settings-writer settings-native-only" aria-label={`${activeAgent.display_name} 配置`}>
                      <header>
                        <AgentAvatar runtime={activeAgent.id} className="settings-runtime-avatar" />
                        <div className="settings-writer-identity">
                          <div>
                            <h3>{activeAgent.display_name} 模型来源</h3>
                            <StatusChip tone={activeReadiness.found ? 'green' : 'neutral'} dot={activeReadiness.found}>
                              {activeReadiness.found ? '原生配置' : '未检测到'}
                            </StatusChip>
                          </div>
                          <p>
                            {activeAgent.id === 'antigravity'
                              ? '可在官方 Google 账号登录与本机配置之间直接切换。'
                              : activeReadiness.found
                                ? '当前通过原生登录与本机配置文件读取模型，暂不经由工作台直接改写配置文件。'
                                : '安装完成后将沿用 Agent 原生登录与本机模型配置。'}
                          </p>
                        </div>
                      </header>

                      {activeAgent.id === 'antigravity' ? (
                        <AntigravityAuth
                          api={api}
                          runtimeApi={runtimeApi}
                          projectId={projectId}
                          connected={connected}
                          onChanged={onRefreshWriters}
                          onFailure={onFailure}
                        />
                      ) : (
                        <div className="settings-source-row settings-model-source-picker">
                          <div className="settings-model-source-head">
                            <span>模型来源</span>
                            <small>此运行时目前由原生登录与本机配置管理。</small>
                          </div>
                          <div className="settings-source-options" role="group" aria-label={`${activeAgent.display_name} 模型来源`}>
                            <button type="button" aria-pressed="true" disabled>
                              <UserCheck size={14} aria-hidden="true" />
                              <span>使用 AI 提供商账户（原生登录）</span>
                              <Check size={14} aria-hidden="true" />
                            </button>
                          </div>
                        </div>
                      )}

                      <AgentLiveConfig
                        api={api}
                        runtime={activeAgent.id}
                        displayName={activeAgent.display_name}
                        configWriter="none"
                        channels={channels}
                        modelSource={activeModelSource}
                        connected={connected}
                        onFailure={onFailure}
                        refreshNonce={liveRefreshNonce}
                      />

                      {activeAgent.id !== 'antigravity' && (
                        <NativeLoginCard
                          api={runtimeApi}
                          runtime={activeAgent.id}
                          projectId={projectId}
                          guides={activeAgent.login_guides}
                          connected={connected}
                          onInstall={() => { setDetailView('overview'); }}
                        />
                      )}

                      {!!activeItem?.traces?.length && (
                        <details className="settings-writer-details">
                          <summary><span>本机配置位置</span><ChevronDown size={14} aria-hidden="true" /></summary>
                          <div className="settings-native-paths">{activeItem.traces.map(path => <ConfigPath path={path} key={path} />)}</div>
                        </details>
                      )}
                    </article>
                  )}
              </div>
            </div>
          )}
        </div>
      </div>

      {probeConfirm && (
        <Modal title="读取 Agent 版本" onClose={() => setProbeConfirm(false)}>
          <div className="modal-body">
            <p>会重新查找入口，并对找到的每个入口运行一次版本命令（隐藏窗口、5 秒上限）；不会安装、登录、启动会话或调用模型。</p>
          </div>
          <ModalFooter>
            <Button variant="secondary" onClick={() => setProbeConfirm(false)}>取消</Button>
            <Button variant="primary" disabled={!connected} onClick={() => startScan(true)}>读取版本</Button>
          </ModalFooter>
        </Modal>
      )}
    </section>
  );
}
