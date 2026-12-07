import { useEffect, useRef, useState, type ReactNode } from 'react';
import { FileCode2, RefreshCw } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError } from '../api';
import { Button, IconButton, ModalFooter, Notice, StatusChip, errorDetail } from '../ui';
import CommandNotice from './CommandNotice';
import AgentVersionEvidence from './AgentVersionEvidence';
import { displayPath } from './labels';
import { useCommand, useLatest } from './useCommand';
import type { AgentInstance, CatalogLaunchView } from './types';
import AgentInstallDialog from '../settings/AgentInstallDialog';
import NativeLoginTerminal from '../settings/NativeLoginTerminal';
import { AMP_MODE_HINT, modelDefault, modelTerm } from './runtimeModel';
import { ContextSurface } from '../ui/ContextSurface';

type Entry = CatalogLaunchView['executables'][number];
/** An argument with a space is quoted so the preview stays unambiguous. */
function shown(arg: string) { return /\s/.test(arg) ? `"${arg}"` : arg; }
/**
 * How `{exe}` (Node plus the package entry for npm installs), `{session_id}` (the Lab-generated UUID), the per-launch
 * Pi extension, DSH private configuration and `{model}` appear in the recipe preview. Nothing here is executed by the page.
 */
function recipe(view: CatalogLaunchView, entry: Entry | undefined) {
  const program = entry ? [entry.node_executable, entry.executable].filter((item): item is string => !!item).map(item => shown(displayPath(item))) : ['可执行文件'];
  // Automatic mode's bypass arguments sit after `args_at` command elements (counting the program), by default after all.
  const bypass = view.auto_bypass?.args ?? [];
  const at = Math.min(Math.max(view.auto_bypass?.args_at ?? view.command.length, 1), Math.max(view.command.length, 1));
  const command = [...view.command.slice(0, at), ...bypass, ...view.command.slice(at)];
  const args = command.slice(1).map(arg => arg === '{session_id}' ? '<原生会话 UUID>' : arg);
  const extension = view.lab_tools === 'pi_extension' ? ['-e', '<Lab 私有扩展>'] : [];
  const model = view.model ? view.model_args.map(arg => arg.replace('{model}', view.model!)) : [];
  const privateConfig = view.auto_bypass?.adapter === 'dsh_permission' ? ['--patch', '<Lab 私有配置>'] : [];
  return [...program, ...args, ...extension, ...model.map(shown), ...privateConfig].join(' ');
}

const LAB_TOOLS: Record<string, string> = {
  acp_session_mcp: '通过 ACP 会话注入 prismlab 桥',
  pi_extension: '每次启动新建私有 Pi 扩展注册 prismlab 桥，关闭后删除',
  shell_cli: 'Agent 在 shell 中运行 Lab 命令行客户端（实验性）；本次令牌在进程环境中，其运行的命令会继承',
};
const RESUME: Record<string, string> = {
  acp_load: 'session/load 精确恢复已登记会话',
  acp_resume: '恢复同一登记会话，不回放历史消息',
  session_id_arg: '同一 --session-id 精确恢复，并核对登记的会话记录',
};

/**
 * Executable confirmation of a catalog (ACP or pi-rpc) instance: the user picks one discovered entry and confirms it
 * with the recipe shown. This is the launch authorization the factory's policy checks; it starts nothing by itself.
 */
