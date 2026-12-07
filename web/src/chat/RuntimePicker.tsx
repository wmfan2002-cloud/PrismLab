import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Check, ChevronDown, RefreshCw } from 'lucide-react';
import { ApiClient, asApiError, type ApiError } from '../api';
import { Button, errorDetail, Modal, Notice, StatusChip, Tag, TextButton, type ChipTone } from '../ui';
import { capabilityClass, capabilityLabel } from '../capabilities';
import AgentAvatar from './AgentAvatar';
import AgentVersionEvidence from './AgentVersionEvidence';
import AgentInstallDialog from '../settings/AgentInstallDialog';
import NativeLoginTerminal from '../settings/NativeLoginTerminal';
import type { LoginStatus, RuntimeOption } from './types';

/** Offered only when the catalog cannot be read: the two dedicated runtimes stay choosable, next to the error. */
const NATIVE_FALLBACK: RuntimeOption[] = (['codex', 'claude'] as const).map(runtime => ({
  runtime, display_name: runtime === 'codex' ? 'Codex' : 'Claude Code', custom: false, driver: null, integration_status: 'integrated',
  launch: { state: 'dedicated', verified: true, code: null, reason: '由 Claude Code / Codex 专用适配器启动。' },
  detection: { status: 'unusable', count: 0, version: null, version_source: null, code: null, reason: 'Agent 目录暂不可读，检测结果未知。' },
  modes: { automatic: true, fine: runtime === 'claude', summary_only: runtime === 'claude', reason: null },
  roles: ['coordinator', 'executor'], model_arguments: true, exact_resume: true, capabilities: [], notices: [],
  automatic_approval: { state: 'native_bypass', label: '自动模式 · 原生免审批' },
}));

/** One shared empty list, so clearing an already empty list is not a state change. */
const NO_OPTIONS: RuntimeOption[] = [];

/**
 * Reads the catalog listing once per open dialog; nothing is started or probed by it. Until a first listing arrives
 * there are no options (the picker shows its loading state, never a partial list); a failed read offers the two
 * dedicated runtimes next to the error.
 */
export function useRuntimeOptions(api: ApiClient, onFailure: (error: ApiError) => void) {
  const [options, setOptions] = useState<RuntimeOption[]>(NO_OPTIONS);
  const listed = useRef(false);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  const failure = useRef(onFailure); failure.current = onFailure;
  const request = useRef(0);
  const load = useCallback(async (refresh = false) => {
    const current = ++request.current;
    setLoading(true); setError('');
    // A fallback shown after a failed first read is not kept as a partial list while reading again.
    if (!listed.current) setOptions(NO_OPTIONS);
    try { const value = await api.agentRuntimes(refresh ? { refresh: true } : undefined); if (current === request.current) { setOptions(value.items); listed.current = true; } }
    catch (error) { if (current === request.current) { const next = asApiError(error); setError(errorDetail(error) || next.message); if (!listed.current) setOptions(NATIVE_FALLBACK); failure.current(next); } }
    finally { if (current === request.current) setLoading(false); }
  }, [api]);
  useEffect(() => { void load(false); return () => { request.current++; }; }, [load]);
  const reload = useCallback(() => load(true), [load]);
  return { options, error, loading, reload };
}

export function launchChip(option: RuntimeOption): { label: string; tone: ChipTone } {
  if (option.launch.state === 'dedicated') return { label: '专用适配器', tone: 'green' };
  if (option.launch.state === 'blocked') return { label: '不可启动', tone: 'muted' };
  return option.launch.verified ? { label: '可启动', tone: 'teal' } : { label: '实验性 · 未实测', tone: 'amber' };
}

/** Whether this runtime can be chosen for the given role at all (installation is checked later). */
export function selectable(option: RuntimeOption, role?: 'coordinator') {
  return option.launch.state !== 'blocked' && (role !== 'coordinator' || option.roles.includes('coordinator'));
}

/** Entries that cannot be launched, grouped by their reason, so a disabled option is never left unexplained. */
export function blockedGroups(options: RuntimeOption[]): [string, string[]][] {
  const groups = new Map<string, string[]>();
  for (const option of options) if (option.launch.state === 'blocked') groups.set(option.launch.reason, [...groups.get(option.launch.reason) ?? [], option.display_name]);
  return [...groups];
}

function isExperimental(option: RuntimeOption): boolean {
  return (option.integration_status !== 'integrated' && option.integration_status !== 'verified')
    || (option.launch.state === 'launchable' && !option.launch.verified);
}

