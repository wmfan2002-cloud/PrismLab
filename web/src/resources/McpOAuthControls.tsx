import { useEffect, useRef, useState } from 'react';
import { ApiClient, asApiError, newId } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import { Button, Field, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useLabWork } from '../labActivity';
import { readResourceSnapshot } from './resourceReads';
import type { OAuthPreview, OAuthStart, OAuthStatus, ResourceView } from './types';

// Sentences written here are shown as they are; any other text in the error states is a raw failure for 详情.
const RECORD_MISMATCH = '授权记录不属于当前服务，请重新读取。';
const PREVIEW_MISMATCH = '登录摘要不属于当前服务，请重新读取。';
const PORT_INVALID = '回调端口需在1–65535之间，或留空自动选择。';
const START_MISMATCH = '返回记录与此授权请求不一致，请核对原请求。';
const LOGOUT_MISMATCH = '注销回执对象不一致，请核对授权状态。';
const LOCAL_ERRORS = new Set([RECORD_MISMATCH, PREVIEW_MISMATCH, PORT_INVALID, START_MISMATCH, LOGOUT_MISMATCH]);

const STATE_LABEL: Record<string, string> = {
  not_authorized: '尚未网页登录', not_completed: '上次登录未完成', waiting: '等待浏览器授权', authorized: '授权已保存',
  expired: '授权已到期', failed: '授权未完成', definition_changed: '服务地址已变化', fixed_header: '当前使用固定请求头认证',
  disabled: '已保存授权当前不用于此配置', needs_cleanup: '授权清理尚未完成',
};
function link(value: string | null) {
  if (!value) return undefined;
  try { const url = new URL(value); return ['http:', 'https:'].includes(url.protocol) && !url.username && !url.password ? value : undefined; } catch { return undefined; }
}

/** User initiates each service. Polling reads only Lab's local status and
 * never opens a browser, registers a client or refreshes a token. */