export default function CatalogLaunchDialog({ api, projectId, instance, connected, onClose, onSaved, onFailure, onRefresh, setupProgress, embedded = false, active = true }: {
  api: ApiClient; projectId: string; instance: AgentInstance; connected: boolean; onClose: () => void;
  onSaved: (instance: AgentInstance) => void; onFailure: (error: ApiError) => void; onRefresh: () => Promise<void>;
  setupProgress?: ReactNode; embedded?: boolean; active?: boolean;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure);
  const [view, setView] = useState<CatalogLaunchView | null>(null); const [loading, setLoading] = useState(false); const [error, setError] = useState('');
  const viewKey = JSON.stringify([projectId, api.conversationId, instance.instance_id, instance.version]);
  const [viewOwner, setViewOwner] = useState<{ api: ApiClient; key: string; revision: number } | null>(null); const readSequence = useRef(0);
  const [chosen, setChosen] = useState<string | null>(null);
  const [install, setInstall] = useState(false); const body = useRef<HTMLDivElement>(null);
  async function read() {
    const request = ++readSequence.current; const requestApi = apiRef.current; const requestKey = viewKey;
    setLoading(true); setError('');
    try {
      const next = await requestApi.instanceLaunch(projectId, instance.instance_id);
      if (request !== readSequence.current) return;
      setView(next); setViewOwner({ api: requestApi, key: requestKey, revision: request });
      setChosen(current => next.executables.some(item => item.executable === current) ? current : (next.executables.find(item => item.authorized) ?? next.executables[0])?.executable ?? null);
    } catch (failure) { if (request === readSequence.current) { const next = asApiError(failure); setError(errorDetail(failure)); onFailure(next); } }
    finally { if (request === readSequence.current) setLoading(false); }
  }
  useEffect(() => { if (active && connected) void read(); return () => { readSequence.current += 1; }; }, [api, projectId, instance.instance_id, instance.version, active, connected]);
  const blocked = view?.launch.state === 'blocked';
  const modelInSession = view?.model_selection === 'session_config';
  const sameView = viewOwner?.api === api && viewOwner.key === viewKey;
  const chosenEntry = view?.executables.find(item => item.executable === chosen);
  const current = sameView && !!view?.authorization?.current && view.executables.some(item => item.authorized && item.executable === chosen);
  function save() {
    if (!view || !sameView || loading || error || !chosen || blocked || !connected || command.locked || command.conflict || current) return;
    command.execute(() => apiRef.current.saveInstanceLaunch(projectId, instance.instance_id, { command_id: newId('command'), expected_version: instance.version, executable: chosen }), onSaved);
  }
  return <ContextSurface embedded={embedded} active={active} title={`${instance.label} · 启动确认`} subtitle={setupProgress} onClose={onClose} closeDisabled={command.locked} wide
    actions={<IconButton size="xs" label="重新检测" title="重新检测可执行文件" icon={<RefreshCw size={14}/>} busy={loading} onClick={() => void read()} disabled={!connected || loading || command.locked}/>}><div ref={body} className="modal-body catalog-launch-body">
    {loading && !view && <p className="choice-help" role="status">正在读取发现结果…</p>}
    {error && <Notice tone="error" role="alert" detail={error}>发现结果读取失败，请重试。</Notice>}
    {view && <>
      <div className="catalog-launch-state"><strong>{view.display_name}</strong>{view.custom && <StatusChip tone="neutral">自定义条目</StatusChip>}
        <StatusChip tone={blocked ? 'muted' : !view.executables.length || !view.launch.verified ? 'amber' : 'teal'}>{blocked ? '不可启动' : !view.executables.length ? '未找到启动程序' : view.launch.verified ? '已就绪' : '实验性'}</StatusChip></div>
      {blocked && <p className="choice-help">{view.launch.reason}</p>}
      {!blocked && <>
        <h3>本机程序</h3>
        {view.executables.length ? <fieldset className="catalog-executables" disabled={command.locked || loading || !sameView}>{view.executables.map(item => <label key={item.executable}>
          <input type="radio" name="catalog-executable" value={item.executable} checked={chosen === item.executable} onChange={() => { setChosen(item.executable); command.clear(); }}/>
          <FileCode2 size={16} aria-hidden/><span><code>{displayPath(item.executable)}</code>
            <small>{[item.package_version ? `v${item.package_version}` : '版本未探测', item.authorized && '已确认'].filter(Boolean).join(' · ')}</small></span>
        </label>)}</fieldset>
          : <Notice tone="warning" title="未找到可启动的程序">{view.detection?.reason ?? '请先安装此 Agent 后重新检测。'}</Notice>}
        {!view.executables.length && <div className="button-row"><Button size="sm" onClick={() => setInstall(true)} disabled={!connected || command.locked}>查看安装指引</Button></div>}
        {view.authorization && !view.authorization.current && <Notice tone="warning">原确认记录已失效，需要重新确认后启动。</Notice>}
        <dl className="catalog-launch-summary"><div><dt>实例{modelTerm(view.runtime)}</dt><dd>{view.model ?? modelDefault(view.runtime, instance.configured_model)}</dd></div></dl>
        {view.capabilities.automatic ? <p className="catalog-launch-mode">自动模式：授权范围内自主执行，可随时暂停或停止。</p> : <Notice tone="warning">{view.capabilities.reason || '此 Agent 当前没有可用的控制模式。'}</Notice>}
        {view.model && !view.model_args.length && !modelInSession && <Notice tone="warning">当前接入尚不能下发实例模型，请返回清空覆盖值以沿用本机配置。</Notice>}
        <details className="catalog-launch-details"><summary>技术详情</summary><div>
          {sameView && !loading && !error && <AgentVersionEvidence installed={chosenEntry ? [{ version: chosenEntry.package_version, source: 'package_metadata' }] : []}
            installedEmpty={view.executables.length ? '先选择可执行文件' : '未检测到可执行文件'} testedVersions={view.tested_versions}/>}
          {chosenEntry && (chosenEntry.node_executable || displayPath(chosenEntry.discovered_path) !== displayPath(chosenEntry.executable)) && (
            <p className="choice-help">{[chosenEntry.node_executable && `Node：${displayPath(chosenEntry.node_executable)}`, displayPath(chosenEntry.discovered_path) !== displayPath(chosenEntry.executable) && `解析自：${displayPath(chosenEntry.discovered_path)}`].filter(Boolean).join(' · ')}</p>
          )}
          <p className="choice-help">{view.launch.reason}</p>
          {view.runtime === 'amp' && <p className="choice-help">{AMP_MODE_HINT}</p>}
          {view.model && modelInSession && <p className="choice-help">启动时在原生会话中确认此{modelTerm(view.runtime)}后再处理消息。</p>}
          <h3>启动参数</h3><pre className="catalog-recipe">{recipe(view, chosenEntry)}</pre>
          {view.auto_bypass?.adapter === 'amp_session' && <p className="choice-help">启动前确认本机执行和自动权限；只新建原生会话，不续用最近线程。需先安装并登录 Amp CLI。</p>}
          {!!view.auto_bypass?.env.length && <><p className="choice-help">自动模式为本次 Agent 进程应用以下环境变量，不改写配置文件。{view.auto_bypass.env.some(item => item.name === 'OPENCODE_CONFIG_CONTENT') && 'OpenCode 仅覆盖权限字段，保留已有模型、提供方和工具配置。'}</p>
            <pre className="catalog-recipe">{view.auto_bypass.env.map(item => `${item.name}=${item.value}`).join('\n')}</pre></>}
          <dl className="runtime-facts-grid">
            <div><dt>Lab 工具</dt><dd>{view.lab_tools && view.lab_tools !== 'none' ? LAB_TOOLS[view.lab_tools] ?? view.lab_tools : '不注入（只能担任执行者）'}</dd></div>
            <div><dt>会话恢复</dt><dd>{view.exact_resume ? (view.resume && RESUME[view.resume]) || '精确恢复已登记会话' : '不能精确恢复；中断或重启需你确认新建会话'}</dd></div>
            <div><dt>控制模式</dt><dd>{view.capabilities.automatic ? view.automatic_approval?.state === 'native_bypass' ? '仅自动模式 · 原生免审批' : view.automatic_approval?.label ?? '仅自动模式' : '不可启动'}</dd></div>
          </dl>
          {view.capabilities.automatic && view.capabilities.reason && <p className="choice-help">{view.capabilities.reason}</p>}
          <ul className="profile-notes">{view.notes.map(note => <li key={note}>{note}</li>)}</ul>
        </div></details>
      </>}
      {!view.custom && <section className="native-login-card" aria-label="此实例的原生登录" hidden={!current || loading || !!error} inert={!current || loading || !!error}><h3>原生登录</h3><NativeLoginTerminal api={api} runtime={instance.runtime} projectId={projectId} instanceId={instance.instance_id} connected={connected && active && current} disabled={command.locked || !!command.conflict || loading || !!error || !current} revision={JSON.stringify([instance.version, viewOwner?.revision])}/></section>}
      {!current && !loading && !error && !view.custom && view.executables.length > 0 && <p className="choice-help">确认启动程序后可在此打开登录终端。</p>}
    </>}
    <CommandNotice command={command} connected={connected} onReview={async () => { await Promise.all([read(), onRefresh()]); }}/>
  </div><ModalFooter>
    <Button onClick={onClose} disabled={command.locked}>返回</Button>
    <Button variant="primary" onClick={save} busy={command.busy} disabled={!connected || !view || !sameView || loading || !!error || blocked || !chosen || command.locked || command.conflict || current}>{current ? '已确认启动程序' : '确认启动程序'}</Button>
  </ModalFooter>{active && install && view && <AgentInstallDialog key={view.runtime} api={api} runtime={view.runtime} name={view.display_name} connected={connected} found={view.executables.length > 0} blocked={blocked} checking={loading} detectionError={error} reason={blocked ? view.launch.reason : view.detection?.reason} onRecheck={() => void read()} onClose={() => { setInstall(false); if (view.executables.length) queueMicrotask(() => body.current?.querySelector<HTMLInputElement>('input:checked')?.focus()); }}/>}</ContextSurface>;
}
