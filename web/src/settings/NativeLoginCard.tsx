import { useEffect, useState } from 'react';
import { ChevronDown, ExternalLink, KeyRound, RefreshCw } from 'lucide-react';
import { asApiError, type ApiClient } from '../api';
import { Button, IconButton } from '../ui';
import MessageActions from '../chat/MessageActions';
import { LOGIN_METHOD, loginCommand, loginHint } from '../chat/transcript/presentation';
import { safeExternalUrl } from '../chat/ChatMessage';
import type { LoginStatus, NativeRuntimeLogin } from '../chat/types';
import type { AgentEntry, CatalogPlatform } from './types';
import NativeLoginTerminal from './NativeLoginTerminal';
import { ErrorNotice } from './ErrorNotice';

const LABELS: Record<LoginStatus['state'], string> = { logged_in: '已登录', logged_out: '未登录', unknown: '待确认', not_offered: '不提供' };

function platformGuides(guides: NonNullable<AgentEntry['login_guides']>, platform: CatalogPlatform) {
  const result = new Map<string, (typeof guides)[number]>();
  const shells = platform === 'windows' ? ['powershell', 'cmd', 'posix_sh', 'sh'] : ['posix_sh', 'sh', 'bash', 'zsh', 'powershell', 'cmd'];
  const rank = (guide: (typeof guides)[number]) => (guide.platform === platform ? 0 : 10) + (shells.includes(guide.shell) ? shells.indexOf(guide.shell) : shells.length);
  for (const guide of guides) {
    if (guide.platform !== platform && guide.platform !== 'any') continue;
    const key = JSON.stringify([guide.command, guide.instruction, guide.source_url, guide.status, guide.checked_at]);
    const previous = result.get(key); if (!previous || rank(guide) < rank(previous)) result.set(key, guide);
  }
  return [...result.values()];
}

/** Native login facts are separate from executable discovery, model capability and a paid readiness turn. */
export default function NativeLoginCard({ api, runtime, projectId, connected, onInstall, guides = [] }: { api: ApiClient; runtime: string; projectId?: string; connected: boolean; onInstall: () => void; guides?: AgentEntry['login_guides'] }) {
  const key = JSON.stringify([runtime, projectId]);
  const [value, setValue] = useState<{ key: string; item: NativeRuntimeLogin } | null>(null);
  const [platform, setPlatform] = useState<CatalogPlatform>(() => /Win/i.test(navigator.platform) ? 'windows' : /Mac/i.test(navigator.platform) ? 'macos' : 'linux');
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [revision, setRevision] = useState(0);
  useEffect(() => {
    if (!connected) return;
    let current = true; setLoading(true); setError('');
    api.agentRuntimeLogin({ runtimes: [runtime], ...(projectId ? { project_id: projectId } : {}) }).then(result => {
      const found = result.items.find(item => item.runtime === runtime);
      if (current) { if (found) setValue({ key, item: found }); else setError('服务没有返回这个 Agent 的登录状态。'); }
    }).catch(failed => { if (current) setError(asApiError(failed).message); }).finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [api, runtime, projectId, key, connected, revision]);
  const item = value?.key === key ? value.item : null;
  const login = item?.login;
  const command = loginCommand(runtime);
  const shownGuides = platformGuides(guides, platform);
  const methods = item?.auth_method_details ?? [];
  return <section className="native-login-card" aria-label="原生登录"><header className="native-login-header"><KeyRound size={14} aria-hidden/><h3>原生登录</h3><div className={`native-login-state${login?.state === 'logged_out' ? ' logged-out' : ''}`} data-state={login?.state ?? 'pending'} role="status">{loading && !login ? '正在读取登录状态…' : login ? <><span className="native-login-state-badge">{LABELS[login.state]}</span>{login.method && <span className="native-login-state-method"> · {LOGIN_METHOD[login.method]}</span>}</> : !connected ? '连接恢复后可读取登录状态。' : '尚未取得登录状态'}</div><IconButton size="sm" label="刷新原生登录" icon={<RefreshCw size={16}/>} disabled={!connected || loading} busy={loading} onClick={() => setRevision(value => value + 1)}/></header>
    {error && <ErrorNotice compact summary="没有读取到登录状态，请刷新重试。" detail={error}/>}
    {login?.state === 'logged_out' && !shownGuides.length && <><p>{loginHint(runtime)}</p><div className="native-login-command"><code>{command}</code><MessageActions text={command} label="复制登录命令"/></div></>}
    {login?.state === 'unknown' && <p>登录状态不明确，请在 Agent 自身配置中确认。</p>}
    {login?.state === 'not_offered' && <p>登录与密钥继续在 Agent 自身配置中管理。</p>}
    <NativeLoginTerminal api={api} runtime={runtime} projectId={projectId} connected={connected} revision={revision}/>
    {(methods.length > 0 || !!item?.auth_methods?.length) && <details className="native-login-methods"><summary><span>登录方式</span><ChevronDown size={14} aria-hidden/></summary>{methods.length ? methods.map(method => <section key={method.id}><h4>{method.name}</h4>{method.description && <p>{method.description}</p>}{method.kind === 'agent' && <p>在 Agent 自身界面中登录。</p>}{method.terminal_args.length > 0 && <div className="native-login-command"><span>原生终端参数</span><code>{JSON.stringify(method.terminal_args)}</code><MessageActions text={JSON.stringify(method.terminal_args)} label={`复制 ${method.name} 的原生终端参数`}/></div>}{method.env_vars.length > 0 && <ul className="native-login-env">{method.env_vars.map(variable => <li key={variable.name}><code>{variable.name}</code>{variable.label && <span>{variable.label}</span>}<small>{variable.secret ? '私密值' : '配置值'} · {variable.optional ? '可选' : '必填'}</small></li>)}</ul>}{method.credential_link && safeExternalUrl(method.credential_link) && <a href={safeExternalUrl(method.credential_link)} target="_blank" rel="noopener noreferrer">原生凭据说明<ExternalLink size={12}/></a>}</section>) : <p>{item?.auth_methods?.join('、')}</p>}{item?.supports_logout && <p>可在 Agent 原生界面退出登录。</p>}</details>}
    {guides.length > 0 && <details className="native-login-guides" open={login?.state === 'logged_out'}><summary><span>登录指引</span><ChevronDown size={14} aria-hidden/></summary><label>系统<select className="select" value={platform} onChange={event => setPlatform(event.target.value as CatalogPlatform)}><option value="windows">Windows</option><option value="macos">macOS</option><option value="linux">Linux</option></select></label>{shownGuides.map((guide, index) => <section key={`${guide.platform}:${guide.shell}:${index}`}><p>{guide.instruction}</p>{guide.command && <div className="native-login-command"><span>{guide.shell === 'powershell' ? 'PowerShell' : guide.shell === 'cmd' ? 'CMD' : 'Shell'}</span><code>{guide.command}</code><MessageActions text={guide.command} label="复制登录命令"/></div>}<div className="native-login-guide-source"><small>{guide.status === 'verified' ? `已核对 ${guide.checked_at}` : '指引待核对'}</small>{safeExternalUrl(guide.source_url) && <a href={safeExternalUrl(guide.source_url)} target="_blank" rel="noopener noreferrer">来源<ExternalLink size={12}/></a>}</div></section>)}{!shownGuides.length && <p>此系统暂无登录指引。</p>}</details>}
    <div className="native-login-footer"><Button size="sm" variant="quiet" onClick={onInstall}>接入与安装</Button></div>
  </section>;
}