function unreadyStatus(option: RuntimeOption, role: 'coordinator' | undefined, login: LoginStatus | undefined): { label: string; action: 'login' | 'install' | null; rank: number } {
  if (option.detection.status === 'found' && selectable(option, role) && login?.state === 'logged_out') {
    return { label: '需登录', action: 'login', rank: 0 };
  }
  if (option.launch.state === 'blocked') {
    return { label: '暂不可用', action: null, rank: 4 };
  }
  if (role === 'coordinator' && !option.roles.includes('coordinator')) {
    return { label: '仅执行者', action: null, rank: 3 };
  }
  if (option.detection.status === 'missing') {
    return { label: '未安装', action: 'install', rank: 1 };
  }
  return { label: option.detection.code ? '入口不可用' : '待核对', action: 'install', rank: 2 };
}

/** Clean 2-group scannable Agent runtime picker with on-demand compatibility and version evidence. */
export default function RuntimePicker({ options, value, onChange, disabled = false, role, label = 'Agent', error, loading, onReload, api, connected = true, onLogin, onOpenDirectory }: {
  options: RuntimeOption[]; value: string; onChange: (runtime: string) => void; disabled?: boolean; role?: 'coordinator';
  label?: string; error?: string; loading?: boolean; onReload?: () => void; api?: ApiClient; connected?: boolean;
  onLogin?: (runtime: string) => void; onOpenDirectory?: () => void;
}) {
  const container = useRef<HTMLDivElement>(null);
  const [installTargetId, setInstallTargetId] = useState<string | null>(null);
  const installTarget = useMemo(
    () => (installTargetId ? options.find(option => option.runtime === installTargetId) ?? null : null),
    [options, installTargetId],
  );
  useEffect(() => {
    if (installTargetId && !loading && !installTarget) setInstallTargetId(null);
  }, [installTargetId, loading, installTarget]);
  const [loginTarget, setLoginTarget] = useState<RuntimeOption | null>(null);
  const [logins, setLogins] = useState<Record<string, LoginStatus>>({});
  const foundKey = useMemo(
    () => options.filter(option => option.detection.status === 'found' && selectable(option, role)).map(option => option.runtime).sort().join(','),
    [options, role],
  );
  useEffect(() => {
    if (!api || !connected || !foundKey) return;
    let live = true;
    const runtimes = foundKey.split(',').filter(Boolean);
    api.agentRuntimeLogin({ runtimes }).then(result => {
      if (!live) return;
      setLogins(Object.fromEntries(result.items.map(item => [item.runtime, item.login])));
    }).catch(() => { /* Read-only login check is best-effort and never blocks selection. */ });
    return () => { live = false; };
  }, [api, connected, foundKey]);

  const selected = options.find(option => option.runtime === value);
  const ready = useMemo(
    () => options.filter(option => option.detection.status === 'found' && selectable(option, role) && logins[option.runtime]?.state !== 'logged_out'),
    [options, role, logins],
  );
  const notReady = useMemo(() => {
    const readyIds = new Set(ready.map(option => option.runtime));
    return options
      .filter(option => !readyIds.has(option.runtime))
      .map(option => ({ option, meta: unreadyStatus(option, role, logins[option.runtime]) }))
      .sort((left, right) => left.meta.rank - right.meta.rank);
  }, [options, ready, role, logins]);

  // Before the catalog is listed there is nothing to choose from: no partial list, no preselected runtime.
  const pending = !!loading && options.length === 0;
  function handleLoginAction(option: RuntimeOption) {
    if (onLogin) { onLogin(option.runtime); return; }
    if (api) setLoginTarget(option);
    else if (selectable(option, role)) onChange(option.runtime);
  }
  function handleInstallAction(option: RuntimeOption) {
    if (api) setInstallTargetId(option.runtime);
    else if (selectable(option, role)) onChange(option.runtime);
  }

  return <div className="runtime-picker" ref={container}>
    <div className="runtime-facts-line runtime-detection-actions">
      <strong className="text-sm font-medium text-foreground">{label} · 本机已就绪{!pending && ` (${ready.length})`}</strong>
      {onReload && <TextButton onClick={onReload} disabled={disabled || !connected || loading}><RefreshCw size={14} className={loading ? 'spin' : undefined} aria-hidden/>重新检测</TextButton>}
    </div>

    {pending && <p className="choice-help" role="status">正在读取 Agent 目录与检测结果…</p>}
    {error && <Notice tone="error" role="alert" compact detail={error}>读取 Agent 目录失败，请重试。{onReload && <> <TextButton onClick={onReload} disabled={loading}>重新读取</TextButton></>}</Notice>}

    {!pending && ready.length > 0 && <div className="runtime-quick-choices" role="radiogroup" aria-label="本机已就绪">
      {ready.map(option => {
        const chosen = option.runtime === value;
        const experimental = isExperimental(option);
        return <button
          key={option.runtime}
          type="button"
          role="radio"
          aria-checked={chosen}
          className={`chat-choice-row runtime-quick-choice${chosen ? ' selected' : ''}`}
          disabled={disabled}
          onClick={() => onChange(option.runtime)}
        >
          <AgentAvatar runtime={option.runtime}/>
          <span className="chat-choice-description">
            <span className="flex items-center gap-1.5 min-w-0 flex-wrap">
              <strong className="truncate">{option.display_name}</strong>
              <span className="agent-readiness-pill" data-tone="ready">已就绪</span>
              {experimental && (
                <span className="agent-readiness-pill" data-tone="experimental">实验性</span>
              )}
            </span>
            <small>{option.detection.version ? `v${option.detection.version} · 沿用本机配置` : '沿用本机配置'}</small>
          </span>
          {chosen && <Check size={16} className="chat-choice-check" aria-hidden/>}
        </button>;
      })}
    </div>}

    {!pending && !error && ready.length === 0 && (
      <p className="choice-help">未检测到已就绪的 Agent。</p>
    )}

    {!pending && notReady.length > 0 && (
      <details className="runtime-details runtime-unavailable" open={ready.length === 0 ? true : undefined}>
        <summary>
          <span>未就绪 / 未安装 ({notReady.length})</span>
          <ChevronDown size={16} aria-hidden/>
        </summary>
        <div className="grid gap-1.5 pt-2" role="list" aria-label="未就绪或未安装的 Agent">
          {notReady.map(({ option, meta }) => {
            const canPick = selectable(option, role);
            const chosen = option.runtime === value;
            return <div key={option.runtime} role="listitem" className={`flex items-center gap-2.5 rounded-md border px-2.5 py-2 ${chosen ? 'border-ring bg-muted' : 'border-border/50 bg-background'}`}>
              <button
                type="button"
                className="flex flex-1 items-center gap-2.5 min-w-0 bg-transparent border-0 p-0 text-left cursor-pointer disabled:cursor-default"
                disabled={disabled || !canPick}
                onClick={() => { if (canPick) onChange(option.runtime); }}
              >
                <AgentAvatar runtime={option.runtime}/>
                <span className="flex flex-col min-w-0">
                  <strong className="text-sm font-medium text-foreground truncate">{option.display_name}</strong>
                  <small className="text-xs text-muted-foreground truncate">{meta.label}</small>
                </span>
              </button>
              {meta.action === 'login' && (
                <Button size="sm" variant="quiet" disabled={disabled || !connected} onClick={() => handleLoginAction(option)}>去登录</Button>
              )}
              {meta.action === 'install' && (
                <Button size="sm" variant="quiet" disabled={disabled || !connected} onClick={() => handleInstallAction(option)}>安装命令</Button>
              )}
            </div>;
          })}
          {onOpenDirectory && (
            <div className="pt-1">
              <TextButton disabled={disabled} onClick={onOpenDirectory}>前往 Agent 目录手动指定路径</TextButton>
            </div>
          )}
        </div>
      </details>
    )}

    {selected && (loading && !error && selected.capabilities.length === 0
      ? <p className="choice-help" role="status">正在读取 Agent 详情…</p>
      : <RuntimeFacts option={selected} onReload={onReload} loading={loading} disabled={disabled || !connected} onInstall={api ? () => setInstallTargetId(selected.runtime) : undefined}/>)}

    {installTarget && api && (
      <AgentInstallDialog
        key={installTarget.runtime}
        api={api}
        runtime={installTarget.runtime}
        name={installTarget.display_name}
        connected={connected}
        found={installTarget.detection.status === 'found'}
        blocked={installTarget.launch.state === 'blocked'}
        checking={loading}
        detectionError={error ? '读取 Agent 目录失败，请重试。' : undefined}
        reason={installTarget.launch.state === 'blocked' ? installTarget.launch.reason : installTarget.detection.reason}
        onRecheck={onReload}
        onClose={() => setInstallTargetId(null)}
      />
    )}

    {loginTarget && api && (
      <Modal title={`${loginTarget.display_name} · 原生登录`} onClose={() => { setLoginTarget(null); onReload?.(); }}>
        <div className="modal-body">
          <NativeLoginTerminal api={api} runtime={loginTarget.runtime} connected={connected}/>
        </div>
      </Modal>
    )}
  </div>;
}