export default function McpOAuthControls({ api, resource, connected, onPendingChange }: { api: ApiClient; resource: ResourceView; connected: boolean; onPendingChange?: (pending: boolean) => void }) {
  const [status, setStatus] = useState<OAuthStatus | null>(null); const [preview, setPreview] = useState<OAuthPreview | null>(null);
  const [scopes, setScopes] = useState<string[]>([]); const [extraScopes, setExtraScopes] = useState('');
  const [clientId, setClientId] = useState(''); const [port, setPort] = useState('');
  const [busy, setBusy] = useState(false); const [error, setError] = useState(''); const [readError, setReadError] = useState(''); const [note, setNote] = useState('');
  const [uncertain, setUncertain] = useState(false); const [confirmLogout, setConfirmLogout] = useState(false);
  const pending = useRef<OAuthStart | null>(null); const pendingLogout = useRef<string | null>(null);
  const mounted = useRef(true); const flight = useRef(false); const id = resource.resource_id;
  const latest = useRef({ api, id, connected }); latest.current = { api, id, connected };
  const httpMcp = resource.definition.kind === 'mcp' && resource.definition.transport === 'http';
  const fixedHeader = resource.definition.kind === 'mcp' && Object.keys(resource.definition.headers).some(name => name.toLowerCase() === 'authorization');
  useLabWork('MCP授权请求正在处理', 'pending', busy && (pending.current !== null || pendingLogout.current !== null));
  useLabWork('MCP授权请求结果尚未确认', 'uncertain', uncertain);
  useEffect(() => { onPendingChange?.(busy || uncertain); return () => onPendingChange?.(false); }, [busy, uncertain, onPendingChange]);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  async function readStatus(showBusy = true) {
    if (flight.current || !latest.current.connected) return;
    const origin = latest.current; flight.current = true; if (showBusy) setBusy(true);
    const current = () => mounted.current && latest.current.api === origin.api && latest.current.id === origin.id && latest.current.connected;
    try {
      const value = await readResourceSnapshot(() => origin.api.resourceExtensions().oauthStatus(origin.id), () => !current());
      if (!current()) return;
      if (value.resource_id !== origin.id) { setReadError(RECORD_MISMATCH); return; }
      setStatus(value); setReadError('');
      if (pending.current && value.command_id === pending.current.command_id) { pending.current = null; setUncertain(false); setPreview(null); setError(''); }
      else if (pending.current) setNote('尚未找到这次授权请求，可重试同一请求；不要改用新命令。');
      if (pendingLogout.current !== null && (value.state === 'not_authorized' || value.generation !== null && value.generation !== pendingLogout.current)) {
        pendingLogout.current = null; setUncertain(false); setError(''); setConfirmLogout(false);
        setNote(value.state === 'not_authorized' ? 'Lab私有授权已注销。' : '当前服务已采用另一份授权，旧注销请求不会清除它。');
      }
    } catch (value) { if (current()) setReadError(asApiError(value).message); }
    finally { flight.current = false; if (mounted.current && showBusy) setBusy(false); }
  }
  useEffect(() => {
    // A connection/version refresh does not erase a request with a lost reply.
    if (!pending.current && pendingLogout.current === null) { setPreview(null); setError(''); setReadError(''); setNote(''); }
    if (connected) void readStatus();
  }, [api, id, resource.version, connected]);
  useEffect(() => {
    if (!connected || status?.state !== 'waiting') return;
    let active = true;
    let timer: number | undefined;
    const clearTimer = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const check = () => {
      if (active && document.visibilityState === 'visible' && !document.hidden) {
        void readStatus(false);
      }
    };
    const armTimer = () => {
      clearTimer();
      if (!active || document.visibilityState !== 'visible' || document.hidden) return;
      const delay = getServiceStreamStatus() === 'live' ? 10_000 : 2_000;
      timer = window.setInterval(check, delay);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState !== 'visible' || document.hidden) {
        clearTimer();
        return;
      }
      check();
      armTimer();
    };
    armTimer();
    const unsubOp = subscribeServiceEvent('operation', check);
    const unsubAgents = subscribeServiceEvent('agents', check);
    const unsubResync = subscribeServiceEvent('resync', check);
    const unsubStatus = subscribeServiceStreamStatus(() => armTimer());
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      active = false;
      clearTimer();
      unsubOp();
      unsubAgents();
      unsubResync();
      unsubStatus();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [api, id, connected, status?.state]);
  async function inspect(issuer?: string) {
    if (!connected || flight.current || uncertain || !httpMcp) return;
    flight.current = true; setBusy(true); setError(''); setNote(''); setPreview(null);
    const origin = latest.current;
    try {
      const value = await origin.api.resourceExtensions().previewOAuth(origin.id, issuer);
      if (!mounted.current || latest.current.api !== origin.api || latest.current.id !== origin.id) return;
      if (value.resource_id !== origin.id) { setError(PREVIEW_MISMATCH); return; }
      if (preview && preview.issuer !== value.issuer) { setClientId(''); setPort(''); }
      const inheritedScopes = status?.issuer === value.issuer ? status.scopes : [];
      setPreview(value); setScopes(inheritedScopes.filter(scope => value.scopes_supported.includes(scope)));
      setExtraScopes(inheritedScopes.filter(scope => !value.scopes_supported.includes(scope)).join(' '));
    } catch (value) { if (mounted.current) setError(asApiError(value).message); }
    finally { flight.current = false; if (mounted.current) setBusy(false); }
  }
  async function start(retry = false) {
    if (!connected || flight.current || (!retry && (!preview || !httpMcp))) return;
    if (!retry) {
      const callbackPort = port.trim() ? Number(port) : undefined;
      if (callbackPort !== undefined && (!Number.isInteger(callbackPort) || callbackPort < 1 || callbackPort > 65535)) { setError(PORT_INVALID); return; }
      pending.current = { command_id: newId('resource-oauth'), preview_id: preview!.preview_id,
        ...(clientId.trim() ? { client_id: clientId.trim() } : {}), scopes: [...new Set([...scopes, ...extraScopes.trim().split(/\s+/).filter(Boolean)])],
        ...(callbackPort ? { callback_port: callbackPort } : {}), confirmed: true };
    }
    if (!pending.current) return;
    const request = pending.current; const origin = latest.current; flight.current = true; setBusy(true); setError(''); setNote('');
    try {
      const value = await origin.api.resourceExtensions().startOAuth(origin.id, request);
      if (!mounted.current || latest.current.api !== origin.api || latest.current.id !== origin.id) return;
      if (value.resource_id !== origin.id || value.command_id !== request.command_id) { setUncertain(true); setError(START_MISMATCH); return; }
      setStatus(value); setReadError(''); setPreview(null); setUncertain(false); pending.current = null;
    } catch (value) {
      const failure = asApiError(value);
      if (mounted.current) { setError(failure.message); setUncertain(failure.uncertain); if (!failure.uncertain) pending.current = null; }
    } finally { flight.current = false; if (mounted.current) setBusy(false); }
  }
  async function logout(retry = false) {
    if (!connected || flight.current || (!retry && !status?.generation && status?.state !== 'needs_cleanup')) return;
    if (!retry) pendingLogout.current = status?.generation ?? '';
    const generation = pendingLogout.current; if (generation === null) return;
    const origin = latest.current; flight.current = true; setBusy(true); setError(''); setNote('');
    try {
      const value = await origin.api.resourceExtensions().logoutOAuth(origin.id, generation);
      if (!mounted.current || latest.current.api !== origin.api || latest.current.id !== origin.id) return;
      if (value.resource_id !== origin.id) { setUncertain(true); setError(LOGOUT_MISMATCH); return; }
      setStatus(value); setReadError(''); pendingLogout.current = null; setUncertain(false); setConfirmLogout(false); setNote('Lab私有授权已注销。');
    } catch (value) {
      const failure = asApiError(value);
      if (mounted.current) { setError(failure.message); setUncertain(failure.uncertain); if (!failure.uncertain) pendingLogout.current = null; }
    } finally { flight.current = false; if (mounted.current) setBusy(false); }
  }
  const authorizationLink = link(status?.authorization_url ?? null);
  return <section className="resource-oauth" aria-label="MCP网页授权管理"><h3>{httpMcp ? '网页登录' : '保留的网页授权'}</h3>
    <p role="status">{status ? STATE_LABEL[status.state] ?? status.state : busy ? '正在读取授权记录…' : readError ? '授权记录读取失败' : '授权记录待读取'}</p>
    {!httpMcp && <p>当前本地程序不使用浏览器授权。</p>}
    {status?.issuer && <dl className="resource-info-facts"><div><dt>授权服务</dt><dd>{status.issuer}</dd></div>{status.scopes.length > 0 && <div><dt>{status.scopes_reported ? '已授予scope' : '请求scope'}</dt><dd>{status.scopes.join('、')}</dd></div>}{status.state === 'authorized' && <div><dt>到期时间</dt><dd>{status.expires_at_ms ? new Date(status.expires_at_ms).toLocaleString() : '授权服务未报告'}</dd></div>}</dl>}
    {status?.state === 'expired' && <p>{status.refresh_available ? '下次按需调用会先刷新授权。' : '服务没有提供刷新令牌，请重新网页登录。'}</p>}
    {fixedHeader && <p>要使用网页登录，请先在编辑器移除固定Authorization请求头。</p>}
    {status?.state === 'waiting' && <div className="resource-oauth-waiting">
      {authorizationLink && <a className="resource-oauth-link" href={authorizationLink} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">打开授权页面</a>}
      <p>在授权服务中选择账号和范围，完成后回到这里查看保存结果。</p>
      {status.redirect_uri && <dl className="resource-info-facts"><div><dt>本机回调</dt><dd>{status.redirect_uri}</dd></div></dl>}
      <Button size="sm" disabled={!connected || busy} onClick={() => void logout()}>取消本次授权</Button>
    </div>}
    {status?.reason && <ErrorNotice tone="error" compact summary="授权服务返回了失败原因，请重试登录。" detail={status.reason}/>}
    {preview && httpMcp && <div className="resource-oauth-preview">
      <h4>核对这次授权</h4><dl className="resource-info-facts"><div><dt>MCP资源</dt><dd>{preview.resource}</dd></div><div><dt>授权地址</dt><dd>{preview.authorization_endpoint}</dd></div><div><dt>令牌地址</dt><dd>{preview.token_endpoint}</dd></div></dl>
      {preview.authorization_servers.length > 1 && <Field label="授权服务器"><select value={preview.issuer} disabled={busy || uncertain} onChange={event => void inspect(event.target.value)}>{preview.authorization_servers.map(issuer => <option key={issuer}>{issuer}</option>)}</select></Field>}
      {preview.scopes_supported.length > 0 && <fieldset className="resource-oauth-scopes" disabled={busy || uncertain}><legend>选择需要的scope</legend>{preview.scopes_supported.map(scope => <label key={scope}><input type="checkbox" checked={scopes.includes(scope)} onChange={event => setScopes(value => event.target.checked ? [...value, scope] : value.filter(item => item !== scope))}/><span>{scope}</span></label>)}</fieldset>}
      <Field label={preview.scopes_supported.length ? '补充scope' : '需要的scope'} hint="用空格分隔，可留空。"><input value={extraScopes} disabled={busy || uncertain} onChange={event => setExtraScopes(event.target.value)}/></Field>
      <details open={!preview.registration_available}><summary>{preview.registration_available ? '客户端登记设置' : '此服务需要已登记的客户端ID'}</summary><div className="resource-oauth-client"><Field label="已登记的客户端ID" hint={preview.registration_available ? '留空则自动登记公开客户端。' : '需填写此服务已登记的客户端 ID。'}><input value={clientId} disabled={busy || uncertain} onChange={event => setClientId(event.target.value)} autoComplete="off"/></Field><Field label="本机回调端口" hint="留空自动选择。"><input value={port} inputMode="numeric" disabled={busy || uncertain} onChange={event => setPort(event.target.value)}/></Field></div></details>
      <p>授权只保存在 Lab 私有目录，调用仍由按需开关决定。</p>
      <div className="resource-on-demand-actions"><Button size="sm" disabled={busy || uncertain} onClick={() => setPreview(null)}>返回</Button><Button size="sm" variant="primary" busy={busy} disabled={!connected || busy || uncertain || !preview.registration_available && !clientId.trim()} onClick={() => void start()}>生成授权链接</Button></div>
    </div>}
    {!preview && status?.state !== 'waiting' && <div className="resource-on-demand-actions">
      {httpMcp && <Button size="sm" disabled={!connected || busy || uncertain || fixedHeader} busy={busy} onClick={() => void inspect()}>登录摘要</Button>}
      <Button size="sm" disabled={!connected || busy} onClick={() => void readStatus()}>刷新授权状态</Button>
      {(status?.generation || status?.state === 'needs_cleanup') && !confirmLogout && <Button size="sm" variant="quiet" disabled={!connected || busy || uncertain} onClick={() => setConfirmLogout(true)}>{status?.state === 'needs_cleanup' ? '清理授权状态' : '注销授权'}</Button>}
    </div>}
    {confirmLogout && <div className="resource-oauth-logout"><p>{status?.state === 'needs_cleanup' ? '清理此资源尚未清除的Lab授权标记。' : httpMcp && !fixedHeader ? '清除这份访问与刷新令牌，后续网页登录调用需要重新授权。' : `清除此资源保留的访问与刷新令牌，当前${httpMcp ? '固定请求头' : '本地程序'}配置保持。`}</p><Button size="sm" onClick={() => setConfirmLogout(false)} disabled={busy || uncertain}>返回</Button><Button size="sm" variant="danger" busy={busy} disabled={!connected || busy || uncertain} onClick={() => void logout()}>确认注销</Button></div>}
    {uncertain && <div className="resource-recovery-actions"><Button size="sm" disabled={!connected || busy} onClick={() => void readStatus()}>核对授权状态</Button><Button size="sm" disabled={!connected || busy} onClick={() => pendingLogout.current !== null ? void logout(true) : void start(true)}>重试同一请求</Button></div>}
    {readError && <ErrorNotice tone="error" compact role="alert" summary={LOCAL_ERRORS.has(readError) ? readError : '授权状态没有读取，请重试。'} detail={readError}/>}
    {error && <ErrorNotice tone="error" compact role="alert" summary={LOCAL_ERRORS.has(error) ? error : uncertain ? '授权结果未确认，请核对授权状态。' : '操作没有完成，请重试。'} detail={error}/>}{note && <p role="status">{note}</p>}
  </section>;
}
