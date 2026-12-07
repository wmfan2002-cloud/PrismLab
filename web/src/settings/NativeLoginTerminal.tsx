import { useEffect, useRef, useState } from 'react';
import { ChevronDown, ExternalLink, Terminal } from 'lucide-react';
import { asApiError, type ApiClient } from '../api';
import { Button } from '../ui';
import MessageActions from '../chat/MessageActions';
import { safeExternalUrl } from '../chat/ChatMessage';
import type { NativeLoginTerminalPreview, NativeLoginTerminalScope } from './types';
import { ErrorNotice } from './ErrorNotice';

const SOURCE: Record<NativeLoginTerminalPreview['source_kind'], string> = {
  direct_local: '本机原生配置', copy_local: '此实例的独立配置副本', private_login: '此实例的独立登录目录', environment_only: '此实例的独立环境', unknown: '配置来源待确认',
};
type Owner = { api: ApiClient; key: string };
type ReadValue = Owner & { revision: number | string; refresh: number; preview: NativeLoginTerminalPreview };
type ReadError = Owner & { message: string };
type Outcome = Owner & { state: 'sent' | 'failed' | 'stale'; message: string };
const UNCONFIRMED = '打开结果未确认，请先检查已有登录终端，再决定是否重试。';
const STALE = '程序或配置来源已变化，请确认上方信息后再打开登录终端。';

