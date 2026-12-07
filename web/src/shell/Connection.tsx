import { useEffect, useRef, useState, type FormEvent } from 'react';
import { LockKeyhole, RefreshCw } from 'lucide-react';
import { readLaunchToken } from '../api';
import { useRuntimeConnection } from '../runtimeConnection';
import { Button, Field, Notice, Prism, TextButton } from '../ui';
import { useLabServiceEnded } from '../labActivity';

export type Connection = 'connecting' | 'connected' | 'disconnected' | 'authentication';

/** A launch link to an open tab changes its fragment without remounting the workbench; in Desktop mode, follows runtimeConnection token updates. */
export function useLaunchConnection(onConnect: (token: string) => void, enabled = true) {
  const connect = useRef(onConnect); connect.current = onConnect;
  const runtime = useRuntimeConnection();
  const lastDesktopKey = useRef<string | null>(null);

  useEffect(() => {
    if (!enabled || runtime.mode === 'desktop') return;
    const consumeLaunch = () => { const token = readLaunchToken(); if (token !== null) connect.current(token); };
    window.addEventListener('hashchange', consumeLaunch); consumeLaunch();
    return () => window.removeEventListener('hashchange', consumeLaunch);
  }, [enabled, runtime.mode]);

  useEffect(() => {
    if (!enabled || runtime.mode !== 'desktop') return;
    if (runtime.desktopState?.state !== 'connected' || !runtime.token) return;
    const key = `${runtime.apiOrigin}\n${runtime.serviceId ?? ''}\n${runtime.token}`;
    if (lastDesktopKey.current === key) return;
    lastDesktopKey.current = key;
    connect.current(runtime.token);
  }, [enabled, runtime]);
}

/** Paste-the-launch-key form, shared by the first screen and the reconnect dialog. The key never leaves the tab. */
export function ConnectForm({ busy, error, onConnect }: { busy: boolean; error: string; onConnect: (token: string) => void }) {
  const [value, setValue] = useState('');
  function submit(event: FormEvent) { event.preventDefault(); if (value.trim() && !busy) { onConnect(value.trim()); setValue(''); } }
  return <form className="connect-form" onSubmit={submit}>
    <p>打开终端链接，或粘贴启动密钥。</p>
    <Field label="启动密钥"><input data-autofocus type="password" value={value} onChange={event => setValue(event.target.value)} autoComplete="off" spellCheck={false} placeholder="粘贴启动密钥" required/></Field>
    {error && <Notice tone="error" role="alert">{error}</Notice>}
    <Button type="submit" variant="primary" className="full-width" busy={busy} icon={<LockKeyhole size={14} strokeWidth={1.75}/>} disabled={busy || !value.trim()}>{busy ? '连接中…' : '连接工作区'}</Button>
  </form>;
}

/** Full-page connection screen shown before the first successful read. */
export function ConnectionScreen({ busy, error, description, onConnect, onRetry }: { busy: boolean; error: string; description: string; onConnect: (token: string) => void; onRetry?: () => void }) {
  return <main className="connection-screen">
    <div className="connection-brand"><Prism/><strong>PrismLab</strong></div>
    <section className="connection-card"><h1>连接你的工作区</h1><p className="connection-description">{description}</p>
      <ConnectForm busy={busy} error={error} onConnect={onConnect}/>
      {onRetry && <TextButton className="connection-retry" disabled={busy} onClick={onRetry}><RefreshCw size={14} strokeWidth={1.75}/>重新检查已有连接</TextButton>}
    </section>
    <p className="connection-footnote"><LockKeyhole size={12} strokeWidth={1.75}/>密钥仅保存在当前标签页</p>
  </main>;
}

const CONNECTION_LABEL: Record<Connection, string> = { connected: '本地服务已连接', connecting: '正在连接', authentication: '需要重新连接', disconnected: '连接中断' };

/** Top-bar connection indicator. On narrow screens only the dot stays visible; the text remains for assistive tech. */
export function ConnectionState({ connection, active }: { connection: Connection; active: boolean }) {
  const labServiceEnded = useLabServiceEnded();
  const runtime = useRuntimeConnection();
  const desktopEnded = runtime.mode === 'desktop' && runtime.desktopState?.state === 'ended';
  const desktopRecovering = runtime.mode === 'desktop' && runtime.desktopState?.state === 'recovering';
  const serviceEnded = labServiceEnded || desktopEnded;
  const className = serviceEnded ? 'ended' : desktopRecovering ? 'connecting' : connection;
  const label = serviceEnded
    ? '后台已结束'
    : desktopRecovering
      ? '正在恢复本地服务'
      : active
        ? CONNECTION_LABEL[connection]
        : '已保留页面';
  return <span className={`connection-state ${className}`}><span aria-hidden/><span className="connection-label">{label}</span></span>;
}
