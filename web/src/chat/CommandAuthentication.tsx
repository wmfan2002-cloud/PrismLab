import { useState } from 'react';
import type { ApiError } from '../api';
import { useLabReconnect } from '../labActivity';

export default function CommandAuthentication({ error }: { error: ApiError | null }) {
  const reconnect = useLabReconnect(); const [token, setToken] = useState('');
  if (error?.status !== 401 || !reconnect) return null;
  return <div className="notice warning"><div><strong>重新连接后可重试原请求</strong><div className="inline-connect"><label className="field">启动密钥<input type="password" autoComplete="off" value={token} onChange={event => setToken(event.target.value)}/></label><button type="button" className="button secondary" disabled={!token.trim()} onClick={() => { reconnect(token.trim()); setToken(''); }}>更新连接密钥</button></div></div></div>;
}