/** A user terminal handoff, independent of readiness/model calls and Lab turns. */
export default function NativeLoginTerminal({ api, runtime, projectId, conversationId, instanceId, connected, disabled = false, revision = 0 }: {
  api: ApiClient; runtime: string; projectId?: string; conversationId?: string; instanceId?: string;
  connected: boolean; disabled?: boolean; revision?: number | string;
}) {
  const key = JSON.stringify([runtime, projectId, conversationId ?? api.conversationId, instanceId]);
  const [value, setValue] = useState<ReadValue | null>(null);
  const [loading, setLoading] = useState(false); const [opening, setOpening] = useState(false);
  const [readError, setReadError] = useState<ReadError | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null); const [refresh, setRefresh] = useState(0);
  const [uncertain, setUncertain] = useState<{ key: string; message: string } | null>(null);
  const inFlight = useRef(false);
  const current = useRef({ api, key }); current.current = { api, key };
  useEffect(() => {
    if (!connected) return;
    let live = true; const controller = new AbortController(); setLoading(true); setReadError(null);
    const scope: NativeLoginTerminalScope = { ...(projectId ? { project_id: projectId } : {}), ...(conversationId ? { conversation_id: conversationId } : {}), ...(instanceId ? { instance_id: instanceId } : {}) };
    api.nativeLoginTerminal(runtime, scope, controller.signal).then(preview => {
      if (!live) return;
      setValue({ api, key, revision, refresh, preview });
      // A metadata refresh must not erase the result of an explicit open.
      setOutcome(previous => previous?.api === api && previous.key === key && previous.state === 'stale'
        ? { ...previous, message: STALE } : previous);
    }).catch(failed => { if (live) setReadError({ api, key, message: asApiError(failed).message }); }).finally(() => { if (live) setLoading(false); });
    return () => { live = false; controller.abort(); };
  }, [api, connected, runtime, projectId, conversationId, instanceId, key, revision, refresh]);
  const matches = (owner: Owner | null) => owner?.api === api && owner.key === key;
  const preview = matches(value) ? value!.preview : null;
  const fresh = matches(value) && value!.revision === revision && value!.refresh === refresh;
  const error = matches(readError) ? readError!.message : '';
  const result = matches(outcome) ? outcome : null;
  const unconfirmed = uncertain?.key === key ? uncertain.message : '';
  const mustReview = result?.state === 'failed';
  async function open() {
    if (inFlight.current || !fresh || !preview?.supported || !connected || disabled || loading || unconfirmed || error || mustReview) return;
    inFlight.current = true; setOpening(true); setOutcome(null);
    const requestApi = api; const requestKey = key;
    try {
      const receipt = await api.openNativeLoginTerminal(runtime, { ...preview.scope, expected: preview });
      if (!receipt || receipt.opened !== true || receipt.runtime !== runtime || typeof receipt.message !== 'string') {
        if (current.current.key === requestKey) setUncertain({ key: requestKey, message: `本地服务返回的登录终端回执不完整。 ${UNCONFIRMED}` });
      } else if (current.current.api === requestApi && current.current.key === requestKey) setOutcome({ api: requestApi, key: requestKey, state: 'sent', message: receipt.message });
    } catch (failed) {
      const failure = asApiError(failed);
      const launchUnconfirmed = failure.code === 'login_terminal_launch_unconfirmed';
      if (failure.status === 0 || failure.code === 'invalid_response' || launchUnconfirmed) {
        const message = failure.message && failure.message !== UNCONFIRMED ? `${failure.message} ${UNCONFIRMED}` : UNCONFIRMED;
        if (current.current.key === requestKey) setUncertain({ key: requestKey, message });
      } else if (current.current.api === requestApi && current.current.key === requestKey) {
        setOutcome({ api: requestApi, key: requestKey, state: failure.code === 'login_terminal_preview_stale' ? 'stale' : 'failed', message: failure.message });
        if (failure.code === 'login_terminal_preview_stale') setRefresh(value => value + 1);
      }
    } finally { inFlight.current = false; setOpening(false); }
  }
  function recheck() { setOutcome(null); setRefresh(value => value + 1); }
  return <div className="native-login-terminal" aria-label="登录终端">
    {loading && !preview && <p role="status">正在核对登录命令…</p>}
    {preview?.command && <>
      <p className="native-login-source-label">{SOURCE[preview.source_kind]}</p>
      <div className="native-login-command"><code>{preview.command}</code><MessageActions text={preview.command} label="复制原生登录命令"/></div>
      <dl className="native-login-sources">{preview.configuration_sources.map(source => <div key={`${source.label}:${source.path}`}><dt>{source.label}</dt><dd><code title={source.path}>{source.path}</code></dd></div>)}</dl>
      {preview.instruction && <p className="native-login-instruction">{preview.instruction}</p>}
    </>}
    {preview?.detail && <p>{preview.detail}</p>}
    {/* Service text stays in 「详情」; the visible line says what happened and what to do. */}
    {error && <ErrorNotice compact summary="没有读取到登录命令，请重新核对。" detail={error}/>}
    {result?.state === 'failed' && <ErrorNotice compact summary="登录终端没有打开，请重新核对后再试。" detail={result.message}/>}
    {result?.state === 'stale' && <ErrorNotice compact tone="warning" summary={STALE} detail={result.message}/>}
    {unconfirmed && <ErrorNotice compact tone="warning" summary={UNCONFIRMED} detail={unconfirmed}/>}
    {opening && <p className="native-login-terminal-notice" role="status">正在打开登录终端…</p>}
    {result?.state === 'sent' && <p className="native-login-terminal-notice" role="status">{result.message}</p>}
    {preview?.supported && <div className="native-login-terminal-action"><Button size="sm" variant="secondary" icon={<Terminal size={14}/>} busy={opening} disabled={!connected || disabled || !fresh || loading || opening || !!unconfirmed || !!error || mustReview} onClick={() => void open()}>打开登录终端</Button><span>在终端中核对后按 Enter 执行</span></div>}
    {unconfirmed && <Button size="sm" variant="quiet" disabled={!connected || disabled || opening || loading} onClick={() => { setUncertain(null); recheck(); }}>已查看终端</Button>}
    {(error || mustReview) && !loading && <Button size="sm" variant="quiet" disabled={!connected || disabled || opening} onClick={recheck}>重新核对</Button>}
    {preview?.command && <details className="native-login-terminal-details"><summary><span>程序详情</span><ChevronDown size={14} aria-hidden/></summary>
      <dl className="native-login-sources"><div><dt>实际程序</dt><dd><code title={preview.executable ?? undefined}>{preview.executable}</code></dd></div><div><dt>原生参数</dt><dd><code>{JSON.stringify(preview.arguments)}</code></dd></div><div><dt>工作目录</dt><dd><code title={preview.working_directory ?? undefined}>{preview.working_directory}</code></dd></div></dl>
      <div className="native-login-guide-source"><small>{preview.installed_version ? `当前安装 ${preview.installed_version}` : '安装版本待确认'} · 已核对 {preview.checked_at}</small>{preview.source_url && safeExternalUrl(preview.source_url) && <a href={safeExternalUrl(preview.source_url)} target="_blank" rel="noopener noreferrer">命令来源<ExternalLink size={12}/></a>}</div>
    </details>}
  </div>;
}