export function RuntimeFacts({ option, onReload, loading = false, disabled = false, onInstall }: { option: RuntimeOption; onReload?: () => void; loading?: boolean; disabled?: boolean; onInstall?: () => void }) {
  const chip = launchChip(option);
  const modes = [option.modes.automatic && '自动模式', option.modes.fine && '精细模式', option.modes.summary_only && '纯总结'].filter(Boolean) as string[];
  const unknownVersion = option.detection.status === 'found' && !option.detection.version;
  const setupNeeded = option.detection.status !== 'found' && !!onInstall;
  return <section className="runtime-facts runtime-facts-compact" aria-label={`${option.display_name} 的能力与检测结果`}>
    {option.detection.status !== 'found' && <p className="runtime-facts-line">{option.detection.reason ?? '未检测到可执行文件。'}</p>}
    {option.launch.state === 'blocked' && <p className="runtime-facts-line">{option.launch.reason}</p>}
    {setupNeeded && <p className="runtime-facts-line"><TextButton onClick={onInstall} disabled={disabled}>安装命令</TextButton>{onReload && <TextButton onClick={onReload} disabled={disabled || loading}><RefreshCw size={14} aria-hidden/>重新检测</TextButton>}</p>}
    <details className="runtime-details" key={option.runtime}>
      <summary>
        <span className="runtime-details-link">兼容性与版本</span>
        <ChevronDown size={16} aria-hidden/>
      </summary>
      <div className="runtime-details-body">
        <div className="runtime-detection-summary">
          <StatusChip tone={chip.tone}>{chip.label}</StatusChip>
          {option.custom && <Tag>自定义条目</Tag>}
          {onReload && !setupNeeded && <TextButton onClick={onReload} disabled={disabled || loading}><RefreshCw size={14} aria-hidden/>重新检测</TextButton>}
        </div>
        <AgentVersionEvidence
          installed={option.detection.status === 'found' ? [{ version: option.detection.version, source: option.detection.version_source ?? undefined, note: option.detection.count > 1 ? option.detection.version ? '首个发现入口' : '首个入口版本未读取' : undefined }] : []}
          installedEmpty={option.detection.status === 'missing' ? '未检测到可执行文件' : '入口待确认'}
          testedVersions={option.capabilities.length ? option.capabilities.flatMap(capability => capability.versions) : undefined}
        />
        {option.notices.map(notice => <p key={notice.code} className="choice-help">{notice.message}</p>)}
        {option.launch.state !== 'dedicated' && option.launch.state !== 'blocked' && <p className="runtime-facts-line">{option.launch.reason}</p>}
        <dl className="runtime-facts-grid">
          <div><dt>控制模式</dt><dd>{modes.length ? modes.join('、') : '无'}</dd></div>
          {option.automatic_approval && option.automatic_approval.state !== 'unavailable' && <div><dt>自动模式审批</dt><dd>{option.automatic_approval.label}</dd></div>}
          <div><dt>可担任</dt><dd>{option.roles.length === 0 ? '暂不可用' : option.roles.includes('coordinator') ? '主控或执行者' : '仅执行者（无 Lab 工具注入）'}</dd></div>
          <div><dt>会话恢复</dt><dd>{option.exact_resume ? '精确恢复已登记会话' : '不能精确恢复：中断或重启需你确认新建会话'}</dd></div>
        </dl>
        {option.modes.reason && option.launch.state !== 'blocked' && <p className="choice-help">{option.modes.reason}</p>}
        {option.capabilities.length > 0 && <ul className="runtime-capabilities" aria-label="目录记录的能力">{option.capabilities.map(capability => {
          const note = !capability.verified ? '' : capability.version_verified === false ? ' · 未在此版本验证' : capability.status !== 'unknown' && unknownVersion ? ' · 版本未探测' : '';
          const versions = capability.versions.length ? `实测证据版本：${capability.versions.join('、')}` : '暂无真实运行验证记录';
          return <li key={capability.key} className={capabilityClass(capability)} title={versions}><span>{capability.label}</span><small>{capabilityLabel(capability)}{note}</small></li>;
        })}</ul>}
      </div>
    </details>
  </section>;
}
